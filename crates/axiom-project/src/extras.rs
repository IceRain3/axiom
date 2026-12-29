//! More than one component of a kind on an object (two Box Colliders, three
//! Audio Sources): the object keeps the first, and each further one sits on
//! its own hidden node — an empty child at the object's own place — so
//! every component command, section and renderer works on it by id. Tools
//! list objects with [`Project::objects`], which leaves those nodes out.
//!
//! Components that act on their object rather than from its place (joints,
//! Constant Forces, constraints, Shadow and Outline) are handed to the game
//! on the object itself, and extra colliders become parts of its body.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::constraints::ConstraintKind;
use axiom_game::effects::EffectKind;
use axiom_game::navigation::NavComponentKind;
use axiom_game::physics::PhysicsKind;
use axiom_game::ui::UiComponentKind;
use axiom_scene::{Node, Transform};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Further components one object may have.
pub const MAX_EXTRAS_PER_OBJECT: usize = 64;

/// A kind of component an object may have several of. In files it is a
/// name such as `collider`, `audio` or `physics:hinge_joint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Repeatable {
    /// Box, Sphere, Capsule and Mesh Colliders.
    Collider,
    Audio,
    Particles,
    Light,
    Effect(EffectKind),
    Physics(PhysicsKind),
    Constraint(ConstraintKind),
    Navigation(NavComponentKind),
    Ui(UiComponentKind),
}

impl Repeatable {
    /// An effect component Unity-like objects may repeat. The others
    /// describe the object as a whole (Grid, Sorting Group…). A Terrain is
    /// on a hidden node when its object has a mesh, and there is only one.
    pub fn effect(kind: EffectKind) -> Option<Self> {
        use EffectKind as K;
        matches!(
            kind,
            K::Halo
                | K::LensFlare
                | K::Line
                | K::Trail
                | K::Projector
                | K::VisualEffect
                | K::Billboard
                | K::SpriteShape
                | K::SpriteMask
                | K::ForceField
                | K::WindZone
                | K::Volume
                | K::Video
                | K::Director
                | K::UiDocument
                | K::LightProbeGroup
                | K::LightProbeProxyVolume
                | K::OcclusionArea
                | K::OcclusionPortal
                | K::ReflectionProbe
                | K::SpriteRenderer
                | K::DecalProjector
                | K::TextMesh
                | K::Terrain
        )
        .then_some(Self::Effect(kind))
    }

    /// Joints and Constant Forces: an object has one Rigidbody, Character
    /// Controller, Articulation Body, Wheel Collider or Cloth.
    pub fn physics(kind: PhysicsKind) -> Option<Self> {
        (kind.is_joint() || kind == PhysicsKind::ConstantForce).then_some(Self::Physics(kind))
    }

    pub fn constraint(kind: ConstraintKind) -> Self {
        Self::Constraint(kind)
    }

    /// Obstacles and links; an object is one agent.
    pub fn navigation(kind: NavComponentKind) -> Option<Self> {
        (kind != NavComponentKind::NavMeshAgent).then_some(Self::Navigation(kind))
    }

    /// Shadow and Outline: an object has one of every other UI component.
    pub fn ui(kind: UiComponentKind) -> Option<Self> {
        matches!(kind, UiComponentKind::Shadow | UiComponentKind::Outline).then_some(Self::Ui(kind))
    }
}

impl From<Repeatable> for String {
    fn from(kind: Repeatable) -> Self {
        match kind {
            Repeatable::Collider => "collider".into(),
            Repeatable::Audio => "audio".into(),
            Repeatable::Particles => "particles".into(),
            Repeatable::Light => "light".into(),
            Repeatable::Effect(kind) => format!("effect:{}", kind.name()),
            Repeatable::Physics(kind) => format!("physics:{}", kind.name()),
            Repeatable::Constraint(kind) => format!("constraint:{}", kind.name()),
            Repeatable::Navigation(kind) => format!("navigation:{}", kind.name()),
            Repeatable::Ui(kind) => format!("ui:{}", kind.name()),
        }
    }
}

