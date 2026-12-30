//! Objects scripts create without anyone having counted them before:
//! `ctx.instantiate` of any prefab or object, and scenes put into the
//! running one (`ctx.add_scene`).
use crate::behaviors::LogKind;
use crate::growth::RETIRED;
use crate::growth::{
    take_in, Change, Growing, Growth, Kind, Part, Preparer, Progress, Rest, Supplier, Wanted,
    IDS_PER_BUILD,
};
use crate::jobs::Job;
use crate::limits::Over;
use crate::script_api::{run_owed, Ctx};
use crate::script_host::{lock, Cell, Host, Timer};
use crate::script_math::{fail, Outcome};
use axiom_core::Error;
use glam::{Mat4, Quat, Vec3};
use rhai::{Dynamic, Engine, ImmutableString, NativeCallContext, INT};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Node ids of objects that join a running game begin here, above those of
/// a project's prepared instances.
const FIRST_NODE: u32 = 2_000_000_000;
/// Most instances built at once.
const MOST_AT_ONCE: usize = 256;
/// Builds that run at once.
const MOST_BUILDS: usize = 64;

/// Calls of scripts an object owes when it enters.
pub(crate) type Owed = Vec<(usize, &'static str)>;

enum Standing {
    Loads,
    /// The object that holds the scene.
    Ready(INT),
    Failed(String),
    Unloaded,
}

struct SceneState {
    path: String,
    at: Option<Vec3>,
    progress: Progress,
    standing: Mutex<Standing>,
    then: Mutex<Option<(usize, String)>>,
}

/// `ctx.add_scene(…)` as scripts hold it.
#[derive(Clone)]
pub(crate) struct SceneRef(Arc<SceneState>);

impl SceneRef {
    fn standing(&self) -> MutexGuard<'_, Standing> {
        let standing = self.0.standing.lock();
        standing.unwrap_or_else(PoisonError::into_inner)
    }
}

/// Build, and let the host prepare what it shows.
fn build(
    supplier: &dyn Supplier,
    preparer: Option<&Preparer>,
    wanted: &Wanted,
    (count, first): (usize, u32),
    progress: &Progress,
) -> axiom_core::Result<Part> {
    let mut part = supplier.build(wanted, count, first, progress)?;
    if let Some(prepare) = preparer {
        part.ready = Some(prepare(&part.game, &part.content)?);
    }
    Ok(part)
}

fn place(at: Option<Vec3>, turn: Option<Quat>) -> impl FnOnce(Mat4) -> Mat4 {
    move |world| {
        let (scale, authored, position) = world.to_scale_rotation_translation();
        Mat4::from_scale_rotation_translation(
            scale,
            turn.unwrap_or(authored),
            at.unwrap_or(position),
        )
    }
}

fn scene_path(name: &str) -> String {
    let name = name.trim();
    if name.ends_with(".ascene") {
        name.to_owned()
    } else {
        format!("{name}.ascene")
    }
}

/// Larger builds in the background are several: the game takes them in one
/// after another, each in a tick of its own.
const OBJECTS_OF_A_BUILD: usize = 900;

impl Host {
    /// Load a scene in the background and put it into this one at `at`.
    pub fn add_scene(
        &mut self,
        name: &str,
        at: Option<Vec3>,
        then: Option<(usize, String)>,
    ) -> Outcome<SceneRef> {
        let path = scene_path(name);
        let progress = Progress::default();
        let scene = SceneRef(Arc::new(SceneState {
            path: path.clone(),
            at,
            progress: progress.clone(),
            standing: Mutex::new(Standing::Loads),
            then: Mutex::new(then),
        }));
        // One that waits is taken; else one is built.
        if self.stage.pool_size(&path).0 == 0 {
            self.build_later(&Wanted::Scene(path), 1, progress)?;
        }
        self.scenes.push(scene.clone());
        Ok(scene)
    }

    /// For modules: how far the last scene of that name is, the id of its
    /// object + 1 once it is there, -1 for none.
    #[cfg(feature = "modules")]
    pub fn scene_progress(&self, name: &str) -> f64 {
        let path = scene_path(name);
        let mut scenes = self.scenes.iter().rev();
        scenes
            .find(|scene| scene.0.path == path)
            .map_or(-1.0, |scene| match &*scene.standing() {
                Standing::Loads => f64::from(scene.0.progress.get().min(0.99)),
                Standing::Ready(root) => *root as f64 + 1.0,
                _ => -1.0,
            })
    }

    #[cfg(feature = "modules")]
    pub fn unload_scene(&mut self, name: &str) {
        let path = scene_path(name);
        let mut roots = Vec::new();
        for scene in self.scenes.iter().filter(|scene| scene.0.path == path) {
            let mut standing = scene.standing();
            match *standing {
                Standing::Ready(root) => roots.extend(self.stage.node_of(root)),
                Standing::Loads => *standing = Standing::Unloaded,
                _ => {}
            }
        }
        self.destroying.extend(roots);
    }

    /// `instantiate` of an object: beside it, as it is now.
    pub fn copy_object(
        &mut self,
        from: usize,
        at: Option<Vec3>,
        turn: Option<Quat>,
        parent: Option<Option<usize>>,
    ) -> Outcome<Option<(INT, Owed)>> {
        let mut pairs = Vec::new();
        let made = self.copy_tree(from, at, turn, parent, &mut pairs)?;
        // Fields that name objects of the original mean those of the copy.
        let ids: BTreeMap<INT, INT> = pairs
            .iter()
            .map(|(from, to)| (self.stage.id_of(*from), self.stage.id_of(*to)))
            .collect();
        let copies: BTreeSet<u32> = pairs.iter().map(|(_, to)| *to).collect();
        for script in &mut self.scripts {
            if copies.contains(&script.node) {
                script.own_references(&ids);
            }
        }
        Ok(made)
    }

    fn copy_tree(
        &mut self,
        from: usize,
        at: Option<Vec3>,
        turn: Option<Quat>,
        parent: Option<Option<usize>>,
        pairs: &mut Vec<(u32, u32)>,
    ) -> Outcome<Option<(INT, Owed)>> {
        let (_, now, place) = self.stage.world_of(from).to_scale_rotation_translation();
        let (at, turn) = (at.unwrap_or(place), turn.unwrap_or(now));
        let parent = parent.unwrap_or(self.stage.objects[from].parent);
        let wanted = self.copy_of(from);
        let Some((root, mut calls)) = self.spawn(&wanted, Some(at), Some(turn), parent)? else {
            return Ok(None);
        };
        let to = self.at(root)?;
        let copied = self.copy_state(from, to);
        pairs.extend(&copied.pairs);
        for (child, under) in copied.more {
            // It stands in the copy as it does in the original.
            let world = self.stage.world_of(under) * self.stage.local_of(child);
            let (_, turn, at) = world.to_scale_rotation_translation();
            let made = self.copy_tree(child, Some(at), Some(turn), Some(Some(under)), pairs)?;
            let Some((id, more)) = made else {
                continue;
            };
            let index = self.at(id)?;
            self.stage
                .set_world(index, world)
                .or_else(|error| fail(error.0))?;
            calls.extend(more);
        }
        for index in copied.gone {
            let node = self.stage.objects[index].node;
            calls.retain(|(script, _)| self.scripts[*script].node != node);
            self.destroying.push(node);
        }
        Ok(Some((root, calls)))
    }

