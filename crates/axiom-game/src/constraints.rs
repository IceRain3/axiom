//! Unity's constraints: **Position**, **Rotation**, **Scale**, **Parent**,
//! **Aim** and **Look At Constraint**. Each moves its object (in world
//! space) after everything else has: towards the weighted sources, by the
//! constraint's weight, on the axes it constrains. Children follow their
//! constrained parents. Plain arithmetic, applied wherever world matrices
//! are computed (the game and the editor's views).
use axiom_core::{Error, Result};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Constraints per scene (each kind).
pub const MAX_CONSTRAINTS: usize = 1024;
/// Sources per constraint.
pub const MAX_SOURCES: usize = 16;

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(format!("invalid {what}")))
    }
}

fn finite(values: &[f32]) -> bool {
    values
        .iter()
        .all(|value| value.is_finite() && value.abs() <= 1e6)
}

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

/// An object the constraint follows, with its weight. Parent Constraints
/// also keep each source's offset (in the source's space).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConstraintSource {
    pub object: Option<u32>,
    #[serde(default = "one")]
    pub weight: f32,
    #[serde(default)]
    pub translation_offset: [f32; 3],
    /// Degrees (X, Y, Z).
    #[serde(default)]
    pub rotation_offset: [f32; 3],
}

impl Default for ConstraintSource {
    fn default() -> Self {
        Self {
            object: None,
            weight: 1.0,
            translation_offset: [0.0; 3],
            rotation_offset: [0.0; 3],
        }
    }
}

/// Where an Aim Constraint's up direction comes from.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldUp {
    /// The scene's +Y.
    #[default]
    Scene,
    /// Towards the up object.
    ObjectUp,
    /// The up object's rotation applied to the world up vector.
    ObjectRotationUp,
    /// The world up vector.
    Vector,
    /// No up direction: the smallest turn that aims.
    None,
}

/// The settings of every kind; each kind reads the fields it has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConstraintSettings {
    pub active: bool,
    /// 0 (no effect) … 1 (fully constrained).
    pub weight: f32,
    pub sources: Vec<ConstraintSource>,
    /// Position / scale offset; for Rotation, Aim and Look At the
    /// rotation offset in degrees.
    pub offset: [f32; 3],
    /// Constrained axes (X, Y, Z); Parent: translation axes.
    pub axes: [bool; 3],
    /// Parent: rotation axes.
    pub rotation_axes: [bool; 3],
    /// Aim: the object's axis pointed at the sources, and its up axis.
    pub aim_vector: [f32; 3],
    pub up_vector: [f32; 3],
    pub world_up: WorldUp,
    pub world_up_vector: [f32; 3],
    /// Aim (object up / object rotation up) and Look At (use up object).
    pub world_up_object: Option<u32>,
    /// Look At: turn about the look direction, degrees.
    pub roll: f32,
    /// Look At: up towards `world_up_object` instead of the scene's +Y.
    pub use_up_object: bool,
}

impl Default for ConstraintSettings {
    fn default() -> Self {
        Self {
            active: yes(),
            weight: 1.0,
            sources: Vec::new(),
            offset: [0.0; 3],
            axes: [true; 3],
            rotation_axes: [true; 3],
            aim_vector: [0.0, 0.0, 1.0],
            up_vector: [0.0, 1.0, 0.0],
            world_up: WorldUp::Scene,
            world_up_vector: [0.0, 1.0, 0.0],
            world_up_object: None,
            roll: 0.0,
            use_up_object: false,
        }
    }
}

impl ConstraintSettings {
    pub fn validate(&self, kind: ConstraintKind) -> Result<()> {
        let vector = |v: [f32; 3]| finite(&v) && Vec3::from_array(v).length() > 1e-4;
        let own = format!("a {}", kind.title());
        crate::limits::within(
            &own,
            &[
                ("weight", &[self.weight], 0.0, 1.0),
                ("offset", &self.offset, -1e9, 1e9),
                ("roll", &[self.roll], -1e9, 1e9),
            ],
        )?;
        for source in &self.sources {
            crate::limits::within(
                &format!("a source of {own}"),
                &[
                    ("weight", &[source.weight], 0.0, 1.0),
                    ("translation_offset", &source.translation_offset, -1e9, 1e9),
                    ("rotation_offset", &source.rotation_offset, -1e9, 1e9),
                ],
            )?;
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(Error(format!(
                "{own} has at most {MAX_SOURCES} sources, not {}",
                self.sources.len()
            )));
        }
        if kind == ConstraintKind::Scale && self.offset.contains(&0.0) {
            return Err(Error(
                "the offset of a Scale Constraint is a size: it cannot be 0".into(),
            ));
        }
        check(
            vector(self.aim_vector) && vector(self.up_vector) && vector(self.world_up_vector),
            &format!("{}: a direction has no length", kind.title()),
        )
    }