impl TryFrom<String> for Repeatable {
    type Error = String;
    fn try_from(text: String) -> std::result::Result<Self, String> {
        let found = match text.split_once(':') {
            None => match text.as_str() {
                "collider" => Some(Self::Collider),
                "audio" => Some(Self::Audio),
                "particles" => Some(Self::Particles),
                "light" => Some(Self::Light),
                _ => None,
            },
            Some(("effect", name)) => EffectKind::parse(name).and_then(Self::effect),
            Some(("physics", name)) => PhysicsKind::parse(name).and_then(Self::physics),
            Some(("constraint", name)) => ConstraintKind::parse(name).map(Self::constraint),
            Some(("navigation", name)) => NavComponentKind::parse(name).and_then(Self::navigation),
            Some(("ui", name)) => UiComponentKind::parse(name).and_then(Self::ui),
            Some(_) => None,
        };
        found.ok_or_else(|| format!("{text:?} is not a component an object may repeat"))
    }
}

/// What a hidden node holds, and for which object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extra {
    pub owner: u32,
    pub component: Repeatable,
}

impl Project {
    /// The scene's objects, without the hidden nodes of further components.
    pub fn objects(&self) -> impl Iterator<Item = &Node> {
        self.scene
            .nodes
            .iter()
            .filter(|node| !self.extras.contains_key(&node.id) && !self.scaffold.contains(&node.id))
    }

    /// The object a component node belongs to; any other id is itself.
    pub fn owner_of(&self, id: u32) -> u32 {
        self.extras.get(&id).map_or(id, |extra| extra.owner)
    }