    /// An object with nothing on it.
    pub fn create_object(
        &mut self,
        name: &str,
        at: Option<Vec3>,
        parent: Option<usize>,
    ) -> Outcome<INT> {
        let local = parent.map_or(Vec3::ZERO, |parent| {
            self.stage.world_of(parent).w_axis.truncate()
        });
        let at = at.unwrap_or(local);
        let turn = parent.map(|parent| {
            let world = self.stage.world_of(parent);
            world.to_scale_rotation_translation().1
        });
        let made = self.spawn(&Wanted::Empty, Some(at), turn, parent)?;
        let Some((id, _)) = made else {
            return Ok(-1);
        };
        let index = self.at(id)?;
        name.clone_into(&mut self.stage.objects[index].name);
        self.stage.family += 1;
        Ok(id)
    }

    /// Have so many instances of a prefab ready, built in the background.
    pub fn prepare(&mut self, wanted: &Wanted, count: usize) -> Outcome<()> {
        let path = wanted.pool();
        let coming = self.growing.iter().any(|build| build.wanted == *wanted);
        let (free, _) = self.stage.pool_size(&path);
        let missing = count.min(self.left_of(wanted)).saturating_sub(free);
        if self.supplier.is_none() || coming || missing == 0 {
            return Ok(());
        }
        self.barren.remove(&path);
        self.build_later(wanted, missing, Progress::default())
    }

    /// Have what scripts name built: the game runs, and nobody waits for it.
    fn begin_stock(&mut self) -> Outcome<()> {
        for (path, count) in std::mem::take(&mut self.stock) {
            self.prepare(&Wanted::Prefab(path), count)?;
        }
        Ok(())
    }

    /// Script indices in the order they run: execution order, then object
    /// and component order. Scripts that joined later are among the others.
    pub fn running_order(&mut self) -> Arc<Vec<usize>> {
        if self.order.len() != self.scripts.len() {
            let mut order: Vec<usize> = (0..self.scripts.len()).collect();
            order.sort_by_key(|&at| self.scripts[at].rank());
            self.order = Arc::new(order);
        }
        self.order.clone()
    }

    /// Ids for the objects of one build.
    fn take_ids(&mut self) -> Outcome<u32> {
        let first = self.next_node.max(FIRST_NODE);
        let Some(next) = first.checked_add(IDS_PER_BUILD) else {
            return fail("the game has no ids for more objects");
        };
        self.next_node = next;
        self.took_ids = true;
        Ok(first)
    }

    /// Build instances now, the script waits.
    fn build_now(&mut self, wanted: &Wanted, count: usize) -> Outcome<()> {
        let Some(supplier) = self.supplier.clone() else {
            return fail(format!("{}: nothing can be built here", wanted.pool()));
        };
        let first = self.take_ids()?;
        let built = build(
            &*supplier,
            self.preparer.as_ref(),
            wanted,
            (count, first),
            &Progress::default(),
        );
        built
            .and_then(|part| take_in(self, part))
            .or_else(|error| fail(format!("{}: {}", wanted.pool(), error.0)))
    }

    /// Instances the script cannot go on without: those that are being built
    /// in the background anyway, or new ones.
    fn build_for_script(&mut self, wanted: &Wanted, count: usize) -> Outcome<()> {
        self.build_waits += 1;
        let runs = |build: &Growing| {
            // Not one in a queue, nor hundreds when a few are needed.
            build.wanted == *wanted && build.job.has_begun() && build.count <= count.max(16) * 2
        };
        let done = |build: &Growing| runs(build) && build.job.is_done();
        let growing = &self.growing;
        let at = growing.iter().position(done);
        let Some(at) = at.or_else(|| growing.iter().position(runs)) else {
            // Others are on their way: no more than one of those.
            let coming = growing.iter().filter(|build| build.wanted == *wanted);
            let least = coming.map(|build| build.count).min();
            return self.build_now(wanted, least.map_or(count, |least| least.min(count)));
        };
        let build = self.growing.remove(at);
        build.job.settle();
        let part = build
            .job
            .take()
            .unwrap_or_else(|| Err(Error("no result".into())));
        part.and_then(|part| take_in(self, part))
            .or_else(|error| fail(format!("{}: {}", wanted.pool(), error.0)))
    }

    /// Build instances in the background, for later.
    fn build_later(&mut self, wanted: &Wanted, count: usize, progress: Progress) -> Outcome<()> {
        let Some(supplier) = self.supplier.clone() else {
            return fail(format!("{}: nothing can be built here", wanted.pool()));
        };
        let objects = self.stage.pool_objects(&wanted.pool()).max(1);
        let each = OBJECTS_OF_A_BUILD.div_ceil(objects).max(count.div_ceil(8));
        let mut left = count;
        while left > 0 {
            // No crumbs at the end.
            let count = if left < each * 3 / 2 { left } else { each };
            left -= count;
            let first = self.take_ids()?;
            let (what, preparer) = (wanted.clone(), self.preparer.clone());
            let (supplier, progress) = (supplier.clone(), progress.clone());
            self.growing.push(Growing {
                wanted: wanted.clone(),
                count,
                job: Job::start(move || {
                    let part = (count, first);
                    build(&*supplier, preparer.as_ref(), &what, part, &progress)
                }),
            });
        }
        Ok(())
    }

    /// How many instances can still enter the game.
    pub fn left_of(&self, wanted: &Wanted) -> usize {
        let path = wanted.pool();
        let (free, _) = self.stage.pool_size(&path);
        if self.supplier.is_none() || self.barren.contains(&path) {
            return free;
        }
        let room = crate::growth::MAX_LIVE_OBJECTS.saturating_sub(self.stage.objects.len());
        let all = free + room / self.stage.pool_objects(&path).max(1);
        all.min(self.stage.limited_room(&path))
    }