    /// Defaults of a kind (a Scale Constraint's offset is 1).
    pub fn new(kind: ConstraintKind) -> Self {
        let mut settings = Self::default();
        if kind == ConstraintKind::Scale {
            settings.offset = [1.0; 3];
        }
        settings
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConstraintKind {
    Aim,
    LookAt,
    Parent,
    Position,
    Rotation,
    Scale,
}

impl ConstraintKind {
    pub const ALL: [Self; 6] = [
        Self::Aim,
        Self::LookAt,
        Self::Parent,
        Self::Position,
        Self::Rotation,
        Self::Scale,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Aim => "aim_constraint",
            Self::LookAt => "look_at_constraint",
            Self::Parent => "parent_constraint",
            Self::Position => "position_constraint",
            Self::Rotation => "rotation_constraint",
            Self::Scale => "scale_constraint",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Aim => "Aim Constraint",
            Self::LookAt => "Look At Constraint",
            Self::Parent => "Parent Constraint",
            Self::Position => "Position Constraint",
            Self::Rotation => "Rotation Constraint",
            Self::Scale => "Scale Constraint",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Constraints by kind and object.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConstraintComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub aim: BTreeMap<u32, ConstraintSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub look_at: BTreeMap<u32, ConstraintSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parent: BTreeMap<u32, ConstraintSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub position: BTreeMap<u32, ConstraintSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rotation: BTreeMap<u32, ConstraintSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scale: BTreeMap<u32, ConstraintSettings>,
    /// Further constraints of objects that have several of a kind, applied
    /// after their own in this order (set up for a game, never saved here).
    #[serde(skip)]
    pub more: BTreeMap<u32, Vec<(ConstraintKind, ConstraintSettings)>>,
}

impl ConstraintComponents {
    pub fn map(&self, kind: ConstraintKind) -> &BTreeMap<u32, ConstraintSettings> {
        match kind {
            ConstraintKind::Aim => &self.aim,
            ConstraintKind::LookAt => &self.look_at,
            ConstraintKind::Parent => &self.parent,
            ConstraintKind::Position => &self.position,
            ConstraintKind::Rotation => &self.rotation,
            ConstraintKind::Scale => &self.scale,
        }
    }

    fn map_mut(&mut self, kind: ConstraintKind) -> &mut BTreeMap<u32, ConstraintSettings> {
        match kind {
            ConstraintKind::Aim => &mut self.aim,
            ConstraintKind::LookAt => &mut self.look_at,
            ConstraintKind::Parent => &mut self.parent,
            ConstraintKind::Position => &mut self.position,
            ConstraintKind::Rotation => &mut self.rotation,
            ConstraintKind::Scale => &mut self.scale,
        }
    }

    pub fn is_empty(&self) -> bool {
        ConstraintKind::ALL
            .into_iter()
            .all(|kind| self.map(kind).is_empty())
            && self.more.is_empty()
    }

    /// Hand the constraint of `from` to `to`, after the ones `to` has.
    pub fn repeat(&mut self, from: u32, to: u32, kind: ConstraintKind) {
        if let Some(settings) = self.map_mut(kind).remove(&from) {
            self.more.entry(to).or_default().push((kind, settings));
        }
    }

    pub fn objects(&self) -> BTreeSet<u32> {
        ConstraintKind::ALL
            .into_iter()
            .flat_map(|kind| self.map(kind).keys().copied())
            .collect()
    }

    pub fn has(&self, id: u32, kind: ConstraintKind) -> bool {
        self.map(kind).contains_key(&id)
    }

    pub fn kinds(&self, id: u32) -> Vec<ConstraintKind> {
        ConstraintKind::ALL
            .into_iter()
            .filter(|kind| self.has(id, *kind))
            .collect()
    }

    /// The constraints of an object in the order they are applied.
    fn of(&self, id: u32) -> impl Iterator<Item = (ConstraintKind, &ConstraintSettings)> {
        let own = ConstraintKind::ALL
            .into_iter()
            .filter_map(move |kind| Some((kind, self.map(kind).get(&id)?)));
        let more = self.more.get(&id).into_iter().flatten();
        own.chain(more.map(|(kind, settings)| (*kind, settings)))
    }

    /// Whether anything constrains the object itself.
    fn constrains(&self, id: u32) -> bool {
        self.of(id).next().is_some()
    }

    pub fn get(&self, id: u32, kind: ConstraintKind) -> Value {
        self.map(kind)
            .get(&id)
            .and_then(|settings| serde_json::to_value(settings).ok())
            .unwrap_or(Value::Null)
    }

    /// Add (`Some(None)`: defaults), replace or remove (`None`).
    pub fn set(
        &mut self,
        id: u32,
        kind: ConstraintKind,
        settings: Option<Option<Value>>,
    ) -> Result<()> {
        match settings {
            None => {
                self.map_mut(kind)
                    .remove(&id)
                    .ok_or_else(|| Error(format!("the object has no {}", kind.title())))?;
            }
            Some(value) => {
                let settings = match value {
                    None => ConstraintSettings::new(kind),
                    Some(value) => {
                        serde_json::from_value(value).map_err(|error| Error(error.to_string()))?
                    }
                };
                settings.validate(kind)?;
                self.map_mut(kind).insert(id, settings);
            }
        }
        Ok(())
    }

    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        for kind in ConstraintKind::ALL {
            let map = self.map(kind);
            let count = crate::limits::of_the_scene(map.keys());
            crate::limits::check(&format!("{}s", kind.title()), MAX_CONSTRAINTS, count)?;
            let more = self.more.iter().flat_map(|(&id, list)| {
                list.iter()
                    .filter(move |(other, _)| *other == kind)
                    .map(move |(_, settings)| (id, settings))
            });
            let own = map.iter().map(|(&id, settings)| (id, settings));
            for (id, settings) in own.chain(more) {
                settings.validate(kind)?;
                let references = settings
                    .sources
                    .iter()
                    .filter_map(|source| source.object)
                    .chain(settings.world_up_object);
                if !known(id) {
                    return Err(Error("constraint on an unknown object".into()));
                }
                for reference in references {
                    if !known(reference) {
                        return Err(Error("a constraint source is an unknown object".into()));
                    }
                    if reference == id {
                        return Err(Error("a constraint cannot follow its own object".into()));
                    }
                }
            }
        }
        Ok(())
    }

    /// Keep objects `keep` accepts; references to dropped objects clear.
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        for kind in ConstraintKind::ALL {
            let map = self.map_mut(kind);
            map.retain(|id, _| keep(*id));
            for settings in map.values_mut() {
                for source in &mut settings.sources {
                    source.object = source.object.filter(|id| keep(*id));
                }
                settings.world_up_object = settings.world_up_object.filter(|id| keep(*id));
            }
        }
    }

    /// Copy `source`'s constraints in `from` onto `target`; references go
    /// through `map` (kept when it gives no number).
    pub fn copy_object(
        &mut self,
        from: &Self,
        source: u32,
        target: u32,
        map: &dyn Fn(u32) -> Option<u32>,
    ) {
        let remap = |id: Option<u32>| id.map(|id| map(id).unwrap_or(id));
        for kind in ConstraintKind::ALL {
            if let Some(settings) = from.map(kind).get(&source) {
                let mut settings = settings.clone();
                for source in &mut settings.sources {
                    source.object = remap(source.object);
                }
                settings.world_up_object = remap(settings.world_up_object);
                self.map_mut(kind).insert(target, settings);
            }
        }
    }

    /// Renumber objects; components `map` gives no number are dropped.
    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> Self {
        let mut out = Self::default();
        for old in self.objects() {
            if let Some(new) = map(old) {
                out.copy_object(self, old, new, &map);
            }
        }
        out
    }

    /// Mutable settings (activation in the editor).
    pub fn settings_mut(
        &mut self,
        id: u32,
        kind: ConstraintKind,
    ) -> Option<&mut ConstraintSettings> {
        self.map_mut(kind).get_mut(&id)
    }
}

// ------------------------------------------------------------- solving

fn euler(degrees: [f32; 3]) -> Quat {
    let [x, y, z] = degrees.map(f32::to_radians);
    Quat::from_euler(EulerRot::YXZ, y, x, z)
}

fn degrees(rotation: Quat) -> [f32; 3] {
    let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

/// The weighted sources with a matrix: (world, weight).
fn sources<'a>(
    settings: &'a ConstraintSettings,
    world: &'a dyn Fn(u32) -> Option<Mat4>,
) -> impl Iterator<Item = (&'a ConstraintSource, Mat4, f32)> + 'a {
    let total: f32 = settings
        .sources
        .iter()
        .filter(|source| source.object.and_then(world).is_some())
        .map(|source| source.weight)
        .sum();
    settings.sources.iter().filter_map(move |source| {
        let matrix = source.object.and_then(world)?;
        (total > 1e-6 && source.weight > 0.0).then_some((source, matrix, source.weight / total))
    })
}

/// A weighted average of rotations (hemisphere-aligned, normalized).
fn blend(rotations: impl Iterator<Item = (Quat, f32)>) -> Option<Quat> {
    let mut sum = glam::Vec4::ZERO;
    let mut first: Option<Quat> = None;
    for (rotation, weight) in rotations {
        let reference = *first.get_or_insert(rotation);
        let rotation = if reference.dot(rotation) < 0.0 {
            -rotation
        } else {
            rotation
        };
        sum += glam::Vec4::from(rotation) * weight;
    }
    (sum.length() > 1e-6).then(|| Quat::from_vec4(sum).normalize())
}

/// Keep the constrained axes (as Euler angles) of `target`, the rest of
/// `current`.
fn mask_rotation(current: Quat, target: Quat, axes: [bool; 3]) -> Quat {
    if axes == [true; 3] {
        return target;
    }
    let (mut now, wanted) = (degrees(current), degrees(target));
    for axis in 0..3 {
        if axes[axis] {
            now[axis] = wanted[axis];
        }
    }
    euler(now)
}

fn mask(current: Vec3, target: Vec3, axes: [bool; 3]) -> Vec3 {
    Vec3::new(
        if axes[0] { target.x } else { current.x },
        if axes[1] { target.y } else { current.y },
        if axes[2] { target.z } else { current.z },
    )
}

/// A rotation turning `aim` to `direction` with `up` towards `up_target`
/// (the smallest turn without one).
fn aim_rotation(aim: Vec3, up: Vec3, direction: Vec3, up_target: Option<Vec3>) -> Option<Quat> {
    let (aim, direction) = (aim.try_normalize()?, direction.try_normalize()?);
    let Some(up_target) = up_target else {
        return Some(Quat::from_rotation_arc(aim, direction));
    };
    let frame = |forward: Vec3, up: Vec3| -> Option<Mat3> {
        let side = up.cross(forward).try_normalize()?;
        Some(Mat3::from_cols(side, forward.cross(side), forward))
    };
    let target = frame(direction, up_target).or_else(|| frame(direction, Vec3::X))?;
    let local = frame(aim, up).or_else(|| frame(aim, Vec3::X))?;
    Some(Quat::from_mat3(&(target * local.transpose())).normalize())
}

/// Where a constraint moves its object: the new world matrix from the
/// current one (None: no change — inactive, no sources).
pub fn solve(
    kind: ConstraintKind,
    settings: &ConstraintSettings,
    current: Mat4,
    world: &dyn Fn(u32) -> Option<Mat4>,
) -> Option<Mat4> {
    if !settings.active || settings.weight <= 0.0 {
        return None;
    }
    let (scale, rotation, translation) = current.to_scale_rotation_translation();
    let weighted: Vec<(&ConstraintSource, Mat4, f32)> = sources(settings, world).collect();
    if weighted.is_empty() {
        return None;
    }
    let position_of = |matrix: &Mat4| matrix.w_axis.truncate();
    let average_position: Vec3 = weighted
        .iter()
        .map(|(_, matrix, weight)| position_of(matrix) * *weight)
        .sum();
    let offset = Vec3::from_array(settings.offset);
    let w = settings.weight;
    let (mut scale_out, mut rotation_out, mut translation_out) = (scale, rotation, translation);
    match kind {
        ConstraintKind::Position => {
            let target = mask(translation, average_position + offset, settings.axes);
            translation_out = translation.lerp(target, w);
        }
        ConstraintKind::Rotation => {
            let sources = weighted
                .iter()
                .map(|(_, matrix, weight)| (matrix.to_scale_rotation_translation().1, *weight));
            let target = blend(sources)? * euler(settings.offset);
            rotation_out = rotation.slerp(mask_rotation(rotation, target, settings.axes), w);
        }
        ConstraintKind::Scale => {
            let target: Vec3 = weighted
                .iter()
                .map(|(_, matrix, weight)| matrix.to_scale_rotation_translation().0 * *weight)
                .sum::<Vec3>()
                * offset;
            scale_out = scale.lerp(mask(scale, target, settings.axes), w);
        }
        ConstraintKind::Parent => {
            let placed: Vec<(Mat4, f32)> = weighted
                .iter()
                .map(|(source, matrix, weight)| {
                    (
                        *matrix
                            * Mat4::from_rotation_translation(
                                euler(source.rotation_offset),
                                Vec3::from_array(source.translation_offset),
                            ),
                        *weight,
                    )
                })
                .collect();
            let position: Vec3 = placed
                .iter()
                .map(|(matrix, weight)| matrix.w_axis.truncate() * *weight)
                .sum();
            let target = blend(
                placed
                    .iter()
                    .map(|(matrix, weight)| (matrix.to_scale_rotation_translation().1, *weight)),
            )?;
            translation_out = translation.lerp(mask(translation, position, settings.axes), w);
            rotation_out =
                rotation.slerp(mask_rotation(rotation, target, settings.rotation_axes), w);
        }
        ConstraintKind::Aim | ConstraintKind::LookAt => {
            let direction = average_position - translation;
            let up_object = settings.world_up_object.and_then(world);
            let (aim, up, up_target) = if kind == ConstraintKind::LookAt {
                let up_target = match (settings.use_up_object, up_object) {
                    (true, Some(matrix)) => Some(position_of(&matrix) - translation),
                    _ => Some(Vec3::Y),
                };
                (Vec3::Z, Vec3::Y, up_target)
            } else {
                let world_up = Vec3::from_array(settings.world_up_vector);
                let up_target = match settings.world_up {
                    WorldUp::Scene => Some(Vec3::Y),
                    WorldUp::Vector => Some(world_up),
                    WorldUp::ObjectUp => up_object.map(|m| position_of(&m) - translation),
                    WorldUp::ObjectRotationUp => {
                        up_object.map(|m| m.to_scale_rotation_translation().1 * world_up)
                    }
                    WorldUp::None => None,
                };
                (
                    Vec3::from_array(settings.aim_vector),
                    Vec3::from_array(settings.up_vector),
                    up_target,
                )
            };
            let mut target = aim_rotation(aim, up, direction, up_target)?;
            if kind == ConstraintKind::LookAt {
                target *= Quat::from_rotation_z(settings.roll.to_radians());
            }
            target *= euler(settings.offset);
            rotation_out = rotation.slerp(mask_rotation(rotation, target, settings.axes), w);
        }
    }
    let result = Mat4::from_scale_rotation_translation(scale_out, rotation_out, translation_out);
    result.is_finite().then_some(result)
}

/// Offsets that keep an object where it is now (Unity's Activate): from
/// its world matrix `current` and the sources' matrices.
pub fn activate(
    kind: ConstraintKind,
    settings: &mut ConstraintSettings,
    current: Mat4,
    world: &dyn Fn(u32) -> Option<Mat4>,
) {
    let (scale, rotation, translation) = current.to_scale_rotation_translation();
    match kind {
        ConstraintKind::Position => {
            let mut zero = settings.clone();
            zero.offset = [0.0; 3];
            zero.weight = 1.0;
            zero.axes = [true; 3];
            if let Some(matrix) = solve(kind, &zero, current, world) {
                settings.offset = (translation - matrix.w_axis.truncate()).to_array();
            }
        }
        ConstraintKind::Scale => {
            let mut unit = settings.clone();
            unit.offset = [1.0; 3];
            unit.weight = 1.0;
            unit.axes = [true; 3];
            if let Some(matrix) = solve(kind, &unit, current, world) {
                let base = matrix.to_scale_rotation_translation().0;
                settings.offset = (scale / base.max(Vec3::splat(1e-4))).to_array();
            }
        }
        ConstraintKind::Parent => {
            for source in &mut settings.sources {
                if let Some(matrix) = source.object.and_then(world) {
                    let local = matrix.inverse() * current;
                    let (_, local_rotation, local_translation) =
                        local.to_scale_rotation_translation();
                    source.translation_offset = local_translation.to_array();
                    source.rotation_offset = degrees(local_rotation);
                }
            }
        }
        ConstraintKind::Rotation | ConstraintKind::Aim | ConstraintKind::LookAt => {
            let mut zero = settings.clone();
            zero.offset = [0.0; 3];
            zero.weight = 1.0;
            zero.axes = [true; 3];
            if let Some(matrix) = solve(kind, &zero, current, world) {
                let base = matrix.to_scale_rotation_translation().1;
                settings.offset = degrees(base.inverse() * rotation);
            }
        }
    }
}

/// Apply every constraint to `worlds` (one per object, in `ids` order,
/// with parent indices). Constrained objects move; children that follow
/// their parent (`follows`) come along through their local matrices.
pub fn apply(
    components: &ConstraintComponents,
    ids: &[u32],
    parents: &[Option<usize>],
    locals: &dyn Fn(usize) -> Mat4,
    follows: &dyn Fn(usize) -> bool,
    worlds: &mut [Mat4],
) {
    if components.is_empty() || ids.len() != worlds.len() || parents.len() != ids.len() {
        return;
    }
    let index: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let known = |id: u32| index.get(&id).copied();
    apply_among(components, ids, parents, locals, follows, &known, worlds);
}

/// [`apply`] for a caller that knows where every object is (`index`).
pub fn apply_among(
    components: &ConstraintComponents,
    ids: &[u32],
    parents: &[Option<usize>],
    locals: &dyn Fn(usize) -> Mat4,
    follows: &dyn Fn(usize) -> bool,
    index: &dyn Fn(u32) -> Option<usize>,
    worlds: &mut [Mat4],
) {
    // Only constrained objects and what is under them can move.
    const UNKNOWN: u8 = 0;
    const STAYS: u8 = 1;
    const MOVES: u8 = 2;
    let mut state = vec![UNKNOWN; ids.len()];
    let mut constrained = false;
    let mut owners = components.objects();
    owners.extend(components.more.keys().copied());
    for at in owners.into_iter().filter_map(index) {
        state[at] = MOVES;
        constrained = true;
    }
    if !constrained {
        return;
    }
    let mut chain = Vec::new();
    for start in 0..ids.len() {
        let mut at = Some(start);
        while let Some(here) = at.filter(|&at| state[at] == UNKNOWN && chain.len() <= ids.len()) {
            chain.push(here);
            at = parents[here];
        }
        let found = at.map_or(STAYS, |known| state[known].max(STAYS));
        chain.drain(..).for_each(|here| state[here] = found);
    }
    let depth = |at: usize| {
        let (mut depth, mut current) = (0, at);
        while let Some(parent) = parents[current].filter(|_| depth <= ids.len()) {
            (depth, current) = (depth + 1, parent);
        }
        depth
    };
    // Parents before children, by index at the same depth.
    let mut order: Vec<usize> = (0..ids.len()).filter(|&at| state[at] == MOVES).collect();
    order.sort_by_cached_key(|&at| depth(at));
    let mut dirty = vec![false; ids.len()];
    for at in order {
        if let Some(parent) = parents[at] {
            if dirty[parent] && follows(at) {
                worlds[at] = worlds[parent] * locals(at);
                dirty[at] = true;
            }
        }
        for (kind, settings) in components.of(ids[at]) {
            let solved = {
                let snapshot: &[Mat4] = worlds;
                let world = |id: u32| index(id).map(|slot| snapshot[slot]);
                solve(kind, settings, snapshot[at], &world)
            };
            if let Some(matrix) = solved {
                worlds[at] = matrix;
                dirty[at] = true;
            }
        }
    }
}

/// The objects of a scene as [`apply_to`] looks at them: one at a time.
pub trait Placement {
    fn count(&self) -> usize;
    fn id(&self, at: usize) -> u32;
    fn index(&self, id: u32) -> Option<usize>;
    fn parent(&self, at: usize) -> Option<usize>;
    /// Whether the object goes where its parent goes.
    fn follows(&self, at: usize) -> bool;
    /// The matrix relative to the parent.
    fn local(&self, at: usize) -> Mat4;
    /// The world matrix before any constraint.
    fn unconstrained(&self, at: usize) -> Mat4;
}

/// The world matrix of one object, the same as [`apply`] gives it, from
/// only the objects it depends on: its parents and what they follow.
pub fn apply_to(components: &ConstraintComponents, scene: &impl Placement, target: usize) -> Mat4 {
    let limit = scene.count();
    // An object goes where its parent goes until something drives it.
    let up = |at: usize| scene.parent(at).filter(|_| scene.follows(at));
    let mut current = Some(target);
    let mut steps = 0;
    while let Some(at) = current.filter(|&at| !components.constrains(scene.id(at))) {
        steps += 1;
        current = up(at).filter(|_| steps <= limit);
    }
    if current.is_none() {
        return scene.unconstrained(target);
    }
    // Parents before children, then by index: the order of `apply`, where a
    // source later in it counts as it was before its own constraints.
    let rank = |at: usize| {
        let (mut depth, mut current) = (0, at);
        while let Some(parent) = scene.parent(current).filter(|_| depth <= limit) {
            depth += 1;
            current = parent;
        }
        (depth, at)
    };
    let mut needed = BTreeSet::new();
    let mut open = vec![rank(target)];
    while let Some(place) = open.pop() {
        if !needed.insert(place) {
            continue;
        }
        let at = place.1;
        open.extend(up(at).map(rank));
        for (_, settings) in components.of(scene.id(at)) {
            let sources = settings.sources.iter().filter_map(|source| source.object);
            let earlier = sources
                .chain(settings.world_up_object)
                .filter_map(|id| Some(rank(scene.index(id)?)))
                .filter(|&other| other < place);
            open.extend(earlier);
        }
    }
    // Matrix, and whether a constraint moved the object or a parent.
    let mut done: HashMap<usize, (Mat4, bool)> = HashMap::with_capacity(needed.len());
    for (_, at) in needed {
        let moved = up(at).and_then(|parent| done.get(&parent).filter(|(_, moved)| *moved));
        let (mut matrix, mut dirty) = match moved {
            Some((parent, _)) => (*parent * scene.local(at), true),
            None => (scene.unconstrained(at), false),
        };
        for (kind, settings) in components.of(scene.id(at)) {
            let world = |id: u32| {
                let source = scene.index(id)?;
                Some(match done.get(&source) {
                    _ if source == at => matrix,
                    Some((settled, _)) => *settled,
                    None => scene.unconstrained(source),
                })
            };
            if let Some(solved) = solve(kind, settings, matrix, &world) {
                matrix = solved;
                dirty = true;
            }
        }
        done.insert(at, (matrix, dirty));
    }
    done[&target].0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, y, z))
    }

    fn with(sources: &[(u32, f32)]) -> ConstraintSettings {
        ConstraintSettings {
            sources: sources
                .iter()
                .map(|&(object, weight)| ConstraintSource {
                    object: Some(object),
                    weight,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn position_rotation_and_scale_follow_weighted_sources() {
        let worlds = BTreeMap::from([
            (2, at(4.0, 0.0, 0.0)),
            (
                3,
                Mat4::from_scale_rotation_translation(
                    Vec3::splat(3.0),
                    Quat::from_rotation_y(1.0),
                    Vec3::new(0.0, 4.0, 0.0),
                ),
            ),
        ]);
        let world = |id: u32| worlds.get(&id).copied();
        let mut settings = with(&[(2, 1.0), (3, 1.0)]);
        let moved = solve(
            ConstraintKind::Position,
            &settings,
            at(0.0, 0.0, 9.0),
            &world,
        )
        .unwrap();
        assert!(moved.w_axis.truncate().distance(Vec3::new(2.0, 2.0, 0.0)) < 1e-4);
        settings.axes = [true, false, false];
        settings.weight = 0.5;
        let moved = solve(
            ConstraintKind::Position,
            &settings,
            at(0.0, 0.0, 9.0),
            &world,
        )
        .unwrap();
        assert!(moved.w_axis.truncate().distance(Vec3::new(1.0, 0.0, 9.0)) < 1e-4);
        let rotation = solve(
            ConstraintKind::Rotation,
            &with(&[(3, 1.0)]),
            Mat4::IDENTITY,
            &world,
        )
        .unwrap();
        let (_, quat, _) = rotation.to_scale_rotation_translation();
        assert!(quat.angle_between(Quat::from_rotation_y(1.0)) < 1e-3);
        let mut scale = with(&[(3, 1.0)]);
        scale.offset = [2.0, 1.0, 1.0];
        let scaled = solve(ConstraintKind::Scale, &scale, Mat4::IDENTITY, &world).unwrap();
        let (size, _, _) = scaled.to_scale_rotation_translation();
        assert!(size.distance(Vec3::new(6.0, 3.0, 3.0)) < 1e-3);
        // Inactive or without sources: no change.
        let mut off = with(&[(2, 1.0)]);
        off.active = false;
        assert!(solve(ConstraintKind::Position, &off, Mat4::IDENTITY, &world).is_none());
        assert!(solve(
            ConstraintKind::Position,
            &with(&[(9, 1.0)]),
            Mat4::IDENTITY,
            &world
        )
        .is_none());
    }

    #[test]
    fn aim_and_look_at_point_the_object_and_parent_carries_it() {
        let worlds = BTreeMap::from([(2, at(5.0, 0.0, 0.0)), (4, at(0.0, 5.0, 0.0))]);
        let world = |id: u32| worlds.get(&id).copied();
        let looked = solve(
            ConstraintKind::LookAt,
            &with(&[(2, 1.0)]),
            Mat4::IDENTITY,
            &world,
        )
        .unwrap();
        let forward = looked.transform_vector3(Vec3::Z);
        assert!(forward.distance(Vec3::X) < 1e-4, "{forward}");
        assert!(
            looked.transform_vector3(Vec3::Y).distance(Vec3::Y) < 1e-4,
            "upright"
        );
        let mut aim = with(&[(4, 1.0)]);
        aim.aim_vector = [0.0, 1.0, 0.0];
        aim.up_vector = [0.0, 0.0, 1.0];
        let aimed = solve(ConstraintKind::Aim, &aim, Mat4::IDENTITY, &world).unwrap();
        assert!(aimed.transform_vector3(Vec3::Y).distance(Vec3::Y) < 1e-4);
        aim.world_up = WorldUp::None;
        assert!(solve(ConstraintKind::Aim, &aim, Mat4::IDENTITY, &world).is_some());
        // A Parent Constraint activated keeps its offset to the source.
        let mut parent = with(&[(2, 1.0)]);
        let child = at(5.0, 1.0, 0.0);
        activate(ConstraintKind::Parent, &mut parent, child, &world);
        assert_eq!(parent.sources[0].translation_offset, [0.0, 1.0, 0.0]);
        let turned = BTreeMap::from([(
            2,
            Mat4::from_rotation_translation(
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                Vec3::new(5.0, 0.0, 0.0),
            ),
        )]);
        let world = |id: u32| turned.get(&id).copied();
        let carried = solve(ConstraintKind::Parent, &parent, child, &world).unwrap();
        assert!(carried.w_axis.truncate().distance(Vec3::new(4.0, 0.0, 0.0)) < 1e-4);
    }

    #[test]
    fn activation_keeps_the_pose_and_children_follow() {
        let worlds = BTreeMap::from([(2, at(4.0, 0.0, 0.0))]);
        let world = |id: u32| worlds.get(&id).copied();
        let mut settings = with(&[(2, 1.0)]);
        let current =
            Mat4::from_rotation_translation(Quat::from_rotation_y(0.3), Vec3::new(1.0, 2.0, 3.0));
        activate(ConstraintKind::Position, &mut settings, current, &world);
        let kept = solve(ConstraintKind::Position, &settings, current, &world).unwrap();
        assert!(kept.w_axis.truncate().distance(Vec3::new(1.0, 2.0, 3.0)) < 1e-4);
        activate(ConstraintKind::LookAt, &mut settings, current, &world);
        let kept = solve(ConstraintKind::LookAt, &settings, current, &world).unwrap();
        let (_, rotation, _) = kept.to_scale_rotation_translation();
        assert!(rotation.angle_between(Quat::from_rotation_y(0.3)) < 1e-3);
        // Object 1 follows 2; its child 3 comes along.
        let mut components = ConstraintComponents::default();
        components
            .set(
                1,
                ConstraintKind::Position,
                Some(Some(serde_json::json!({
                    "sources": [{"object": 2}]
                }))),
            )
            .unwrap();
        let ids = [1, 2, 3];
        let parents = [None, None, Some(0)];
        let locals = |at: usize| {
            if at == 2 {
                Mat4::from_translation(Vec3::Y)
            } else {
                Mat4::IDENTITY
            }
        };
        let mut worlds = [
            Mat4::IDENTITY,
            at(4.0, 0.0, 0.0),
            Mat4::from_translation(Vec3::Y),
        ];
        apply(&components, &ids, &parents, &locals, &|_| true, &mut worlds);
        assert!(
            worlds[0]
                .w_axis
                .truncate()
                .distance(Vec3::new(4.0, 0.0, 0.0))
                < 1e-4
        );
        assert!(
            worlds[2]
                .w_axis
                .truncate()
                .distance(Vec3::new(4.0, 1.0, 0.0))
                < 1e-4
        );
        assert!(components.validate(|id| id < 4).is_ok());
        assert!(components.validate(|id| id != 2).is_err());
        let mut own = components.clone();
        own.position.get_mut(&1).unwrap().sources[0].object = Some(1);
        assert!(own.validate(|_| true).is_err());
        let copied = components.rekey(|id| (id == 1).then_some(10));
        assert_eq!(copied.position[&10].sources[0].object, Some(2));
        components.retain(|id| id != 2);
        assert_eq!(components.position[&1].sources[0].object, None);
    }

    /// A made-up scene for comparing `apply_to` with `apply`.
    struct Scattered {
        parents: Vec<Option<usize>>,
        locals: Vec<Mat4>,
        /// Objects placed by something else (physics, agents).
        driven: Vec<Option<Mat4>>,
    }

    impl Placement for Scattered {
        fn count(&self) -> usize {
            self.parents.len()
        }
        fn id(&self, at: usize) -> u32 {
            at as u32 + 1
        }
        fn index(&self, id: u32) -> Option<usize> {
            let at = (id as usize).checked_sub(1)?;
            (at < self.count()).then_some(at)
        }
        fn parent(&self, at: usize) -> Option<usize> {
            self.parents[at]
        }
        fn follows(&self, at: usize) -> bool {
            self.driven[at].is_none()
        }
        fn local(&self, at: usize) -> Mat4 {
            self.locals[at]
        }
        fn unconstrained(&self, at: usize) -> Mat4 {
            match (self.driven[at], self.parents[at]) {
                (Some(matrix), _) => matrix,
                (None, Some(parent)) => self.unconstrained(parent) * self.locals[at],
                (None, None) => self.locals[at],
            }
        }
    }

    #[test]
    fn one_object_is_placed_as_with_all_of_them() {
        let mut seed = 7_u32;
        let mut roll = |sides: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % sides
        };
        for round in 0..200 {
            let count = 24;
            let mut scene = Scattered {
                parents: Vec::new(),
                locals: Vec::new(),
                driven: Vec::new(),
            };
            for at in 0..count {
                let parent = (at >= 4 && roll(3) > 0).then(|| roll(at as u32) as usize);
                scene.parents.push(parent);
                let mut place = || {
                    Mat4::from_rotation_translation(
                        Quat::from_rotation_y(roll(60) as f32 * 0.1),
                        Vec3::new(roll(9) as f32, roll(9) as f32, roll(9) as f32),
                    )
                };
                let (local, driven) = (place(), place());
                scene.locals.push(local);
                scene.driven.push((roll(6) == 0).then_some(driven));
            }
            if round % 2 == 0 {
                // Children before their parents.
                scene.parents.reverse();
                for parent in scene.parents.iter_mut().flatten() {
                    *parent = count - 1 - *parent;
                }
            }
            let mut components = ConstraintComponents::default();
            for _ in 0..roll(8) {
                let owner = roll(count as u32) + 1;
                let kind = ConstraintKind::ALL[roll(6) as usize];
                let mut settings = ConstraintSettings::new(kind);
                for _ in 0..=roll(2) {
                    settings.sources.push(ConstraintSource {
                        // Sometimes an object that is not there.
                        object: Some(roll(count as u32 + 1) + 1).filter(|id| *id != owner),
                        weight: 1.0,
                        ..Default::default()
                    });
                }
                if roll(3) == 0 {
                    components
                        .more
                        .entry(owner)
                        .or_default()
                        .push((kind, settings));
                } else {
                    components.map_mut(kind).insert(owner, settings);
                }
            }
            let mut worlds: Vec<Mat4> = (0..count).map(|at| scene.unconstrained(at)).collect();
            let ids: Vec<u32> = (0..count).map(|at| scene.id(at)).collect();
            apply(
                &components,
                &ids,
                &scene.parents,
                &|at| scene.locals[at],
                &|at| scene.follows(at),
                &mut worlds,
            );
            for (at, world) in worlds.iter().enumerate() {
                let alone = apply_to(&components, &scene, at);
                assert!(
                    alone.abs_diff_eq(*world, 1e-3),
                    "round {round}, object {at}: {alone} instead of {world}"
                );
            }
        }
    }

    #[test]
    fn long_chains_of_constraints_are_followed() {
        let count = 1000;
        let scene = Scattered {
            parents: vec![None; count],
            locals: (0..count).map(|x| at(x as f32, 0.0, 0.0)).collect(),
            driven: vec![None; count],
        };
        let mut components = ConstraintComponents::default();
        for id in 2..=count as u32 {
            // Two sources each: a tree of all ways would never end.
            let sources = [(id - 1, 1.0), ((id - 2).max(1), 1.0)];
            components.position.insert(id, with(&sources));
        }
        let place = apply_to(&components, &scene, count - 1);
        assert!(place.w_axis.truncate().length() < 1e-3, "{place}");
    }
}