    /// The nodes of an object's further components, in the order added.
    pub fn extras_of(&self, owner: u32) -> impl Iterator<Item = u32> + '_ {
        self.extras
            .iter()
            .filter(move |(_, extra)| extra.owner == owner)
            .map(|(&id, _)| id)
    }

    /// Whether the object itself has a component of this kind.
    pub fn has_component(&self, id: u32, kind: Repeatable) -> bool {
        match kind {
            Repeatable::Collider => self.has_collider(id),
            Repeatable::Audio => self.audio.components.contains_key(&id),
            Repeatable::Particles => self.particles.components.contains_key(&id),
            Repeatable::Light => self.lights.components.contains_key(&id),
            Repeatable::Effect(kind) => self.effects.has(id, kind),
            Repeatable::Physics(kind) => self.physics.has(id, kind),
            Repeatable::Constraint(kind) => self.constraints.has(id, kind),
            Repeatable::Navigation(kind) => self.navigation.has(id, kind),
            Repeatable::Ui(kind) => self.ui.has(id, kind),
        }
    }

    /// Add a hidden node for one more component of `kind` on `owner`; the
    /// caller puts the component on the returned id.
    pub fn stage_extra(&self, owner: u32, kind: Repeatable) -> Result<(Project, u32)> {
        let node = self
            .objects()
            .find(|node| node.id == owner)
            .ok_or_else(|| Error(format!("no object {owner}")))?;
        if self.extras_of(owner).count() >= MAX_EXTRAS_PER_OBJECT {
            return Err(Error(format!(
                "an object may have at most {MAX_EXTRAS_PER_OBJECT} repeated components"
            )));
        }
        let name = node.name.clone();
        let mut candidate = self.clone();
        let id = candidate
            .high_id
            .checked_add(1)
            .ok_or_else(|| Error("node IDs exhausted".into()))?;
        candidate.high_id = id;
        candidate.scene.nodes.push(Node {
            id,
            name,
            parent: Some(owner),
            transform: Transform::default(),
            asset: None,
        });
        candidate.empty_nodes.insert(id);
        candidate.extras.insert(
            id,
            Extra {
                owner,
                component: kind,
            },
        );
        Ok((candidate, id))
    }

    /// After an edit: when the object lost its own component, its next one
    /// moves there (scripts and tools find the first on the object), and
    /// nodes whose component is gone are removed.
    pub fn settle_extras(&mut self) {
        if self.extras.is_empty() {
            return;
        }
        let extras: Vec<(u32, Extra)> = self
            .extras
            .iter()
            .map(|(&id, &extra)| (id, extra))
            .collect();
        for (id, extra) in extras {
            let gone = !self.has_component(id, extra.component);
            let moved = !gone
                && !self.has_component(extra.owner, extra.component)
                && self.movable(extra.owner, extra.component)
                && self
                    .move_component(id, extra.owner, extra.component)
                    .is_ok();
            if gone || moved {
                self.remove_extra_node(id);
            }
        }
    }

    fn has_mesh(&self, id: u32) -> bool {
        let mut nodes = self.scene.nodes.iter();
        nodes.any(|node| node.id == id && node.asset.is_some())
    }

    /// Whether a component may leave its hidden node for the object.
    fn movable(&self, owner: u32, kind: Repeatable) -> bool {
        match kind {
            // A Character Controller has a body of its own in a game.
            Repeatable::Collider => !self.physics.character_controllers.contains_key(&owner),
            // A Terrain is the mesh of its node.
            Repeatable::Effect(EffectKind::Terrain) => !self.has_mesh(owner),
            _ => true,
        }
    }

    fn remove_extra_node(&mut self, id: u32) {
        // Anything else put on the node goes with it.
        self.audio.components.remove(&id);
        self.audio_effects.components.remove(&id);
        self.particles.components.remove(&id);
        self.lights.components.remove(&id);
        self.effects.retain(|other| other != id);
        self.physics.retain(|other| other != id);
        self.constraints.retain(|other| other != id);
        self.navigation.retain(|other| other != id);
        self.ui.retain(|other| other != id);
        if let Some(rules) = &mut self.rules {
            rules.bodies.retain(|body| body.node != id);
        }
        self.extras.remove(&id);
        self.empty_nodes.remove(&id);
        self.scene.nodes.retain(|node| node.id != id);
    }

    fn move_component(&mut self, from: u32, to: u32, kind: Repeatable) -> Result<()> {
        fn rekey<T>(map: &mut BTreeMap<u32, T>, from: u32, to: u32) {
            if let Some(value) = map.remove(&from) {
                map.insert(to, value);
            }
        }
        let some = |value: Option<Value>| {
            value
                .filter(|value| !value.is_null())
                .ok_or_else(|| Error("the component is missing".into()))
        };
        match kind {
            Repeatable::Collider => {
                if let Some(mut body) = self.collider(from).cloned() {
                    body.node = to;
                    if let Some(own) = self.collider(to) {
                        body = crate::colliders::on_rigidbody(body, own);
                    }
                    if let Some(rules) = &mut self.rules {
                        let others = |node: u32| node != from && node != to;
                        rules.bodies.retain(|body| others(body.node));
                        rules.bodies.push(body);
                    }
                }
            }
            Repeatable::Audio => rekey(&mut self.audio.components, from, to),
            Repeatable::Particles => rekey(&mut self.particles.components, from, to),
            Repeatable::Light => rekey(&mut self.lights.components, from, to),
            Repeatable::Effect(kind) => {
                let value = some(self.effects.get(from, kind))?;
                self.effects.set(to, kind, Some(Some(value)))?;
                self.effects.set(from, kind, None)?;
                if kind == EffectKind::Terrain {
                    self.move_mesh(from, to);
                }
            }
            Repeatable::Physics(kind) => {
                let value = some(self.physics.get(from, kind))?;
                self.physics.set(to, kind, Some(value))?;
                self.physics.set(from, kind, None)?;
            }
            Repeatable::Constraint(kind) => {
                let value = some(Some(self.constraints.get(from, kind)))?;
                self.constraints.set(to, kind, Some(Some(value)))?;
                self.constraints.set(from, kind, None)?;
            }
            Repeatable::Navigation(kind) => {
                let value = some(Some(self.navigation.get(from, kind)))?;
                self.navigation.set(to, kind, Some(Some(value)))?;
                self.navigation.set(from, kind, None)?;
            }
            Repeatable::Ui(kind) => {
                let value = some(self.ui.get(from, kind))?;
                self.ui.set(to, kind, Some(Some(value)))?;
                self.ui.set(from, kind, None)?;
            }
        }
        Ok(())
    }

    fn move_mesh(&mut self, from: u32, to: u32) {
        let mut nodes = self.scene.nodes.iter_mut();
        let Some(mesh) = nodes
            .find(|node| node.id == from)
            .and_then(|node| node.asset.take())
        else {
            return;
        };
        self.empty_nodes.insert(from);
        let mut nodes = self.scene.nodes.iter_mut();
        if let Some(node) = nodes.find(|node| node.id == to) {
            node.asset = Some(mesh);
            self.empty_nodes.remove(&to);
            self.meshes.empty_filters.remove(&to);
        }
    }

    pub(crate) fn validate_extras(&self) -> Result<()> {
        if self.extras.is_empty() {
            return Ok(());
        }
        let nodes: BTreeMap<u32, &Node> = self
            .scene
            .nodes
            .iter()
            .map(|node| (node.id, node))
            .collect();
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for (id, extra) in &self.extras {
            let wrong = |reason: &str| Err(Error(format!("component node {id}: {reason}")));
            let Some(node) = nodes.get(id) else {
                return wrong("missing from the scene");
            };
            if self.extras.contains_key(&extra.owner) || node.parent != Some(extra.owner) {
                return wrong("must be a direct child of its object");
            }
            // The mesh of a Terrain is made from it.
            let terrain = extra.component == Repeatable::Effect(EffectKind::Terrain);
            let empty = self.empty_nodes.contains(id) || terrain && node.asset.is_some();
            if node.transform != Transform::default() || !empty {
                return wrong("must be empty and at its object's place");
            }
            if self.scripts.contains_key(id) || self.prefabs.contains_key(id) {
                return wrong("cannot have scripts or be a prefab");
            }
            let count = counts.entry(extra.owner).or_default();
            *count += 1;
            if *count > MAX_EXTRAS_PER_OBJECT {
                return wrong("too many repeated components on one object");
            }
            if extra.component == Repeatable::Collider
                && self.collider(*id).is_some_and(|spec| {
                    spec.dynamic || spec.shape == axiom_game::ColliderShape::Terrain
                })
            {
                return wrong("the Rigidbody and a Terrain Collider belong to the object itself");
            }
        }
        if self
            .scene
            .nodes
            .iter()
            .any(|node| node.parent.is_some_and(|id| self.extras.contains_key(&id)))
        {
            return Err(Error("a component node cannot have children".into()));
        }
        Ok(())
    }

    /// The object each component node belongs to.
    pub fn extra_owners(&self) -> BTreeMap<u32, u32> {
        self.extras
            .iter()
            .map(|(&id, extra)| (id, extra.owner))
            .collect()
    }

    /// Navigation components, and which objects obstacles are of.
    pub fn obstacle_owners(&self) -> BTreeMap<u32, u32> {
        let mut owners = self.extra_owners();
        owners.retain(|id, _| self.navigation.obstacles.contains_key(id));
        owners
    }

    /// Physics components with the repeated ones on their objects.
    pub fn game_physics(&self) -> crate::PhysicsComponents {
        let mut out = self.physics.clone();
        for (id, extra) in &self.extras {
            if let Repeatable::Physics(kind) = extra.component {
                out.repeat(*id, extra.owner, kind);
            }
        }
        out
    }

    /// Constraints with the repeated ones on their objects.
    pub fn game_constraints(&self) -> crate::ConstraintComponents {
        let mut out = self.constraints.clone();
        for (id, extra) in &self.extras {
            if let Repeatable::Constraint(kind) = extra.component {
                out.repeat(*id, extra.owner, kind);
            }
        }
        out
    }

    /// UI components with the repeated Shadows and Outlines on their
    /// objects.
    pub fn game_ui(&self) -> crate::UiComponents {
        let mut out = self.ui.clone();
        for (id, extra) in &self.extras {
            if let Repeatable::Ui(kind) = extra.component {
                out.repeat_shadow(*id, extra.owner, kind);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioSourceSettings, PasteTarget};
    use axiom_game::{BodySpec, ColliderShape, CollisionFilter};
    use axiom_scene::{Document, Scene};
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
    }

    fn spec(node: u32, y: f32, half: [f32; 3], dynamic: bool) -> BodySpec {
        let mut spec = BodySpec {
            node,
            half_extents: half,
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic,
            physics: Default::default(),
            collider: Default::default(),
        };
        spec.collider.center = [0.0, y, 0.0];
        spec
    }

    /// Turned colliders of a saved scene: on the object itself, as a second
    /// collider of it, and under a turned parent.
    #[test]
    fn saved_scenes_play_with_turned_colliders() {
        use axiom_physics::queries::{raycast, Ray};
        let quarter = std::f32::consts::FRAC_PI_4;
        let node = |id: u32, parent: Option<u32>, x: f32, turn: f32| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                rotation: [0.0, turn, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, 0.0, quarter),
                node(2, Some(1), 0.0, 0.0),
                node(3, None, 20.0, quarter),
                node(4, Some(3), 0.0, 0.0),
            ],
        })
        .unwrap();
        let mut project = Project::from_scene(&root(), &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 3, 4]);
        let wall = [3.0, 1.0, 0.1];
        let extra = crate::Extra {
            owner: 1,
            component: Repeatable::Collider,
        };
        project.extras.insert(2, extra);
        let mut second = spec(2, 0.0, wall, false);
        // Beside the first one, along the wall's own axis.
        second.collider.center = [0.0, 0.0, -2.0];
        project.rules = Some(axiom_game::Rules::physics_only(vec![
            spec(1, 0.0, wall, false),
            second,
            spec(4, 0.0, wall, false),
        ]));
        let path = std::env::temp_dir().join(format!("axiom-turned-{}.ascene", std::process::id()));
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let project = Project::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let runtime = project.start_portable_game(&root()).unwrap();
        let hit = |x: f32, from: f32| {
            let ray = Ray {
                origin: [x, 0.0, from],
                direction: [0.0, 0.0, -from.signum()],
                distance: 40.0,
                filter: Default::default(),
            };
            let hit = raycast(runtime.game().world(), ray).unwrap().unwrap();
            hit.position[2]
        };
        for x in [0.0, 20.0] {
            for (side, expected) in [(-1.5, 1.641), (0.0, 0.141), (1.5, -1.359)] {
                assert!((hit(x + side, 10.0) - expected).abs() < 0.01, "{x} {side}");
            }
        }
        let behind = hit(0.0, -10.0);
        assert!(
            (behind + 2.0 * 2f64.sqrt() + 0.141).abs() < 0.01,
            "{behind}"
        );
    }

    /// A floor (1), a crate (2) with a child (3).
    fn project() -> Project {
        let node = |id, parent, y| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation: [0.0, y, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, 0.0),
                node(2, None, 3.0),
                node(3, Some(2), 1.0),
            ],
        })
        .unwrap();
        let mut project = Project::from_scene(&root(), &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 3]);
        project
            .stage_collider(1, Some(spec(1, -0.5, [20.0, 0.5, 20.0], false)))
            .and_then(|p| p.stage_collider(2, Some(spec(2, 0.0, [0.2; 3], true))))
            .unwrap()
    }

    #[test]
    fn a_second_collider_holds_the_body_and_its_contacts_reach_the_scripts() {
        let (staged, foot) = project().stage_extra(2, Repeatable::Collider).unwrap();
        // The foot reaches 1 m below the object.
        let staged = staged
            .stage_collider(foot, Some(spec(foot, -0.8, [0.2; 3], false)))
            .unwrap();
        assert_eq!(staged.objects().count(), 3);
        assert_eq!(staged.owner_of(foot), 2);
        // Kept through a file.
        let text = serde_json::to_string(&staged).unwrap();
        assert!(text.contains(r#""component":"collider""#));
        let staged = Project::from_json(text.as_bytes()).unwrap();
        let folder = std::env::temp_dir().join(format!("axiom-extras-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("touch.rhai"),
            "fn on_enter(ctx, other) { ctx.state.floor = other; ctx }\n\
             fn update(ctx) { ctx.globals.status = `floor ${ctx.state.floor} names ${ctx.find_all(\"N2\").len()}`; \
             if ctx.time > 3.0 { ctx.destroy = true; } ctx }",
        )
        .unwrap();
        let mut staged = staged.stage_script(2, Some("touch.rhai".into())).unwrap();
        staged.settle_extras();
        let mut game = staged.start_portable_game(&folder).unwrap();
        let step = |game: &mut axiom_game::runtime::GameRuntime, ticks: usize| {
            for _ in 0..ticks {
                game.advance(axiom_game::FIXED_DT).unwrap();
            }
        };
        step(&mut game, 150);
        let y = game.game().node_world(2).unwrap().w_axis.y;
        assert!((y - 1.0).abs() < 0.03, "stands on its second collider: {y}");
        // Contacts of either collider reach the object's script, and the
        // hidden node is not found by its name.
        assert_eq!(
            game.game().behavior_status().as_deref(),
            Some("floor 1 names 1")
        );
        // Destroying the object takes its further components and children
        // along.
        step(&mut game, 60);
        let game = game.game();
        assert!(game.world().get(game.entity_for_node(2).unwrap()).is_err());
        assert!(game
            .world()
            .get(game.entity_for_node(foot).unwrap())
            .is_err());
        assert!(!game.is_active(3));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn components_repeat_copy_move_up_and_go_with_their_object() {
        let quiet = AudioSourceSettings {
            volume: 0.25,
            ..Default::default()
        };
        let project = project().stage_audio(2, Some(Default::default())).unwrap();
        let (staged, second) = project.stage_extra(2, Repeatable::Audio).unwrap();
        let staged = staged.stage_audio(second, Some(quiet.clone())).unwrap();
        #[cfg(feature = "audio")]
        assert_eq!(staged.scene_audio_sources().len(), 2);
        // A copy has both; the copies belong to the new object.
        let clip = staged.export_objects(&[2]).unwrap();
        let (pasted, roots) = staged.stage_paste(&clip, PasteTarget::Beside).unwrap();
        let copies: Vec<u32> = pasted.extras_of(roots[0]).collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(pasted.audio.components[&copies[0]], quiet);
        // Removing the first leaves the second as the object's own.
        let mut removed = staged.stage_audio(2, None).unwrap();
        removed.settle_extras();
        assert_eq!(removed.audio.components[&2], quiet);
        assert!(removed.extras.is_empty() && removed.scene.nodes.len() == 3);
        removed.validated_scene().unwrap();
        // Removing the second takes its node away.
        let mut removed = staged.stage_audio(second, None).unwrap();
        removed.settle_extras();
        assert!(removed.extras.is_empty() && removed.audio.components.contains_key(&2));
        // Deleting the object deletes them all.
        let (deleted, _) = staged.stage_delete(2).unwrap();
        assert!(deleted.extras.is_empty() && deleted.audio.is_empty());
        // The nodes stay with their object, empty and in place.
        assert!(staged.stage_reparent(second, None).is_err());
        assert!(staged.stage_reparent(3, Some(second)).is_err());
        assert!(staged.stage_extra(second, Repeatable::Audio).is_err());
        let text = serde_json::to_string(&staged).unwrap();
        for (from, to) in [
            (r#""component":"audio""#, r#""component":"physics:cloth""#),
            (r#""component":"audio""#, r#""component":"camera""#),
            (r#""owner":2"#, r#""owner":1"#),
        ] {
            assert!(text.contains(from));
            assert!(Project::from_json(text.replace(from, to).as_bytes()).is_err());
        }
    }

    #[test]
    fn joints_constraints_and_shadows_act_on_the_object() {
        let mut staged = project();
        let mut ids = Vec::new();
        for kind in [
            Repeatable::Physics(PhysicsKind::SpringJoint),
            Repeatable::Physics(PhysicsKind::ConstantForce),
            Repeatable::Constraint(ConstraintKind::Position),
            Repeatable::Ui(UiComponentKind::Shadow),
        ] {
            for owner in [true, false] {
                let id = if owner {
                    2
                } else {
                    let (next, id) = staged.stage_extra(2, kind).unwrap();
                    staged = next;
                    ids.push(id);
                    id
                };
                match kind {
                    Repeatable::Physics(kind) => {
                        staged.physics.set(id, kind, Some(kind.defaults())).unwrap()
                    }
                    Repeatable::Constraint(kind) => {
                        staged.constraints.set(id, kind, Some(None)).unwrap()
                    }
                    Repeatable::Ui(kind) => staged.ui.set(id, kind, Some(None)).unwrap(),
                    _ => unreachable!(),
                }
            }
        }
        staged.validated_scene().unwrap();
        let physics = staged.game_physics();
        assert_eq!(physics.all_joints().len(), 2);
        assert!(physics.all_joints().iter().all(|(_, owner, _)| *owner == 2));
        assert_eq!(physics.forces().filter(|(id, _)| *id == 2).count(), 2);
        assert_eq!(staged.game_constraints().more[&2].len(), 1);
        assert_eq!(staged.game_ui().more_shadows.len(), 1);
        let game = staged.start_portable_game(&root()).unwrap();
        drop(game);
        // A joint cannot connect the object to itself, whichever it is.
        let mut wrong = staged.clone();
        let mut settings = wrong.physics.get(ids[0], PhysicsKind::SpringJoint).unwrap();
        settings["connected_body"] = json!(2);
        wrong
            .physics
            .set(ids[0], PhysicsKind::SpringJoint, Some(settings))
            .unwrap();
        assert!(wrong.validated_scene().is_err());
    }
}