    /// Bring an instance into the game. Returns the id of its root and the
    /// calls its scripts are owed; None when no more can be built.
    pub fn spawn(
        &mut self,
        wanted: &Wanted,
        at: Option<Vec3>,
        turn: Option<Quat>,
        parent: Option<usize>,
    ) -> Outcome<Option<(INT, Owed)>> {
        let path = wanted.pool();
        let (free, all) = self.stage.pool_size(&path);
        if free == 0 && self.supplier.is_some() {
            // The first of a kind alone: the script waits for it.
            let least = if *wanted == Wanted::Empty { 16 } else { 1 };
            // Every build costs much the same, however few are in it.
            let more = match all {
                0 => least,
                _ => self.batch(&path, all),
            };
            let objects = self.stage.pool_objects(&path);
            let there = self.stage.objects.len();
            if there + objects > crate::growth::MAX_LIVE_OBJECTS {
                self.tell_over(
                    &path,
                    Over {
                        title: "objects, prepared ones among them",
                        limit: crate::growth::MAX_LIVE_OBJECTS,
                        live: there,
                        more: objects,
                    },
                );
                return Ok(None);
            }
            let room = (crate::growth::MAX_LIVE_OBJECTS - there) / objects.max(1);
            self.build_for_script(wanted, more.min(64).min(room.max(1)))?;
        } else if free == 0 && all == 0 {
            return fail(format!(
                "instantiate: {path} was not prepared when the game started; put it into an \
                 asset(\"prefab\") field, write its path in the script, or list it in fn prefabs()"
            ));
        }
        if let Some(over) = self.stage.over_limit(&path) {
            self.tell_over(&path, over);
            return Ok(None);
        }
        let spawned = self.stage.spawn(&path, place(at, turn), parent);
        let Some(objects) = spawned.or_else(|error| fail(error.0))? else {
            if self.stage.warn_exhausted(&path) {
                self.log.push_as(
                    LogKind::Warning,
                    None,
                    &format!(
                        "instantiate: every prepared {path} is in the game; ask for more with \
                         fn prefabs() {{ #{{ \"{path}\": 200 }} }}"
                    ),
                );
            }
            return Ok(None);
        };
        self.stock_up(wanted);
        let ids: BTreeMap<INT, INT> = objects
            .iter()
            .map(|&at| self.stage.objects[at].node)
            .map(|node| (INT::from(node), self.stage.id_of(node)))
            .collect();
        for script in &mut self.scripts {
            if ids.contains_key(&INT::from(script.node)) {
                script.restart();
                script.own_references(&ids);
            }
        }
        let root = self.stage.id_of(self.stage.objects[objects[0]].node);
        let calls = self.switched(&objects, &[]);
        Ok(Some((root, calls)))
    }

    /// Say once of a prefab that it does not fit into the game.
    fn tell_over(&mut self, path: &str, over: Over) {
        if !self.stage.warn_exhausted(path) {
            return;
        }
        let Over {
            title,
            limit,
            live,
            more,
        } = over;
        let text = format!(
            "instantiate: {path} does not fit in, -1 is returned: the game has {live} {title} of at most {limit}, it brings {more} more; destroy some first"
        );
        self.log.push_as(LogKind::Warning, None, &text);
    }

    /// How many instances to build when there are `all`. A build costs much
    /// the same however few small ones are in it.
    fn batch(&self, path: &str, all: usize) -> usize {
        let small = self.stage.pool_objects(path) <= 100;
        let count = if small && all < 64 { all } else { all / 2 };
        count.clamp(if small { 8 } else { 4 }, MOST_AT_ONCE)
    }

    /// Have more instances built before the last one is taken.
    fn stock_up(&mut self, wanted: &Wanted) {
        let path = wanted.pool();
        let (free, all) = self.stage.pool_size(&path);
        let enough = free * 4 > all && free > 0;
        // A scene or a single copy is seldom wanted again.
        let single = matches!(wanted, Wanted::Scene(_) | Wanted::Object(_)) && all < 4;
        if enough
            || single
            || self.supplier.is_none()
            || self.barren.contains(&path)
            || self.growing.len() >= MOST_BUILDS
            || self.growing.iter().any(|build| build.wanted == *wanted)
        {
            return;
        }
        let objects = self.stage.pool_objects(&path);
        let room = (crate::growth::MAX_LIVE_OBJECTS / 4 / objects.max(1)).max(1);
        let count = self.batch(&path, all).min(room);
        let _ = self.build_later(wanted, count, Progress::default());
    }

    /// What `ctx.instantiate(id)` copies: another instance of the same
    /// prefab, or the object itself.
    pub fn copy_of(&self, index: usize) -> Wanted {
        let own = |stage: &crate::stage::Stage| {
            let nodes = stage.subtree(index).into_iter();
            nodes
                .map(|at| stage.objects[at].node)
                .any(|node| stage.changes(node))
        };
        if own(&self.stage) {
            return Wanted::Object(self.stage.objects[index].node);
        }
        match self.stage.instance_of(index) {
            Some(path) if path.ends_with(".aprefab") => Wanted::Prefab(path.to_owned()),
            // One made empty may have got anything since.
            Some(path) if path.starts_with("#object/") => {
                let node = path.trim_start_matches("#object/").parse();
                Wanted::Object(node.unwrap_or(self.stage.objects[index].node))
            }
            _ => Wanted::Object(self.stage.objects[index].node),
        }
    }

    /// Give a copy what scripts changed on the original since the start.
    fn copy_state(&mut self, from: usize, to: usize) -> crate::growth::Copied {
        let copied = self.stage.copy_state(from, to);
        for &(from, to) in &copied.pairs {
            let fields: Vec<_> = self
                .scripts
                .iter()
                .filter(|script| script.node == from)
                .map(|script| (script.slot, script.fields.clone(), script.enabled))
                .collect();
            for (slot, fields, enabled) in fields {
                let mut copies = self.scripts.iter_mut();
                if let Some(copy) = copies.find(|copy| copy.node == to && copy.slot == slot) {
                    (copy.fields, copy.enabled) = (fields, enabled);
                }
            }
        }
        copied
    }

    /// Let go of the waiting instances of a pool for good.
    fn drop_pool(&mut self, path: &str) -> axiom_core::Result<()> {
        let (gone, _) = self.stage.drop_pool(path)?;
        if gone.is_empty() {
            return Ok(());
        }
        self.drop_scripts(|script| gone.contains(&script.node));
        if let Some(supplier) = &self.supplier {
            supplier.forget(&gone);
        }
        self.growth
            .push(crate::growth::Growth::Left(Arc::new(gone)));
        Ok(())
    }

    /// Hosts and later copies have the first components of an object again.
    pub fn told_restored(&mut self, node: u32) {
        self.rest.push(Rest::Restore(node));
        self.stage.retire_copies(node);
        if let Some(first) = self.stage.first_census.remove(&node) {
            self.stage.census.set(node, first);
        }
        for script in &mut self.scripts {
            if script.node == node && script.added {
                script.destroyed = true;
            }
        }
        let content = self.supplier.as_ref().and_then(|own| own.restore(node));
        if let Some(content) = content {
            self.growth.push(Growth::Changed {
                node,
                content,
                ready: None,
                sound: true,
            });
        }
    }

    /// Take scripts out for good.
    pub fn drop_scripts(&mut self, gone: impl Fn(&crate::behaviors::Instance) -> bool) {
        let mut next = 0;
        let moved: Vec<Option<usize>> = self
            .scripts
            .iter()
            .map(|script| {
                (!gone(script)).then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect();
        if next == self.scripts.len() {
            return;
        }
        self.scripts.retain(|script| !gone(script));
        self.order = Default::default();
        self.timers.retain_mut(|timer| match moved[timer.script] {
            Some(script) => {
                timer.script = script;
                true
            }
            None => false,
        });
        let place = |script: usize| moved.get(script).copied().flatten();
        #[cfg(feature = "modules")]
        for job in &mut self.jobs {
            job.then = job
                .then
                .take()
                .and_then(|(script, function)| Some((place(script)?, function)));
        }
        self.nav_calls.retain_mut(|(_, script, _)| {
            place(*script).is_some_and(|at| {
                *script = at;
                true
            })
        });
        for scene in &self.scenes {
            let mut then = scene.0.then.lock().unwrap_or_else(PoisonError::into_inner);
            *then = then
                .take()
                .and_then(|(script, function)| Some((place(script)?, function)));
        }
    }

    /// Add a component, change one or (None) take it away. Returns the
    /// calls scripts are owed.
    pub fn change_component(
        &mut self,
        index: usize,
        name: &str,
        settings: Option<Settings>,
        keep: bool,
    ) -> Outcome<Owed> {
        let Some(supplier) = self.supplier.clone() else {
            return fail("components cannot be changed here");
        };
        let node = self.stage.objects[index].node;
        if self.stage.objects[index].extra_of.is_some() || self.stage.destroyed(index) {
            return fail("the object is not in the game");
        }
        // The script there is keeps running with its new fields.
        if name.ends_with(".rhai") {
            let known = self
                .scripts
                .iter()
                .any(|script| script.node == node && script.path == name && !script.destroyed);
            if known && settings.is_some() {
                return fail(format!("{name} is on the object already"));
            }
            if !known && settings.is_none() {
                return fail("the object has no such component");
            }
        }
        // The fields of a new script are its own business.
        let fields = settings
            .clone()
            .filter(|all| name.ends_with(".rhai") && !all.is_empty());
        let removes = settings.is_none();
        // Scripts may have changed what the settings of the scene do not
        // tell: that stays.
        let settings = match settings {
            Some(given) if !name.ends_with(".rhai") => {
                let now = self.live_settings(index, name, true)?;
                let mut all = now.unwrap_or_default();
                for (key, value) in given {
                    all.insert(key, self.with_nodes(value)?);
                }
                Some(all)
            }
            other => other,
        };
        let stage = &self.stage;
        let place = |id: u32| {
            let &at = stage.index.get(&id)?;
            let parent = stage.objects[at].parent.map(|at| stage.objects[at].node);
            Some((parent, stage.world_of(at)))
        };
        let change = Change {
            node,
            name,
            settings: if name.ends_with(".rhai") {
                settings.map(|_| Settings::new())
            } else {
                settings
            },
            keep,
            model: stage
                .looks
                .get(&node)
                .and_then(|look| look.model.as_deref()),
            alone: stage.objects[index].parent.is_none()
                && stage.objects[index].children.is_empty(),
            may_have: &|all| stage.may_have(node, all),
            place: &place,
        };
        let changed = supplier
            .change(&change)
            .or_else(|error| fail(format!("{name}: {}", error.0)))?;
        if changed.body.is_none() {
            let before = self.stage.census.set(node, changed.limited);
            self.stage.first_census.entry(node).or_insert(before);
        }
        if let Some(spec) = &changed.body {
            self.stage
                .put_body(index, spec)
                .or_else(|error| fail(format!("{name}: {}", error.0)))?;
            self.stage.retire_copies(node);
            self.growth.push(Growth::Body(node));
            return Ok(Vec::new());
        }
        let Some(content) = changed.content else {
            return fail(format!("{name}: nothing was made"));
        };
        let mut calls = Vec::new();
        let mut ready = None;
        if let Some(mut game) = changed.game {
            if let Some(prepare) = &self.preparer {
                ready = Some(
                    prepare(&game, &content)
                        .or_else(|error| fail(format!("{name}: {}", error.0)))?,
                );
            }
            if changed.kind == Kind::Event {
                if let Some(events) = game.take_events(node) {
                    self.rest.push(Rest::Events(node, events));
                }
            }
            let (stage, behaviors, _) = game.taken_apart();
            if changed.kind == Kind::Script {
                calls = self.change_script(node, name, removes, behaviors);
                if let (Some(fields), Some(script)) = (fields, self.script_at(index, name)) {
                    for (key, value) in fields {
                        self.scripts[script]
                            .fields
                            .insert(key.as_str().into(), plain(&value));
                    }
                }
            } else {
                // What scripts changed on the other components of an
                // element is not in the supplier's settings.
                let before = (changed.kind == Kind::Ui)
                    .then(|| self.stage.ui.as_ref().map(|ui| ui.only(node)))
                    .flatten();
                self.stage
                    .graft(index, stage, changed.kind)
                    .or_else(|error| fail(format!("{name}: {}", error.0)))?;
                if let (Some(before), Some(ui)) = (before, &mut self.stage.ui) {
                    for &kind in &crate::ui::UiComponentKind::ALL {
                        // A place without a Rect Transform is one all the same.
                        let there = kind == crate::ui::UiComponentKind::RectTransform
                            || ui.get(node, kind).is_some();
                        if ui_name(kind).eq(plain_name(name)) || !there {
                            continue;
                        }
                        if let Some(now) = before.get(node, kind) {
                            ui.set(node, kind, Some(Some(now)))
                                .or_else(|error| fail(error.0))?;
                        }
                    }
                }
            }
        }
        if changed.kind == Kind::Script {
            // So that they go back to what they were.
            self.stage
                .changed
                .entry((node, Kind::Script))
                .or_insert(crate::growth::Pieces::None);
        } else if matches!(changed.kind, Kind::Event | Kind::Shown) {
            self.stage
                .changed
                .entry((node, changed.kind))
                .or_insert(crate::growth::Pieces::None);
        }
        self.stage.retire_copies(node);
        if changed.bare {
            let title = &self.stage.objects[index].name;
            let text = format!("the Mesh Collider of \"{title}\" touches nothing: the object has no mesh; set its model first, or name a file in the field mesh");
            self.log
                .push_as(crate::behaviors::LogKind::Warning, None, &text);
        }
        self.growth.push(Growth::Changed {
            node,
            content,
            ready,
            sound: changed.kind == Kind::Sound,
        });
        Ok(calls)
    }

    fn change_script(
        &mut self,
        node: u32,
        path: &str,
        removes: bool,
        behaviors: Option<crate::behaviors::Behaviors>,
    ) -> Owed {
        let mut calls = Vec::new();
        if removes {
            for (at, script) in self.scripts.iter_mut().enumerate() {
                if script.node != node || script.path != path || script.destroyed {
                    continue;
                }
                script.destroyed = true;
                if script.active && script.hooks.on_disable {
                    calls.push((at, "on_disable"));
                }
                if script.awake && script.hooks.on_destroy {
                    calls.push((at, "on_destroy"));
                }
                script.active = false;
            }
            let scripts = &self.scripts;
            self.timers.retain(|timer| !scripts[timer.script].destroyed);
            return calls;
        }
        let first = self.scripts.len();
        if let Some(behaviors) = behaviors {
            behaviors.move_into(self);
        }
        // The object's other scripts are here already.
        let slot = self.scripts[..first]
            .iter()
            .filter(|script| script.node == node)
            .map(|script| script.slot + 1)
            .max()
            .unwrap_or(0);
        let mut at = 0;
        self.scripts.retain(|script| {
            at += 1;
            at <= first || (script.node == node && script.path == path)
        });
        self.order = Default::default();
        for script in &mut self.scripts[first..] {
            (script.added, script.slot) = (true, slot);
        }
        let live = self
            .stage
            .index
            .get(&node)
            .is_some_and(|&index| self.stage.alive(index));
        if live {
            for (at, script) in self.scripts.iter_mut().enumerate().skip(first) {
                script.awake = true;
                if script.hooks.awake {
                    calls.push((at, "awake"));
                }
                if script.enabled {
                    script.active = true;
                    if script.hooks.on_enable {
                        calls.push((at, "on_enable"));
                    }
                }
            }
        }
        calls
    }

    /// Ids scripts know objects by as the numbers of objects in a scene.
    fn with_nodes(&self, value: serde_json::Value) -> Outcome<serde_json::Value> {
        use serde_json::Value;
        Ok(match value {
            Value::Number(number) => match number.as_i64() {
                Some(id) if id > INT::from(u32::MAX) => {
                    let index = self.at(id)?;
                    self.stage.objects[index].node.into()
                }
                _ => Value::Number(number),
            },
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.with_nodes(item))
                    .collect::<Outcome<_>>()?,
            ),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, value)| Ok((key, self.with_nodes(value)?)))
                    .collect::<Outcome<_>>()?,
            ),
            other => other,
        })
    }

    /// The settings of a component with what scripts changed of them. With
    /// `changed` only what is not as the scene has it.
    fn live_settings(&self, index: usize, name: &str, changed: bool) -> Outcome<Option<Settings>> {
        use serde_json::{json, Value};
        let Some(supplier) = &self.supplier else {
            return Ok(None);
        };
        let node = self.stage.objects[index].node;
        let told = |error: axiom_core::Error| fail(error.0);
        let Some(Value::Object(mut all)) = supplier.component(node, name).or_else(told)? else {
            return Ok(None);
        };
        if !supplier
            .enabled(node, name)
            .or_else(|error| fail(error.0))?
        {
            return Ok(Some(if changed { Settings::new() } else { all }));
        }
        let plain: String = plain_name(name).collect();
        let look = self.stage.looks.get(&node);
        let body = self.stage.body(index);
        let mut now = Settings::new();
        // Elements of the interface are changed in place.
        let kind = crate::ui::UiComponentKind::ALL
            .iter()
            .find(|kind| ui_name(**kind).eq(plain.chars()));
        let element = kind
            .zip(self.stage.ui.as_ref())
            .and_then(|(kind, ui)| ui.get(node, *kind));
        if let Some(Value::Object(element)) = element {
            now = element;
            if let Some(text) = self.stage.widgets.texts.get(&node) {
                if now.contains_key("font_size") {
                    now.insert("text".into(), json!(text));
                }
            }
        }
        match plain.as_str() {
            "light" => {
                if let Some(light) = look.and_then(|look| look.light) {
                    now.insert("color".into(), json!(light.color));
                    now.insert("intensity".into(), json!(light.intensity));
                    now.insert("range".into(), json!(light.range));
                    now.insert("spot_angle".into(), json!(light.spot_angle));
                }
            }
            "camera" => {
                if let Some(camera) = look.and_then(|look| look.camera) {
                    now.insert("fov_degrees".into(), json!(camera.fov));
                    now.insert("front_fov_degrees".into(), json!(camera.front_fov));
                    now.insert("near".into(), json!(camera.near));
                    now.insert("far".into(), json!(camera.far));
                    now.insert("orthographic".into(), json!(camera.orthographic));
                }
            }
            "audiosource" => {
                if let Some(audio) = look.and_then(|look| look.audio.as_ref()) {
                    now.insert("volume".into(), json!(audio.volume));
                    now.insert("pitch".into(), json!(audio.pitch));
                    if let Some(clip) = &audio.clip {
                        now.insert("clip".into(), json!(&**clip));
                    }
                }
            }
            "rigidbody" => {
                if let Some(body) = body {
                    now.insert("mass".into(), json!(self.stage.objects[index].mass));
                    now.insert("gravity_scale".into(), json!(body.gravity_scale));
                    now.insert("damping".into(), json!(body.damping));
                    now.insert("angular_damping".into(), json!(body.angular_damping));
                    now.insert("kinematic".into(), json!(body.kinematic));
                }
            }
            "boxcollider" | "spherecollider" | "capsulecollider" | "meshcollider" => {
                if let Some(body) = body {
                    now.insert("friction".into(), json!(body.friction));
                    now.insert("bounciness".into(), json!(body.restitution));
                    now.insert("trigger".into(), json!(body.trigger));
                    now.insert("layers".into(), json!(body.collision.layers));
                    now.insert("mask".into(), json!(body.collision.mask));
                }
            }
            _ => {}
        }
        if changed {
            return Ok(Some(now));
        }
        all.extend(now);
        Ok(Some(all))
    }

    /// The settings of a component as scripts read them: a script's are its
    /// fields.
    pub fn component_settings(&self, index: usize, name: &str) -> Outcome<Dynamic> {
        if name.ends_with(".rhai") {
            let script = self.script_at(index, name).map(|at| &self.scripts[at]);
            return Ok(script.map_or(Dynamic::UNIT, |script| Dynamic::from(script.fields.clone())));
        }
        let settings = self.live_settings(index, name, false)?;
        Ok(settings.map_or(Dynamic::UNIT, |all| plain(&serde_json::Value::Object(all))))
    }

    /// The settings of a component as JSON, for modules.
    #[cfg(feature = "modules")]
    pub fn component_json(&self, index: usize, name: &str) -> Outcome<Option<String>> {
        let all = if name.ends_with(".rhai") {
            let script = self.script_at(index, name).map(|at| &self.scripts[at]);
            script
                .map(|script| settings(&Dynamic::from(script.fields.clone()), false, 0))
                .transpose()?
        } else {
            self.live_settings(index, name, false)?
                .map(serde_json::Value::Object)
        };
        Ok(all.map(|all| all.to_string()))
    }

    fn script_at(&self, index: usize, path: &str) -> Option<usize> {
        let node = self.stage.objects[index].node;
        let mut scripts = self.scripts.iter();
        scripts.position(|script| script.node == node && script.path == path && !script.destroyed)
    }

    /// Give an object a component; the settings of a script are its fields.
    fn add_component(&mut self, index: usize, name: &str, map: rhai::Map) -> Outcome<Owed> {
        if name.ends_with(".rhai") {
            let calls = self.change_component(index, name, Some(Settings::new()), false)?;
            if let Some(script) = self.script_at(index, name) {
                let fields = Dynamic::from(map);
                let given = crate::behaviors::state_map("fields", fields)?;
                self.scripts[script].fields.extend(given);
                self.scripts[script].room = [0; 2];
            }
            return Ok(calls);
        }
        let serde_json::Value::Object(map) = settings(&Dynamic::from(map), on_screen(name), 0)?
        else {
            return Ok(Vec::new());
        };
        self.change_component(index, name, Some(map), false)
    }

    /// Change settings of a component there is.
    fn set_component(&mut self, index: usize, name: &str, map: rhai::Map) -> Outcome<Owed> {
        if let Some(script) = self.script_at(index, name) {
            for (key, value) in map {
                self.scripts[script].fields.insert(key, value);
            }
            self.scripts[script].room = [0; 2];
            return Ok(Vec::new());
        }
        if self.component_settings(index, name)?.is_unit() {
            return fail(format!(
                "the object has no {name}: add_component gives it one"
            ));
        }
        let serde_json::Value::Object(map) = settings(&Dynamic::from(map), on_screen(name), 0)?
        else {
            return Ok(Vec::new());
        };
        self.change_component(index, name, Some(map), false)
    }

    pub fn component_enabled(&self, index: usize, name: &str) -> Outcome<bool> {
        if name.ends_with(".rhai") {
            let script = self.script_at(index, name);
            return Ok(script.is_some_and(|at| self.scripts[at].enabled));
        }
        let Some(supplier) = &self.supplier else {
            return Ok(false);
        };
        supplier
            .enabled(self.stage.objects[index].node, name)
            .or_else(|error| fail(error.0))
    }

    /// Switch a component on or off; it keeps its settings.
    pub fn enable_component(&mut self, index: usize, name: &str, on: bool) -> Outcome<Owed> {
        if let Some(script) = self.script_at(index, name) {
            // `on_enable` and `on_disable` follow as with ctx.enabled.
            self.scripts[script].enabled = on;
            return Ok(Vec::new());
        }
        let settings = self.component_settings(index, name)?;
        if settings.is_unit() {
            return fail(format!("the object has no {name}"));
        }
        if self.component_enabled(index, name)? == on {
            return Ok(Vec::new());
        }
        if on {
            return self.change_component(index, name, Some(Settings::new()), false);
        }
        // What scripts changed is kept with the rest.
        if let Some(now) = self.live_settings(index, name, true)? {
            if !now.is_empty() {
                self.change_component(index, name, Some(now), false)?;
            }
        }
        self.change_component(index, name, None, true)
    }
}

/// A component's name as names are compared: "Rect Transform",
/// "rect_transform" and "RectTransform" are the same.
fn plain_name(name: &str) -> impl Iterator<Item = char> + '_ {
    let letters = name.chars().filter(|letter| letter.is_alphanumeric());
    letters.flat_map(char::to_lowercase)
}

fn ui_name(kind: crate::ui::UiComponentKind) -> impl Iterator<Item = char> {
    plain_name(kind.title())
}

type Settings = serde_json::Map<String, serde_json::Value>;

/// A value of the project's files for scripts: lists stay lists.
fn plain(value: &serde_json::Value) -> Dynamic {
    use serde_json::Value;
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(on) => Dynamic::from(*on),
        Value::Number(number) => match number.as_i64() {
            Some(whole) => Dynamic::from(whole as INT),
            None => Dynamic::from(number.as_f64().unwrap_or(0.0) as rhai::FLOAT),
        },
        Value::String(text) => Dynamic::from(ImmutableString::from(text)),
        Value::Array(items) => Dynamic::from(items.iter().map(plain).collect::<rhai::Array>()),
        Value::Object(map) => Dynamic::from(
            map.iter()
                .map(|(key, value)| (key.as_str().into(), plain(value)))
                .collect::<rhai::Map>(),
        ),
    }
}

/// Components of the interface have their colours as a screen has them.
fn on_screen(name: &str) -> bool {
    let plain: String = plain_name(name).collect();
    let mut kinds = crate::ui::UiComponentKind::ALL.iter();
    kinds.any(|kind| ui_name(*kind).eq(plain.chars()))
}

/// Settings a script gives a component: vectors and colours are lists.
fn settings(value: &Dynamic, screen: bool, depth: usize) -> Outcome<serde_json::Value> {
    use serde_json::Value;
    if depth > 8 {
        return fail("the settings of a component are nested too deep");
    }
    if let Some(vector) = value.clone().try_cast::<Vec3>() {
        return Ok(serde_json::json!(vector.to_array()));
    }
    if let Some(color) = value.clone().try_cast::<crate::script_math::Color>() {
        return Ok(match screen {
            true => serde_json::json!(color.0),
            false => serde_json::json!(color.world()),
        });
    }
    if let Some(items) = value.clone().try_cast::<rhai::Array>() {
        let items = items.iter().map(|item| settings(item, screen, depth + 1));
        return Ok(Value::Array(items.collect::<Outcome<_>>()?));
    }
    if let Some(map) = value.clone().try_cast::<rhai::Map>() {
        let entries = map
            .iter()
            .map(|(key, value)| Ok((key.to_string(), settings(value, screen, depth + 1)?)));
        return Ok(Value::Object(entries.collect::<Outcome<_>>()?));
    }
    if value.is_unit() {
        return Ok(Value::Null);
    }
    if let Ok(on) = value.as_bool() {
        return Ok(on.into());
    }
    if let Ok(number) = value.as_int() {
        return Ok(number.into());
    }
    if let Ok(number) = value.as_float() {
        return Ok(serde_json::json!(number));
    }
    match value.clone().into_string() {
        Ok(text) => Ok(text.into()),
        Err(kind) => fail(format!("a component cannot have a {kind}")),
    }
}

/// Between two ticks: take in what was built, bring scenes in that are
/// ready and let go of those that were unloaded.
pub(crate) fn finish_builds(engine: &Engine, cell: &Cell) -> Outcome<()> {
    let mut host = lock(cell);
    host.finish_clips();
    for node in std::mem::take(&mut host.stage.reverted) {
        host.told_restored(node);
    }
    host.drop_scripts(|script| script.added && script.destroyed);
    if host.stage.pool_size(RETIRED).0 > 0 {
        host.drop_pool(RETIRED).or_else(|error| fail(error.0))?;
    }
    let mut over = BTreeSet::new();
    let mut waiting = Vec::new();
    let before = host.stage.objects.len();
    host.begin_stock()?;
    for build in std::mem::take(&mut host.growing) {
        // As much as a tick takes in without being felt.
        let full = host.stage.objects.len() - before >= OBJECTS_OF_A_BUILD / 2;
        let result = if full { None } else { build.job.take() };
        let Some(result) = result else {
            waiting.push(build);
            continue;
        };
        let taken = result.and_then(|part: Part| take_in(&mut host, part));
        if let Wanted::Scene(path) = &build.wanted {
            // It may have been unloaded before it was there.
            over.insert(path.clone());
        }
        if let Err(error) = taken {
            let path = build.wanted.pool();
            let scene = matches!(build.wanted, Wanted::Scene(_));
            if host.barren.insert(path.clone()) || scene {
                host.log
                    .push_as(LogKind::Error, None, &format!("{path}: {}", error.0));
            }
            for scene in host.scenes.iter().filter(|scene| scene.0.path == path) {
                let mut standing = scene.standing();
                if matches!(*standing, Standing::Loads) {
                    *standing = Standing::Failed(error.0.clone());
                }
            }
            if scene {
                // It may be tried again.
                host.barren.remove(&path);
            }
        }
    }
    waiting.append(&mut host.growing);
    host.growing = waiting;
    if host.growing.is_empty() && std::mem::take(&mut host.took_ids) {
        // What the builds left of their ids is for the next ones.
        let last = host.stage.index.keys().copied().max().unwrap_or(0);
        host.next_node = (last + 1).max(FIRST_NODE);
    }
    // Scenes whose objects are there.
    let mut owed = Vec::new();
    let scenes = std::mem::take(&mut host.scenes);
    for scene in &scenes {
        let path = &scene.0.path;
        if !matches!(*scene.standing(), Standing::Loads) || host.stage.pool_size(path).0 == 0 {
            continue;
        }
        let wanted = Wanted::Scene(path.clone());
        let Some((root, calls)) = host.spawn(&wanted, scene.0.at, None, None)? else {
            let over = host.stage.over_limit(path);
            let why = over.map_or("no room for more objects".into(), |over| {
                format!(
                    "the game has {} {} of at most {}, the scene brings {} more",
                    over.live, over.title, over.limit, over.more
                )
            });
            *scene.standing() = Standing::Failed(why);
            continue;
        };
        *scene.standing() = Standing::Ready(root);
        owed.extend(calls);
        let then = scene.0.then.lock();
        let then = then.unwrap_or_else(PoisonError::into_inner);
        if let Some((script, function)) = &*then {
            let due = host.stage.time;
            host.timers.push(Timer {
                script: *script,
                function: function.clone(),
                value: Dynamic::from(root),
                due,
                every: None,
                step: None,
            });
        }
    }
    // Those whose object is destroyed are over.
    let mut left = Vec::new();
    for scene in scenes {
        let ready = match &*scene.standing() {
            Standing::Loads => None,
            Standing::Ready(root) => Some(host.at(*root).is_ok()),
            _ => Some(false),
        };
        if ready == Some(false) {
            if matches!(*scene.standing(), Standing::Ready(_)) {
                *scene.standing() = Standing::Unloaded;
            }
            over.insert(scene.0.path.clone());
        } else {
            left.push(scene);
        }
    }
    host.scenes.splice(0..0, left);
    for path in over {
        if !host.scenes.iter().any(|scene| scene.0.path == path) {
            host.drop_pool(&path).or_else(|error| fail(error.0))?;
        }
    }
    drop(host);
    run_owed(engine, cell, owed)
}

/// `add_component`, `remove_component` and the like, for `ctx` and for the
/// ids of objects.
fn components<T: crate::script_api::Target>(engine: &mut Engine, cell: &Cell) {
    fn change(
        engine: &Engine,
        cell: &Cell,
        node: INT,
        by: impl FnOnce(&mut Host, usize) -> Outcome<Owed>,
    ) -> Outcome<()> {
        let calls = {
            let mut host = lock(cell);
            let index = host.at(node)?;
            by(&mut host, index)?
        };
        run_owed(engine, cell, calls)
    }
    let shared = cell.clone();
    engine.register_fn(
        "add_component",
        move |context: NativeCallContext,
              target: &mut T,
              name: ImmutableString,
              map: rhai::Map|
              -> Outcome<()> {
            change(context.engine(), &shared, target.node(), |host, index| {
                host.add_component(index, name.trim(), map)
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "add_component",
        move |context: NativeCallContext, target: &mut T, name: ImmutableString| -> Outcome<()> {
            change(context.engine(), &shared, target.node(), |host, index| {
                host.change_component(index, name.trim(), Some(Settings::new()), false)
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "set_component",
        move |context: NativeCallContext,
              target: &mut T,
              name: ImmutableString,
              map: rhai::Map|
              -> Outcome<()> {
            change(context.engine(), &shared, target.node(), |host, index| {
                host.set_component(index, name.trim(), map)
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "remove_component",
        move |context: NativeCallContext, target: &mut T, name: ImmutableString| -> Outcome<()> {
            change(context.engine(), &shared, target.node(), |host, index| {
                host.change_component(index, name.trim(), None, false)
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "enable_component",
        move |context: NativeCallContext,
              target: &mut T,
              name: ImmutableString,
              on: bool|
              -> Outcome<()> {
            change(context.engine(), &shared, target.node(), |host, index| {
                host.enable_component(index, name.trim(), on)
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "component_enabled",
        move |target: &mut T, name: ImmutableString| -> Outcome<bool> {
            let host = lock(&shared);
            let index = host.at(target.node())?;
            host.component_enabled(index, name.trim())
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "component_settings",
        move |target: &mut T, name: ImmutableString| -> Outcome<Dynamic> {
            let host = lock(&shared);
            let index = host.at(target.node())?;
            host.component_settings(index, name.trim())
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "has_component",
        move |target: &mut T, name: ImmutableString| -> Outcome<bool> {
            let host = lock(&shared);
            let index = host.at(target.node())?;
            Ok(!host.component_settings(index, name.trim())?.is_unit())
        },
    );
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    engine.register_type_with_name::<SceneRef>("loaded_scene");
    components::<Ctx>(engine, cell);
    components::<INT>(engine, cell);
    fn add(
        cell: &Cell,
        ctx: &Ctx,
        name: &str,
        at: Option<Dynamic>,
        then: Option<ImmutableString>,
    ) -> Outcome<SceneRef> {
        let mut host = lock(cell);
        let at = match &at {
            Some(value) if !value.is_unit() => Some(host.point("add_scene", value)?),
            _ => None,
        };
        host.add_scene(name, at, then.map(|then| (ctx.script, then.to_string())))
    }
    let shared = cell.clone();
    engine.register_fn("add_scene", move |ctx: &mut Ctx, name: ImmutableString| {
        add(&shared, ctx, &name, None, None)
    });
    let shared = cell.clone();
    engine.register_fn(
        "add_scene",
        move |ctx: &mut Ctx, name: ImmutableString, at: Dynamic| {
            add(&shared, ctx, &name, Some(at), None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "add_scene",
        move |ctx: &mut Ctx, name: ImmutableString, at: Dynamic, then: ImmutableString| {
            add(&shared, ctx, &name, Some(at), Some(then))
        },
    );
    engine.register_get("progress", |scene: &mut SceneRef| match *scene.standing() {
        Standing::Loads => scene.0.progress.get().min(0.99),
        _ => 1.0,
    });
    engine.register_get("ready", |scene: &mut SceneRef| {
        matches!(*scene.standing(), Standing::Ready(_))
    });
    engine.register_get("root", |scene: &mut SceneRef| -> INT {
        match *scene.standing() {
            Standing::Ready(root) => root,
            _ => -1,
        }
    });
    engine.register_get("error", |scene: &mut SceneRef| -> Dynamic {
        match &*scene.standing() {
            Standing::Failed(why) => Dynamic::from(ImmutableString::from(why)),
            _ => Dynamic::UNIT,
        }
    });
    let shared = cell.clone();
    engine.register_fn("unload", move |scene: &mut SceneRef| {
        let mut standing = scene.standing();
        match *standing {
            Standing::Ready(root) => {
                let mut host = lock(&shared);
                if let Ok(index) = host.at(root) {
                    host.destroy_later(index, 0.0);
                }
            }
            // It is built all the same, but does not enter.
            Standing::Loads => *standing = Standing::Unloaded,
            _ => {}
        }
    });
    fn create(cell: &Cell, name: &str, at: Option<Dynamic>, parent: Option<INT>) -> Outcome<INT> {
        let mut host = lock(cell);
        let at = match &at {
            Some(value) if !value.is_unit() => Some(host.point("create_object", value)?),
            _ => None,
        };
        let parent = match parent {
            Some(parent) if parent >= 0 => Some(host.at(parent)?),
            _ => None,
        };
        host.create_object(name, at, parent)
    }
    let shared = cell.clone();
    engine.register_fn(
        "create_object",
        move |_: &mut Ctx, name: ImmutableString| create(&shared, &name, None, None),
    );
    let shared = cell.clone();
    engine.register_fn(
        "create_object",
        move |_: &mut Ctx, name: ImmutableString, at: Dynamic| {
            create(&shared, &name, Some(at), None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "create_object",
        move |_: &mut Ctx, name: ImmutableString, at: Dynamic, parent: INT| {
            create(&shared, &name, Some(at), Some(parent))
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "prepare_prefab",
        move |_: &mut Ctx, path: ImmutableString, count: INT| -> Outcome<()> {
            let count = usize::try_from(count).unwrap_or(0);
            lock(&shared).prepare(&Wanted::prefab(&path), count)
        },
    );
    // Copies of objects.
    fn copy(
        engine: &Engine,
        cell: &Cell,
        id: INT,
        at: Option<Dynamic>,
        turn: Option<Dynamic>,
        parent: Option<INT>,
    ) -> Outcome<INT> {
        let (root, calls) = {
            let mut host = lock(cell);
            let from = host.at(id)?;
            let at = match &at {
                Some(value) if !value.is_unit() => Some(host.point("instantiate", value)?),
                _ => None,
            };
            let turn = match &turn {
                Some(value) if !value.is_unit() => {
                    let Some(turn) = crate::script_math::rotation(value) else {
                        return fail("instantiate rotation must be angles vec3(x, y, z) or a quat");
                    };
                    Some(turn)
                }
                _ => None,
            };
            let parent = match parent {
                Some(parent) if parent >= 0 => Some(Some(host.at(parent)?)),
                Some(_) => Some(None),
                None => None,
            };
            let Some(made) = host.copy_object(from, at, turn, parent)? else {
                return Ok(-1);
            };
            made
        };
        run_owed(engine, cell, calls)?;
        Ok(root)
    }
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext, _: &mut Ctx, id: INT| {
            copy(context.engine(), &shared, id, None, None, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext, _: &mut Ctx, id: INT, at: Dynamic| {
            copy(context.engine(), &shared, id, Some(at), None, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext, _: &mut Ctx, id: INT, at: Dynamic, turn: Dynamic| {
            copy(context.engine(), &shared, id, Some(at), Some(turn), None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext,
              _: &mut Ctx,
              id: INT,
              at: Dynamic,
              turn: Dynamic,
              parent: INT| {
            copy(
                context.engine(),
                &shared,
                id,
                Some(at),
                Some(turn),
                Some(parent),
            )
        },
    );
}
