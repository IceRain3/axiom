//! The running scene: objects with their transforms, hierarchy, names and
//! switches, the world holding their bodies and the runtimes of their
//! components. [`crate::Game`] owns it; while scripts run it is lent to
//! them, so what one script changes the next one sees.
use crate::animators::ClipChange;
use crate::places::Tracked;
use crate::{
    animators, constraints, events::PointerInput, media, navigation, physics_runtime, players, ui,
    ui_widgets,
};
use axiom_animation::model::{Property, Value as ClipValue};
use axiom_animation::RuntimePose;
use axiom_core::{Error, Result};
use axiom_physics::parts::{self, ColliderPart};
use axiom_physics::{Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Mat4, Quat, Vec3, Vec4};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

/// Farthest coordinate of an object.
pub(crate) const MAX_COORDINATE: f32 = 100_000.0;
/// Deepest hierarchy followed.
const MAX_DEPTH: usize = 256;

/// An object as the scene (or prefab) has it, restored by a reset and when
/// a pooled object goes back to its pool.
#[derive(Clone, Default)]
pub(crate) struct Authored {
    pub frozen: bool,
    pub rotates: bool,
    pub parent: Option<usize>,
    pub local: Mat4,
    pub matrix: Mat4,
    pub name: String,
    pub tag: String,
    pub active: bool,
}

pub(crate) struct Object {
    pub node: u32,
    pub name: String,
    pub tag: String,
    pub entity: u32,
    pub asset: Option<String>,
    /// The last known world matrix: objects without a parent stand here,
    /// bodies take their scale (and rotation, unless they turn) from it.
    pub matrix: Mat4,
    /// Parent object index and the transform relative to it: undriven
    /// children follow a moving (scripted, animated or simulated) parent.
    pub parent: Option<usize>,
    pub local: Mat4,
    pub children: Vec<usize>,
    pub pickup: bool,
    pub render_proxy: bool,
    /// The object's offset and rotation in its body's frame: drawn at
    /// body position − q·offset with rotation q·rotation.
    pub body_offset: Vec3,
    pub body_rotation: Quat,
    /// The object this hidden node holds a further component of.
    pub extra_of: Option<u32>,
    /// The object's own switch (`SetActive`); it is in the world while its
    /// parents are active too.
    pub active: bool,
    /// A script placed it: animation no longer does.
    pub moved: bool,
    /// Its body is turned but does not rotate: held by locks nobody asked
    /// for, which go as soon as something is to turn it.
    pub frozen: bool,
    /// Whether its body turns when it is pushed.
    pub rotates: bool,
    /// The rotation and value of the last `ctx.yaw = …` (reads give it
    /// back exactly while the object stays turned so).
    pub yaw: Option<(Quat, f32)>,
    /// Mass to return to when a kinematic body is let go.
    pub mass: f32,
    pub authored: Authored,
}

/// Turn a box, a capsule or a hull; one that stands straight needs no angular state.
pub(crate) fn orient(body: &mut Body3d, turn: Quat) {
    use axiom_physics::ColliderShape::{Box, Capsule, Convex};
    let turn = turn.normalize();
    if let Some(angular) = &mut body.angular {
        angular.orientation = turn.to_array();
    } else if matches!(body.shape, Box | Capsule | Convex) && turn.w.abs() < 0.999_999_9 {
        body.angular = Some(axiom_physics::AngularMotion {
            orientation: turn.to_array(),
            velocity: [0.0; 3],
        });
    }
}

/// Keep a turned body as it is when it does not rotate. Whether it had to
/// be locked for that.
pub(crate) fn freeze(body: &mut Body3d, rotates: bool) -> bool {
    use axiom_physics::lock::ALL_ROTATION;
    let locks = !rotates && body.angular.is_some() && body.locks & ALL_ROTATION != ALL_ROTATION;
    if locks {
        body.locks |= ALL_ROTATION;
    }
    locks
}

/// Objects of a prefab kept ready for `ctx.instantiate`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pool {
    /// The prefab file scripts name.
    pub path: String,
    /// The root object of each instance.
    pub roots: Vec<u32>,
}

/// One pool while the game runs.
#[derive(Default)]
pub(crate) struct Spawner {
    pub path: String,
    /// Every object of an instance, its root first.
    pub instances: Vec<Vec<usize>>,
    /// Instances not in the game, the next one last.
    pub free: Vec<usize>,
    pub warned: bool,
}

/// Looks of one object that scripts change and hosts draw. `None`: the
/// object has no such component.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// Multiplies the material's colour.
    pub color: Option<[f32; 3]>,
    /// How opaque the mesh is; none: wholly.
    pub opacity: Option<f32>,
    /// Numbers for custom shaders.
    pub values: [f32; 4],
    /// How the material glows instead of its own way.
    pub glow: Option<[f32; 3]>,
    /// How much of its shapes the mesh has.
    pub shapes: Option<ShapesLook>,
    /// The mesh is not drawn (Unity's `renderer.enabled = false`).
    pub hidden: bool,
    /// Drawn over the world, with all that is under it.
    pub front: bool,
    /// The asset and the material a script gave it instead of its own.
    pub model: Option<std::sync::Arc<str>>,
    pub material: Option<std::sync::Arc<str>>,
    pub light: Option<LightLook>,
    pub camera: Option<CameraLook>,
    pub audio: Option<AudioLook>,
}

/// The shapes of a mesh (a smile, a blink) and how much of each there is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapesLook {
    /// Those the mesh has, with what they are unless something else is set.
    pub known: std::sync::Arc<[(String, f32)]>,
    pub set: BTreeMap<String, f32>,
}

impl ShapesLook {
    pub fn get(&self, name: &str) -> Option<f32> {
        let known = self.known.iter().find(|(own, _)| own == name)?.1;
        Some(self.set.get(name).copied().unwrap_or(known))
    }

    /// Why there is no shape of a name.
    pub fn missing(&self, name: &str) -> String {
        if self.known.is_empty() {
            return "the mesh of the object has no shapes".into();
        }
        let known: Vec<&str> = self.known.iter().map(|(own, _)| own.as_str()).collect();
        let more = if known.len() > 20 { ", …" } else { "" };
        let known = known[..known.len().min(20)].join(", ");
        format!("the mesh has no shape {name}; it has {known}{more}")
    }

    /// False: the mesh has no such shape.
    pub fn put(&mut self, name: &str, weight: f32) -> bool {
        let known = self.known.iter().any(|(own, _)| own == name);
        if known {
            self.set.insert(name.to_owned(), weight);
        }
        known
    }
}

/// A Light's settings scripts change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightLook {
    pub on: bool,
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub spot_angle: f32,
}

/// A Camera's settings scripts change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraLook {
    pub fov: f32,
    /// Of what is drawn over the world; none: the same.
    pub front_fov: Option<f32>,
    /// None: the sky.
    pub background: Option<[f32; 3]>,
    /// Metres between which it sees things.
    pub near: f32,
    pub far: f32,
    /// Everything in its size, so many metres up from the middle; None: by
    /// the field of view.
    pub orthographic: Option<f32>,
}

impl Default for CameraLook {
    fn default() -> Self {
        Self {
            fov: 50.0,
            front_fov: None,
            background: None,
            near: 0.1,
            far: 2000.0,
            orthographic: None,
        }
    }
}

#[cfg(feature = "render")]
impl CameraLook {
    /// What of it a camera of the renderer has.
    pub fn give(&self, camera: &mut axiom_render::scene3d::Camera3d) {
        camera.fov_degrees = self.fov;
        (camera.near, camera.far) = (self.near, self.far);
        camera.orthographic = self.orthographic;
    }
}

/// An Audio Source's settings scripts change.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioLook {
    pub volume: f32,
    pub pitch: f32,
    /// The clip a script gave the object instead of its own.
    pub clip: Option<std::sync::Arc<str>>,
    /// The group whose volume it has as well.
    pub group: std::sync::Arc<str>,
}

/// The mouse cursor a script asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub visible: bool,
    /// Kept in the window: scripts read `ctx.mouse_dx` / `mouse_dy`.
    pub locked: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            visible: true,
            locked: false,
        }
    }
}

/// A line drawn over the Scene and Game views for debugging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugLine {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub color: [f32; 3],
    /// Game time it goes at.
    pub until: f64,
}

/// Most debug lines at once.
pub const MAX_DEBUG_LINES: usize = 4096;

/// The mouse and keyboard as scripts read them (`ctx.mouse`, `ctx.key`),
/// gathered between two ticks.
#[derive(Default)]
pub(crate) struct Devices {
    pub pointer: PointerInput,
    pub motion: [f32; 2],
    pub scroll: f32,
    pub pressed: [bool; 3],
    pub released: [bool; 3],
    pub keys: BTreeSet<String>,
    pub keys_down: BTreeSet<String>,
    /// Letters typed since the last tick, as the keyboard layout gives
    /// them.
    pub typed: String,
    /// A script asked for Escape: it does not close the game.
    pub escape_used: bool,
    pub keys_up: BTreeSet<String>,
    /// The same since the last frame, for scripts that run in each.
    pub frame: Edges,
}

/// What happened, not what is.
#[derive(Default)]
pub(crate) struct Edges {
    motion: [f32; 2],
    scroll: f32,
    pressed: [bool; 3],
    released: [bool; 3],
    keys_down: BTreeSet<String>,
    keys_up: BTreeSet<String>,
    typed: String,
}

impl Devices {
    /// Scripts read what happened since the last frame, or again since the
    /// last tick.
    pub fn swap_frame(&mut self) {
        let frame = &mut self.frame;
        std::mem::swap(&mut self.motion, &mut frame.motion);
        std::mem::swap(&mut self.scroll, &mut frame.scroll);
        std::mem::swap(&mut self.pressed, &mut frame.pressed);
        std::mem::swap(&mut self.released, &mut frame.released);
        std::mem::swap(&mut self.keys_down, &mut frame.keys_down);
        std::mem::swap(&mut self.keys_up, &mut frame.keys_up);
        std::mem::swap(&mut self.typed, &mut frame.typed);
    }

    pub fn set_pointer(&mut self, pointer: PointerInput) {
        let finite = pointer
            .position
            .iter()
            .chain(&pointer.motion)
            .all(|v| v.is_finite())
            && pointer.scroll.is_finite();
        if !finite {
            return;
        }
        for button in 0..3 {
            let was = self.pointer.buttons[button];
            let down = pointer.buttons[button];
            let pressed = pointer.pressed[button] || (down && !was);
            let released = pointer.released[button] || (!down && was);
            self.pressed[button] |= pressed;
            self.released[button] |= released;
            self.frame.pressed[button] |= pressed;
            self.frame.released[button] |= released;
        }
        let moved = if pointer.motion != [0.0; 2] {
            pointer.motion
        } else if self.pointer.inside && pointer.inside {
            [
                pointer.position[0] - self.pointer.position[0],
                pointer.position[1] - self.pointer.position[1],
            ]
        } else {
            [0.0; 2]
        };
        for (at, moved) in moved.into_iter().enumerate() {
            self.motion[at] += moved;
            self.frame.motion[at] += moved;
        }
        self.scroll += pointer.scroll;
        self.frame.scroll += pointer.scroll;
        self.pointer = pointer;
    }

    pub fn set_key(&mut self, name: &str, down: bool) {
        if name.is_empty() || name.len() > 32 {
            return;
        }
        let name = &key_name(name);
        if down {
            if self.keys.len() < 128 && self.keys.insert(name.to_owned()) {
                self.keys_down.insert(name.to_owned());
                self.frame.keys_down.insert(name.to_owned());
            }
        } else if self.keys.remove(name) {
            self.keys_up.insert(name.to_owned());
            self.frame.keys_up.insert(name.to_owned());
        }
    }

    pub fn type_text(&mut self, text: &str) {
        for letter in text.chars().filter(|letter| !letter.is_control()) {
            if self.typed.len() < 1024 {
                self.typed.push(letter);
                self.frame.typed.push(letter);
            }
        }
    }

    /// Release everything (the window lost the focus).
    pub fn clear_keys(&mut self) {
        self.frame.keys_up.extend(self.keys.iter().cloned());
        self.keys_up.append(&mut self.keys);
    }

    /// Presses, releases and movement were seen by a tick.
    pub fn consume(&mut self) {
        self.motion = [0.0; 2];
        self.scroll = 0.0;
        self.pressed = [false; 3];
        self.released = [false; 3];
        self.keys_down.clear();
        self.keys_up.clear();
        self.typed.clear();
    }
}

/// A key by the name of the input settings (`W`, `1`, `Space`, `Up`,
/// `Shift`), whatever a host or script calls it (`w`, `KeyW`, `ArrowUp`,
/// `ShiftLeft`).
pub(crate) fn key_name(name: &str) -> String {
    let sign = match name {
        "Backquote" | "Backtick" => "`",
        "Minus" => "-",
        "Equal" | "Equals" => "=",
        "BracketLeft" | "OpenBracket" => "[",
        "BracketRight" | "CloseBracket" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        _ => name,
    };
    let short = ["Key", "Digit", "Num", "Arrow"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .filter(|rest| rest.len() == 1 || name.starts_with("Arrow"))
        .unwrap_or(sign);
    match short {
        "ShiftLeft" => "Shift".into(),
        "ShiftRight" => "RightShift".into(),
        "ControlLeft" | "Control" => "Ctrl".into(),
        "ControlRight" => "RightCtrl".into(),
        "AltLeft" => "Alt".into(),
        "AltRight" => "RightAlt".into(),
        "Esc" => "Escape".into(),
        "Return" => "Enter".into(),
        _ if short.len() == 1 => short.to_ascii_uppercase(),
        _ => short.into(),
    }
}

/// Whether a set of keys has one, or its twin: "Shift" is either of them.
pub(crate) fn has_key(keys: &BTreeSet<String>, name: &str) -> bool {
    let twin = match name {
        "Shift" => "RightShift",
        "Ctrl" => "RightCtrl",
        "Alt" => "RightAlt",
        "Enter" => "NumpadEnter",
        _ => return keys.contains(name),
    };
    keys.contains(name) || keys.contains(twin)
}

/// Materials scripts asked for ahead of time.
#[derive(Default)]
pub(crate) struct Prepared {
    pub wanted: std::collections::BTreeSet<String>,
    /// Told by a host that draws.
    pub ready: Option<std::collections::BTreeSet<String>>,
}

#[derive(Default)]
pub(crate) struct Stage {
    pub materials: Prepared,
    pub smooth: crate::smooth::Smooth,
    pub stock: crate::stock::Stock,
    /// How far the world was moved since the last physics step, and in all.
    pub shifted: Vec3,
    pub shifted_total: Vec3,
    pub world: World,
    pub objects: Tracked<Object>,
    /// Object indices by node and by entity.
    pub index: axiom_runtime::IdMap<usize>,
    pub by_entity: axiom_runtime::IdMap<usize>,
    pub entities: BTreeMap<u32, u32>,
    /// The world's state at the start.
    pub checkpoint: u32,
    pub animation: Option<RuntimePose>,
    pub animators: animators::SceneAnimators,
    /// Animated local matrix of each object (index-aligned with objects).
    pub animated: Tracked<Option<Mat4>>,
    /// Local matrices set by physics (wheel suspension, steering, spin).
    pub posed: Tracked<Option<Mat4>>,
    /// Input devices, Player Inputs and the Player Input Manager.
    pub players: players::PlayerRuntime,
    /// Canvases and layout components, and their layout for the screen.
    pub ui: Option<crate::ui_state::Tracked>,
    pub ui_state: crate::ui_state::UiState,
    pub ui_layout: ui::UiLayout,
    /// Values and states of UI controls (Toggle, Slider, Input Field…).
    pub widgets: ui_widgets::WidgetRuntime,
    /// The game view's size in pixels (from the host's pointer).
    pub screen: [f32; 2],
    /// NavMesh Agents, Obstacles and Off Mesh Links over the baked floors.
    pub navigation: Option<navigation::NavRuntime>,
    /// The version of the matrices [`Stage::carry_static_children`] saw.
    pub carried_at: Option<u64>,
    /// World matrices while nothing moves (see [`Stage::hold`]).
    pub(crate) held: Option<OnceLock<Matrices>>,
    /// The matrices before those.
    pub(crate) kept: std::sync::Mutex<crate::places::Kept>,
    /// Constraints applied to world matrices.
    pub constraints: Option<constraints::ConstraintComponents>,
    /// Joints, controllers, wheels, forces and cloth.
    pub physics: Option<physics_runtime::PhysicsRuntime>,
    /// Static bodies placed by the runtime (character capsules).
    pub self_driven: BTreeSet<u32>,
    /// Video Players, Playable Directors and UI Documents.
    pub media: Option<media::MediaRuntime>,
    pub pools: Vec<Spawner>,
    /// Times each object entered the game (hosts restart its sounds,
    /// particles and trails when it changes).
    pub incarnations: Vec<u32>,
    /// How often the objects of prefabs were used, by node: what is new in
    /// an id is not what an old one meant (see [`Stage::id_of`]).
    pub uses: axiom_runtime::IdMap<u32>,
    pub looks: BTreeMap<u32, Look>,
    pub authored_looks: BTreeMap<u32, Look>,
    /// What clips change of objects now, with what it was before.
    pub driven: BTreeMap<(u32, ClipValue), [f32; 4]>,
    /// Objects clips move that are of no Animator's own: their parent then,
    /// and the place, turn and size they had in it.
    pub carried: BTreeMap<u32, (Option<usize>, [Vec4; 3])>,
    /// Another number whenever an object has another parent or name.
    pub family: u64,
    /// The numbers of the family and the stock Animators last looked at.
    pub family_seen: Option<(u64, u64)>,
    /// Objects clips change and that are not there: by the Animator, their
    /// paths.
    pub lost_values: BTreeSet<(u32, String)>,
    /// Objects clips switched on or off; their scripts are told of it.
    pub switches: Vec<(u32, bool)>,
    /// What the Text Meshes say, and said at the start.
    pub texts: BTreeMap<u32, String>,
    pub authored_texts: BTreeMap<u32, String>,
    pub devices: Devices,
    /// Seconds of game time, and of this tick.
    pub time: f64,
    pub dt: f32,
    pub time_scale: f32,
    /// Numbers for all shaders of the project.
    pub game_values: [f32; 16],
    /// The fog now, and as the scene has it.
    pub fog: axiom_core::fog::Fog,
    pub authored_fog: axiom_core::fog::Fog,
    pub app: crate::app::App,
    /// The keys of the actions, in a game with input settings.
    pub bindings: Option<Box<crate::bindings::Bindings>>,
    /// Ticks since the start, paused ones too.
    pub frame: u64,
    pub cursor: Cursor,
    pub lines: Vec<DebugLine>,
    /// Floors that no collider makes, by object: meshes and terrains.
    pub nav_sources: BTreeMap<u32, crate::navigation::NavSolid>,
    pub nav_build: crate::nav_build::NavBuilds,
    /// Speeds of the moving bodies before the last physics step.
    pub approach: axiom_runtime::IdMap<Vec3>,
    /// Meshes scripts gave to objects, and those they collide with.
    /// What objects had of a kind before scripts changed it.
    pub changed: BTreeMap<(u32, crate::growth::Kind), crate::growth::Pieces>,
    /// Components the game has a limited number of, and what objects had of
    /// them before scripts changed it.
    pub census: crate::limits::Census,
    pub first_census: BTreeMap<u32, Vec<crate::limits::Limited>>,
    /// Objects that got their first components back in a pool.
    pub reverted: Vec<u32>,
    pub runtime_meshes: BTreeMap<u32, crate::dynamic_mesh::MeshRef>,
    pub mesh_colliders: BTreeMap<u32, crate::mesh_collider::Feed>,
}

/// World matrices of all objects, by index.
pub(crate) type Matrices = Arc<Vec<Mat4>>;

/// The body of a collider that needs no triangles, for an object at `matrix`;
/// where the object is seen from it, and whether it never turns.
pub(crate) fn body_of(
    spec: &crate::BodySpec,
    matrix: &Mat4,
) -> Result<(Body3d, (Vec3, Quat), bool)> {
    let (_, rotation, _) = matrix.to_scale_rotation_translation();
    // The centre is in the object's axes, like its picture.
    let center = rotation * Vec3::from_array(spec.collider.center);
    let position = (matrix.w_axis.truncate() + center).to_array();
    let mut body = if spec.dynamic && !spec.physics.kinematic {
        Body3d::dynamic(position, spec.half_extents)
    } else {
        Body3d::fixed(position, spec.half_extents)
    };
    body.kinematic = spec.dynamic && spec.physics.kinematic;
    body.shape = spec.shape;
    body.collision = spec.collision;
    spec.physics.validate()?;
    let turn = match spec.shape {
        ColliderShape::Capsule => {
            rotation * axiom_physics::shapes::axis_rotation(spec.collider.direction.index())
        }
        ColliderShape::Box => rotation,
        _ => Quat::IDENTITY,
    };
    orient(&mut body, turn);
    spec.physics.apply(&mut body);
    let frozen = freeze(&mut body, spec.physics.rotate);
    let q0 = body.orientation();
    let frame = (q0.conjugate() * center, q0.conjugate() * rotation);
    Ok((body, frame, frozen))
}

impl constraints::Placement for Stage {
    fn count(&self) -> usize {
        self.objects.len()
    }

    fn id(&self, at: usize) -> u32 {
        self.objects[at].node
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.index.get(&id).copied()
    }

    fn parent(&self, at: usize) -> Option<usize> {
        self.objects[at].parent
    }

    fn follows(&self, at: usize) -> bool {
        self.driven_matrix(at, self.body(at)).is_none()
    }

    fn local(&self, at: usize) -> Mat4 {
        self.constrained_local(at)
    }

    fn unconstrained(&self, at: usize) -> Mat4 {
        Stage::unconstrained(self, at)
    }
}

/// What the engine itself calls an object, whichever use of it: scripts
/// never see it.
pub(crate) fn own_id(node: u32) -> i64 {
    i64::from(node) | 1 << 62
}

/// A height and centre with another height, the lower end where it was.
pub(crate) fn on_its_feet((was, center): (f32, Vec3), height: f32) -> (f32, Vec3) {
    (height, center + Vec3::Y * ((height - was) * 0.5))
}

impl Stage {
    /// Whether an object or one above it is drawn over the world.
    pub fn in_front(&self, index: usize) -> bool {
        std::iter::successors(Some(index), |at| self.objects[*at].parent).any(|at| {
            self.looks
                .get(&self.objects[at].node)
                .is_some_and(|look| look.front)
        })
    }

    pub fn alive(&self, index: usize) -> bool {
        self.world.contains(self.objects[index].entity)
    }

    /// The index of a live object.
    pub fn live(&self, node: u32) -> Option<usize> {
        let index = *self.index.get(&node)?;
        self.alive(index).then_some(index)
    }

    pub fn body(&self, index: usize) -> Option<&Body3d> {
        self.world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .ok()?
            .get(self.objects[index].entity)
    }

    /// Change a body; the change is refused when it makes the body invalid.
    pub fn edit_body(&mut self, index: usize, edit: impl FnOnce(&mut Body3d)) -> Result<()> {
        let entity = self.objects[index].entity;
        let column = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?;
        let body = column
            .get_mut(entity)
            .ok_or_else(|| Error("the object has no Rigidbody or collider".into()))?;
        let mut next = *body;
        edit(&mut next);
        next.validate()?;
        *body = next;
        Ok(())
    }

    /// Fill the lookups after the objects were created.
    pub fn index_objects(&mut self) {
        self.index = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.node, index))
            .collect();
        self.by_entity = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.entity, index))
            .collect();
        self.link_children();
        self.incarnations = vec![0; self.objects.len()];
        for object in &mut self.objects {
            object.authored = Authored {
                parent: object.parent,
                local: object.local,
                matrix: object.matrix,
                name: object.name.clone(),
                tag: object.tag.clone(),
                active: object.active,
                frozen: object.frozen,
                rotates: object.rotates,
            };
        }
    }

    fn link_children(&mut self) {
        for object in &mut self.objects {
            object.children.clear();
        }
        for index in 0..self.objects.len() {
            if let Some(parent) = self.objects[index].parent {
                self.objects[parent].children.push(index);
            }
        }
    }

    /// Keep the speeds bodies have before the physics of a tick: after it
    /// a hit has stopped them already.
    pub fn note_approach(&mut self) {
        self.approach.clear();
        let bodies = self.world.components().column::<Body3d>(BODY_COMPONENT);
        self.approach.extend(
            bodies
                .iter()
                .flat_map(|bodies| bodies.iter())
                .filter(|(_, body)| body.velocity != [0.0; 3])
                .map(|(entity, body)| (entity, Vec3::from_array(body.velocity))),
        );
    }

    /// The height and centre of an object's Character Controller.
    pub fn controller_shape(&self, index: usize) -> Option<(f32, Vec3)> {
        let node = self.objects[index].node;
        self.physics.as_ref()?.controller_shape(node)
    }

    /// Give a Character Controller another height and centre. The object
    /// stays where it is.
    pub fn reshape_controller(&mut self, index: usize, shape: (f32, Vec3)) -> Result<()> {
        let node = self.objects[index].node;
        let Some(physics) = &mut self.physics else {
            return Ok(());
        };
        let Some((entity, capsule)) = physics.reshaped(&self.world, node, shape)? else {
            return Ok(());
        };
        let was = physics.controller_shape(node).map_or(shape.1, |was| was.1);
        capsule.validate()?;
        physics.set_controller_shape(node, shape);
        self.objects[index].body_offset += shape.1 - was;
        let column = self.world.components_mut();
        if let Some(body) = column.column_mut::<Body3d>(BODY_COMPONENT)?.get_mut(entity) {
            *body = capsule;
        }
        Ok(())
    }

    /// Whether a Character Controller of another height has room where it
    /// stands, its feet where they are.
    pub fn controller_fits(&self, index: usize, height: f32) -> Result<bool> {
        let (Some(physics), Some(shape)) = (&self.physics, self.controller_shape(index)) else {
            return Ok(true);
        };
        let node = self.objects[index].node;
        let shape = on_its_feet(shape, height);
        let Some((entity, capsule)) = physics.reshaped(&self.world, node, shape)? else {
            return Ok(true);
        };
        let own = |other: u32| {
            let mut current = self.by_entity.get(&other).copied();
            for _ in 0..MAX_DEPTH {
                match current {
                    Some(at) if at == index => return true,
                    Some(at) => current = self.objects[at].parent,
                    None => break,
                }
            }
            false
        };
        axiom_physics::character::capsule_fits(&self.world, entity, &capsule, &own)
    }

    /// Objects under `root` (itself first).
    pub fn subtree(&self, root: usize) -> Vec<usize> {
        let mut out = vec![root];
        let mut at = 0;
        while at < out.len() && out.len() <= self.objects.len() {
            out.extend(&self.objects[out[at]].children);
            at += 1;
        }
        out
    }

    /// Install the authored looks (lights, cameras, sounds).
    pub fn set_looks(&mut self, looks: BTreeMap<u32, Look>) {
        self.authored_looks = looks.clone();
        self.looks = looks;
    }

    pub fn set_texts(&mut self, texts: BTreeMap<u32, String>) {
        self.authored_texts = texts.clone();
        self.texts = texts;
    }

    /// Install prefab pools, their instances out of the game, and park the
    /// objects that start inactive. Call before the checkpoint.
    pub fn set_pools(&mut self, pools: &[Pool]) -> Result<()> {
        for pool in pools {
            let mut instances = Vec::with_capacity(pool.roots.len());
            for root in &pool.roots {
                let root = *self
                    .index
                    .get(root)
                    .ok_or_else(|| Error("unknown pooled object".into()))?;
                self.objects[root].active = false;
                self.objects[root].authored.active = false;
                instances.push(self.subtree(root));
            }
            self.pools.push(Spawner {
                path: pool.path.clone(),
                free: (0..instances.len()).rev().collect(),
                instances,
                warned: false,
            });
        }
        for index in 0..self.objects.len() {
            if !self.in_hierarchy(index) {
                self.world.park(self.objects[index].entity)?;
            }
        }
        self.take_stock();
        Ok(())
    }

    /// Whether the object and every parent are switched on.
    fn in_hierarchy(&self, index: usize) -> bool {
        let mut current = Some(index);
        for _ in 0..MAX_DEPTH {
            let Some(at) = current else {
                return true;
            };
            if !self.objects[at].active {
                return false;
            }
            current = self.objects[at].parent;
        }
        false
    }

    /// Switch an object on or off (`SetActive`). Returns the objects that
    /// entered and left the game.
    pub fn set_active(&mut self, index: usize, active: bool) -> Result<(Vec<usize>, Vec<usize>)> {
        self.objects[index].active = active;
        self.refresh_activity(index)
    }

    fn refresh_activity(&mut self, root: usize) -> Result<(Vec<usize>, Vec<usize>)> {
        let (mut entered, mut left) = (Vec::new(), Vec::new());
        // Agents that leave stay where they walked to, under their parent.
        for index in self.subtree(root) {
            let node = self.objects[index].node;
            if self.walks(node) && self.alive(index) && !self.in_hierarchy(index) {
                self.settle(index);
                if let Some(navigation) = &mut self.navigation {
                    navigation.restart_agent(node);
                }
            }
        }
        for index in self.subtree(root) {
            let entity = self.objects[index].entity;
            let wanted = self.in_hierarchy(index);
            if wanted && self.world.is_parked(entity) {
                self.world.unpark(entity)?;
                self.incarnations[index] = self.incarnations[index].wrapping_add(1);
                entered.push(index);
            } else if !wanted && self.alive(index) {
                self.world.park(entity)?;
                left.push(index);
            }
        }
        self.restart(&entered, false);
        Ok((entered, left))
    }

    /// The components of objects that entered the game start again.
    fn restart(&mut self, objects: &[usize], fresh: bool) {
        if objects.is_empty() {
            return;
        }
        let nodes: BTreeSet<u32> = objects.iter().map(|&at| self.objects[at].node).collect();
        let among = |node: u32| nodes.contains(&node);
        if !self.animators.is_empty() {
            if fresh {
                self.animators.restart_where(among);
            } else {
                self.animators.resume_where(among);
            }
            self.refresh_animated();
        }
        if let Some(navigation) = &mut self.navigation {
            for &node in &nodes {
                navigation.restart_agent(node);
            }
        }
        if let Some(physics) = &mut self.physics {
            physics.restart_where(among);
        }
        if let Some(media) = &mut self.media {
            media.restart_where(among);
        }
        if fresh {
            if let Some(components) = &self.ui {
                self.widgets.restart_where(components, among);
            }
        }
    }

    /// The first time a pool runs out (one warning per pool).
    pub fn warn_exhausted(&mut self, path: &str) -> bool {
        self.pools
            .iter_mut()
            .find(|pool| pool.path == path)
            .is_some_and(|pool| !std::mem::replace(&mut pool.warned, true))
    }

    /// Bring an instance of a prefab into the game: at its own place, or
    /// where `place` puts its root. Returns every object of the instance
    /// that is in the game, the root first; None when none is left.
    pub fn spawn(
        &mut self,
        path: &str,
        place: impl FnOnce(Mat4) -> Mat4,
        parent: Option<usize>,
    ) -> Result<Option<Vec<usize>>> {
        let Some(pool) = self.pools.iter_mut().find(|pool| pool.path == path) else {
            return Err(Error(format!("no prefab {path} was prepared")));
        };
        let Some(instance) = pool.free.pop() else {
            return Ok(None);
        };
        let nodes = pool.instances[instance].clone();
        self.stock(&nodes, false);
        let root = nodes[0];
        for &index in &nodes {
            self.restore(index);
            // Ids of the instance before are not those of this one.
            let uses = self.uses.entry(self.objects[index].node);
            uses.and_modify(|uses| *uses += 1).or_insert(0);
        }
        let world = place(self.objects[root].matrix);
        check_matrix(world)?;
        self.objects[root].active = true;
        let from = self.objects[root].matrix;
        self.attach(root, parent);
        self.objects[root].matrix = world;
        self.objects[root].local = match parent {
            Some(parent) => self.world_of(parent).inverse() * world,
            None => world,
        };
        let (entered, _) = self.refresh_activity(root)?;
        self.restart(&entered, true);
        // Bodies stand where their objects are now.
        let mut worlds: HashMap<usize, Mat4> = HashMap::from([(root, world)]);
        for &index in &nodes {
            let matrix = match (worlds.get(&index), self.objects[index].parent) {
                (Some(matrix), _) => *matrix,
                (None, Some(parent)) => {
                    let parent = worlds.get(&parent).copied().unwrap_or(world);
                    parent * self.objects[index].local
                }
                (None, None) => self.objects[index].local,
            };
            worlds.insert(index, matrix);
            self.objects[index].matrix = matrix;
            self.sync_body(index, matrix);
        }
        self.shift_anchors(&nodes, world * from.inverse())?;
        let mut objects = entered;
        objects.sort_by_key(|&index| index != root);
        Ok(Some(objects))
    }

    /// Joints fixed to a point of the world move with a spawned object.
    fn shift_anchors(&mut self, objects: &[usize], shift: Mat4) -> Result<()> {
        use axiom_physics::joint3d::{Joint3d, JOINT_COMPONENT};
        let entities: BTreeSet<u32> = objects.iter().map(|&at| self.objects[at].entity).collect();
        let Ok(joints) = self
            .world
            .components_mut()
            .column_mut::<Joint3d>(JOINT_COMPONENT)
        else {
            return Ok(());
        };
        let (_, turn, _) = shift.to_scale_rotation_translation();
        for (_, joint) in joints.iter_mut() {
            if joint.b == 0 && entities.contains(&joint.a) {
                joint.anchor_b = shift
                    .transform_point3(Vec3::from_array(joint.anchor_b))
                    .to_array();
                joint.frame_b = (turn * Quat::from_array(joint.frame_b))
                    .normalize()
                    .to_array();
            }
        }
        Ok(())
    }

    /// An object back as the scene has it (its entity is not touched).
    fn restore(&mut self, index: usize) {
        let authored = self.objects[index].authored.clone();
        self.attach(index, authored.parent);
        let object = &mut self.objects[index];
        object.local = authored.local;
        object.matrix = authored.matrix;
        object.name = authored.name;
        object.tag = authored.tag;
        object.active = authored.active;
        object.moved = false;
        (object.frozen, object.rotates) = (authored.frozen, authored.rotates);
        object.yaw = None;
        let node = object.node;
        if let Some(by) = self
            .physics
            .as_mut()
            .and_then(|physics| physics.restore_controller(node))
        {
            self.objects[index].body_offset += by;
        }
        self.runtime_meshes.remove(&node);
        self.mesh_colliders.remove(&node);
        self.driven.retain(|(of, _), _| *of != node);
        match self.authored_looks.get(&node) {
            Some(look) => self.looks.insert(node, look.clone()),
            None => self.looks.remove(&node),
        };
        if let Some(text) = self.authored_texts.get(&node) {
            self.texts.insert(node, text.clone());
        }
    }

    /// Change only the hierarchy link.
    fn attach(&mut self, index: usize, parent: Option<usize>) {
        let old = self.objects[index].parent;
        if old == parent {
            return;
        }
        if let Some(old) = old {
            self.objects[old].children.retain(|&child| child != index);
        }
        if let Some(parent) = parent {
            self.objects[parent].children.push(index);
        }
        self.objects[index].parent = parent;
        self.family += 1;
    }

    /// Give an object another parent, keeping its place in the world
    /// (`transform.parent = …`). Returns the objects that entered and left
    /// the game.
    pub fn set_parent(
        &mut self,
        index: usize,
        parent: Option<usize>,
    ) -> Result<(Vec<usize>, Vec<usize>)> {
        if parent.is_some_and(|parent| self.subtree(index).contains(&parent)) {
            return Err(Error("an object cannot be its own parent".into()));
        }
        let (world, parent_world) = self.in_tick(|stage| {
            let above = parent.map(|parent| stage.world_of(parent));
            (stage.world_of(index), above)
        });
        self.attach(index, parent);
        let object = &mut self.objects[index];
        object.matrix = world;
        object.local = parent_world.map_or(world, |parent| parent.inverse() * world);
        object.moved = true;
        self.refresh_activity(index)
    }

    /// Take an object and everything under it out of the game for good
    /// (pooled objects go back to their pools).
    pub fn destroy(&mut self, root: usize) -> Result<()> {
        for index in self.subtree(root).into_iter().rev() {
            let object = &self.objects[index];
            let (node, entity) = (object.node, object.entity);
            if self.alive(index) {
                self.world.despawn(entity)?;
            } else {
                self.world.discard_parked(entity);
            }
            self.looks.remove(&node);
            self.runtime_meshes.remove(&node);
            self.mesh_colliders.remove(&node);
            let returned = self.pools.iter().enumerate().find_map(|(pool, spawner)| {
                let instance = spawner
                    .instances
                    .iter()
                    .position(|objects| objects[0] == index)?;
                (!spawner.free.contains(&instance)).then_some((pool, instance))
            });
            if let Some((pool, instance)) = returned {
                let nodes = self.pools[pool].instances[instance].clone();
                for &at in &nodes {
                    let node = self.objects[at].node;
                    if self.changes(node) {
                        self.ungraft(node)?;
                        self.reverted.push(node);
                    }
                    self.restore(at);
                    let entity = self.objects[at].entity;
                    self.world.repark(self.checkpoint, entity)?;
                }
                self.pools[pool].free.push(instance);
                self.stock(&nodes, true);
            }
        }
        Ok(())
    }

    /// Whether the object was destroyed (or waits in a pool).
    pub fn destroyed(&self, index: usize) -> bool {
        !self.alive(index)
            && (!self.world.is_parked(self.objects[index].entity) || self.in_stock(index))
    }

    /// Whether the object waits in a pool.
    pub(crate) fn in_stock(&self, index: usize) -> bool {
        self.stock.waits(index)
    }

    /// The id scripts know an object by: its node, and above that which use
    /// of a prepared instance it is.
    pub fn id_of(&self, node: u32) -> i64 {
        let uses = self.uses.get(&node).copied().unwrap_or(0);
        i64::from(node) | i64::from(uses & 0x3fff_ffff) << 32
    }

    /// The node an id means; None when it is of an earlier use.
    pub fn node_of(&self, id: i64) -> Option<u32> {
        let node = (id >= 0).then_some(id as u32)?;
        (id == own_id(node) || id == self.id_of(node)).then_some(node)
    }

    /// Everything as at the start (the world was rolled back).
    pub fn reset(&mut self) {
        (self.shifted, self.shifted_total) = (Vec3::ZERO, Vec3::ZERO);
        self.nav_build = Default::default();
        self.uses.clear();
        for index in 0..self.objects.len() {
            self.restore(index);
            self.incarnations[index] = self.incarnations[index].wrapping_add(1);
        }
        // Restoring one by one keeps the lists right but not their order.
        self.link_children();
        for pool in &mut self.pools {
            pool.free = (0..pool.instances.len()).rev().collect();
            pool.warned = false;
        }
        self.take_stock();
        self.looks = self.authored_looks.clone();
        self.driven.clear();
        self.switches.clear();
        self.lost_values.clear();
        self.carried.clear();
        self.lines.clear();
        self.cursor = Cursor::default();
        self.time = 0.0;
        self.time_scale = 1.0;
        self.game_values = [0.0; 16];
        self.fog = self.authored_fog;
        self.frame = 0;
        self.posed.fill(None);
    }

    /// Give objects the poses of their Animators, as far as those changed.
    pub fn refresh_animated(&mut self) {
        if !self.animators.is_changed() {
            return;
        }
        self.release();
        if self.animators.take_lost() {
            for (slot, object) in self.animated.iter_mut().zip(&self.objects) {
                *slot = self.animators.local(object.node);
            }
        }
        let (index, objects, animated) = (&self.index, &self.objects, &mut self.animated);
        let find = |node: u32, at: usize| match objects.get(at) {
            Some(object) if object.node == node => Some(at),
            _ => index.get(&node).copied(),
        };
        self.animators.take_changed(find, |at, local| {
            // Writing it is noted.
            if animated.get(at).is_some_and(|old| *old != local) {
                animated[at] = local;
            }
        });
    }

    /// Something of an object a clip may change; None: it has no such thing.
    fn clip_value(&self, index: usize, value: &ClipValue) -> Option<[f32; 4]> {
        let node = self.objects[index].node;
        let look = self.looks.get(&node);
        let one = |value: f32| Some([value, 0.0, 0.0, 0.0]);
        match value {
            ClipValue::Active => one(f32::from(u8::from(self.objects[index].active))),
            ClipValue::Color if crate::script_ui::draws(self.ui.as_deref(), node) => {
                crate::script_ui::graphic(self.ui.as_deref()?, node)
            }
            ClipValue::Color => {
                let [r, g, b] = look.and_then(|look| look.color).unwrap_or([1.0; 3]);
                Some([r, g, b, look.and_then(|look| look.opacity).unwrap_or(1.0)])
            }
            ClipValue::Emission => {
                // None of its own is told by the last number.
                let glow = look.and_then(|look| look.glow);
                Some(glow.map_or([0.0; 4], |[r, g, b]| [r, g, b, 1.0]))
            }
            ClipValue::Light => one(look?.light?.intensity),
            ClipValue::Alpha => {
                let ui = self.ui.as_deref()?;
                let group = ui.canvas_groups.get(&node).map(|group| group.alpha);
                let own = || crate::script_ui::graphic(ui, node).map(|color| color[3]);
                one(group.or_else(own)?)
            }
            ClipValue::Shape(name) => one(look?.shapes.as_ref()?.get(name)?),
        }
    }

    fn set_clip_value(&mut self, index: usize, value: &ClipValue, to: [f32; 4]) {
        let node = self.objects[index].node;
        match value {
            ClipValue::Active => self.switches.push((node, to[0] >= 0.5)),
            ClipValue::Color if crate::script_ui::draws(self.ui.as_deref(), node) => {
                self.paint_ui(node, to.map(|part| part.clamp(0.0, 1.0)));
            }
            ClipValue::Color => {
                let look = self.looks.entry(node).or_default();
                look.color = Some([to[0], to[1], to[2]].map(|part| part.max(0.0)));
                look.opacity = Some(to[3].clamp(0.0, 1.0));
            }
            ClipValue::Emission => {
                let glow = [to[0], to[1], to[2]].map(|part| part.max(0.0));
                self.looks.entry(node).or_default().glow = (to[3] > 0.0).then_some(glow);
            }
            ClipValue::Light => {
                let look = self.looks.get_mut(&node);
                if let Some(light) = look.and_then(|look| look.light.as_mut()) {
                    light.intensity = to[0].clamp(0.0, 128.0);
                }
            }
            ClipValue::Alpha => {
                self.fade_ui(node, to[0].clamp(0.0, 1.0));
            }
            ClipValue::Shape(name) => {
                let look = self.looks.get_mut(&node);
                if let Some(shapes) = look.and_then(|look| look.shapes.as_mut()) {
                    shapes.put(name, to[0]);
                }
            }
        }
    }

    /// The object at a path of names under another one.
    fn below(&self, node: u32, path: &str) -> Option<usize> {
        let start = self.index.get(&node).copied()?;
        path.split('/').try_fold(start, |at, name| {
            let mut children = self.objects[at].children.iter().copied();
            children.find(|child| self.objects[*child].name == name && !self.destroyed(*child))
        })
    }

    /// Put objects that came under an Animator later where the clips have
    /// them. What no clip has any more goes back, if it is still there.
    pub fn follow_clip_moves(&mut self) -> Result<()> {
        let family = (self.family, self.stock.version);
        let moved = self.family_seen.replace(family) != Some(family);
        let mut animators = std::mem::take(&mut self.animators);
        animators.seek_joined(moved, |root, path| {
            self.below(root, path).map(|at| self.objects[at].node)
        });
        let moves = animators.clip_moves();
        self.animators = animators;
        if moves.is_empty() && self.carried.is_empty() {
            return Ok(());
        }
        let mut gone = std::mem::take(&mut self.carried);
        for of_one in moves.chunk_by(|a, b| a.node == b.node) {
            let index = self.index.get(&of_one[0].node).copied();
            let Some(index) = index.filter(|&index| self.alive(index)) else {
                continue;
            };
            let (scale, turn, place) = self.local_of(index).to_scale_rotation_translation();
            let now = [place.extend(0.0), Vec4::from(turn), scale.extend(0.0)];
            let parent = self.objects[index].parent;
            let was = gone.remove(&of_one[0].node);
            let was = was.filter(|(then, _)| *then == parent);
            let was = was.map_or(now, |(_, was)| was);
            let mut next = now;
            for own in of_one {
                let at = own.property as usize;
                let mut from = was[at];
                let to = Vec4::from_array(own.to);
                if own.property == Property::Rotation && from.dot(to) < 0.0 {
                    from = -from;
                }
                next[at] = from.lerp(to, own.share);
            }
            self.carried.insert(of_one[0].node, (parent, was));
            self.put_local(index, next)?;
        }
        for (node, (parent, was)) in gone {
            let index = self.index.get(&node).copied();
            let index = index.filter(|&index| self.alive(index));
            // What a script took away stays where the script has it.
            if let Some(index) = index.filter(|&index| self.objects[index].parent == parent) {
                self.put_local(index, was)?;
            }
        }
        Ok(())
    }

    fn put_local(&mut self, index: usize, [place, turn, scale]: [Vec4; 3]) -> Result<()> {
        let turn = Quat::from_vec4(turn);
        let turn = if turn.length_squared() > 1e-6 {
            turn.normalize()
        } else {
            Quat::IDENTITY
        };
        let local = Mat4::from_scale_rotation_translation(scale.truncate(), turn, place.truncate());
        if self.local_of(index).abs_diff_eq(local, 1e-6) {
            return Ok(());
        }
        self.release();
        let parent = self.objects[index].parent;
        let world = parent.map_or(local, |parent| self.world_of(parent) * local);
        self.set_world(index, world)
    }

    /// Give objects the colours, lamps and shapes the clips have for them.
    /// What no clip has any more is as it was before.
    pub fn follow_clip_values(&mut self) {
        let wanted = self.animators.clip_values();
        if wanted.is_empty() && self.driven.is_empty() {
            return;
        }
        let mut gone = std::mem::take(&mut self.driven);
        for change in wanted {
            let ClipChange {
                value, to, share, ..
            } = change;
            let index = match &change.holder {
                Ok(node) => self.index.get(node).copied(),
                Err(path) => self.below(change.animator, path),
            };
            let now = index.and_then(|index| self.clip_value(index, &value));
            let (Some(index), Some(now)) = (index, now) else {
                if let Err(path) = change.holder {
                    self.lost_values.insert((change.animator, path));
                }
                continue;
            };
            let key = (self.objects[index].node, value);
            let was = gone.remove(&key).unwrap_or(now);
            let next = match &key.1 {
                ClipValue::Active if share < 0.5 => was,
                ClipValue::Active => to,
                // One that did not glow by itself begins from dark.
                ClipValue::Emission => {
                    let glow: [f32; 3] = std::array::from_fn(|i| was[i] + (to[i] - was[i]) * share);
                    [glow[0], glow[1], glow[2], 1.0]
                }
                _ => std::array::from_fn(|i| was[i] + (to[i] - was[i]) * share),
            };
            if next != now {
                self.set_clip_value(index, &key.1, next);
            }
            self.driven.insert(key, was);
        }
        for ((node, value), was) in gone {
            if let Some(&index) = self.index.get(&node) {
                self.set_clip_value(index, &value, was);
            }
        }
    }

    /// Bring hands, feet and heads that are held somewhere there, now that
    /// everything has moved.
    pub fn aim_animators(&mut self) {
        if !self.animators.holds() {
            return;
        }
        self.release();
        let mut animators = std::mem::take(&mut self.animators);
        animators.aim(&|node| {
            let index = self.index.get(&node).copied();
            let index = index.filter(|index| self.alive(*index))?;
            Some(self.world_of(index))
        });
        self.animators = animators;
        self.refresh_animated();
    }

    /// The transform of an undriven object relative to its parent.
    pub fn local_of(&self, index: usize) -> Mat4 {
        let object = &self.objects[index];
        let local = match self.animated[index] {
            Some(animated) if !object.moved => animated,
            _ if object.parent.is_some() => object.local,
            _ => object.matrix,
        };
        match self.posed[index] {
            Some(pose) => local * pose,
            None => local,
        }
    }

    /// The world matrix of an object driven this frame by an agent, an
    /// animation or a physics body; `None` when it only follows its parent.
    pub fn driven_matrix(&self, index: usize, body: Option<&Body3d>) -> Option<Mat4> {
        let object = &self.objects[index];
        // A NavMesh Agent places its object.
        if let Some(matrix) = self
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.agent_matrix(object.node))
        {
            return Some(matrix);
        }
        let base = self
            .animation
            .as_ref()
            .filter(|pose| !object.moved && pose.affects(object.node))
            .and_then(|pose| pose.matrix_at(index));
        // A static body under a parent is carried by it (see
        // carry_static_children), so it follows the parent's pose.
        let Some(body) = body.filter(|body| {
            !(body.inverse_mass == 0.0
                && object.parent.is_some()
                && !self.self_driven.contains(&object.entity))
        }) else {
            return base;
        };
        let mut matrix = base.unwrap_or(object.matrix);
        let q = self.body_turn(object, matrix.to_scale_rotation_translation().1, body);
        let position = Vec3::from_array(body.position) - q * object.body_offset;
        if body.angular.is_some() {
            let scale = Vec3::new(
                matrix.x_axis.truncate().length(),
                matrix.y_axis.truncate().length(),
                matrix.z_axis.truncate().length(),
            );
            matrix = Mat4::from_scale_rotation_translation(
                scale,
                (q * object.body_rotation).normalize(),
                position,
            );
        } else {
            matrix.w_axis = position.extend(1.0);
        }
        Some(matrix)
    }

    /// How far an object turned with `rotation` has turned its collider's
    /// place: with its body, or, when that keeps no orientation (a ball), as
    /// the object itself. Characters stand upright.
    fn body_turn(&self, object: &Object, rotation: Quat, body: &Body3d) -> Quat {
        if body.angular.is_some() || self.self_driven.contains(&object.entity) {
            body.orientation()
        } else {
            (rotation * object.body_rotation.inverse()).normalize()
        }
    }

    /// From here on nothing moves until [`Stage::release`]: the matrices are
    /// worked out once, when asked for (`known`: they are already). Hosts
    /// read them many times between two ticks. Everything that may move an
    /// object outside a tick holds again, which forgets the old ones.
    pub fn hold(&mut self, known: Option<Matrices>) {
        self.forget_shown();
        self.held = Some(known.map_or_else(OnceLock::new, OnceLock::from));
    }

    pub fn release(&mut self) {
        self.held = None;
    }

    /// Current world matrices of all objects.
    pub fn matrices(&self) -> Matrices {
        match &self.held {
            Some(held) => {
                let known = held.get_or_init(|| self.new_matrices());
                // Something moved an object without holding again.
                debug_assert_eq!(**known, self.world_matrices(), "stale world matrices");
                known.clone()
            }
            None => self.new_matrices(),
        }
    }

    /// A script wants this material before anything wears it. Whether it is
    /// there; always so in a game that is not drawn.
    pub fn prepare_material(&mut self, name: &str) -> Result<bool> {
        const MOST: usize = 256;
        if self.materials.wanted.len() >= MOST && !self.materials.wanted.contains(name) {
            return Err(Error(format!("at most {MOST} materials are prepared")));
        }
        if !self.materials.wanted.contains(name) {
            self.materials.wanted.insert(name.to_owned());
        }
        let ready = self.materials.ready.as_ref();
        Ok(ready.is_none_or(|ready| ready.contains(name)))
    }

    /// The current world matrix of one object.
    pub fn world_of(&self, index: usize) -> Mat4 {
        if let Some(seen) = self.seen_world(index) {
            return seen;
        }
        if let Some(known) = self.held.as_ref().and_then(OnceLock::get) {
            return known[index];
        }
        match &self.constraints {
            Some(components) => constraints::apply_to(components, self, index),
            None => self.unconstrained(index),
        }
    }

    /// The world matrix of an object before its and its parents' constraints.
    fn unconstrained(&self, index: usize) -> Mat4 {
        if let Some(driven) = self.driven_matrix(index, self.body(index)) {
            return driven;
        }
        // Most hang on nothing.
        let Some(parent) = self.objects[index].parent else {
            return self.local_of(index);
        };
        // Up to the first driven object, then back down.
        let mut chain = [0usize; MAX_DEPTH];
        let mut depth = 0;
        let mut current = Some(parent);
        let mut matrix = Mat4::IDENTITY;
        while let Some(at) = current.filter(|_| depth < MAX_DEPTH) {
            if let Some(driven) = self.driven_matrix(at, self.body(at)) {
                matrix = driven;
                break;
            }
            chain[depth] = at;
            depth += 1;
            current = self.objects[at].parent;
        }
        for &at in chain[..depth].iter().rev() {
            matrix *= self.local_of(at);
        }
        matrix * self.local_of(index)
    }

    /// The transform an object keeps under a parent moved by a constraint.
    fn constrained_local(&self, index: usize) -> Mat4 {
        match self.animated[index] {
            Some(animated) if !self.objects[index].moved => animated,
            _ => self.objects[index].local,
        }
    }

    /// Work out the world matrices of all objects. Driven objects use their
    /// simulated pose; the others keep their offset from the parent, so
    /// children move with a moving parent.
    pub fn world_matrices(&self) -> Vec<Mat4> {
        self.all_matrices(self.resting_places())
    }

    /// The same, written over matrices of another moment: where those that
    /// wait rest is right.
    pub fn all_matrices(&self, mut worlds: Vec<Mat4>) -> Vec<Mat4> {
        let bodies = self
            .world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .expect("initialized physics");
        // Nothing but bodies places most objects, if anything does.
        let others = self.navigation.is_some() || self.animation.is_some();
        let placed = |index: usize| {
            let body = bodies.get(self.objects[index].entity);
            let any = others || body.is_some();
            any.then(|| self.driven_matrix(index, body)).flatten()
        };
        let mut known = vec![false; self.objects.len()];
        let mut chain = Vec::new();
        for &start in self.awake().iter() {
            // Up to the first parent that is known: mostly the next one.
            chain.clear();
            let mut current = Some(start);
            while let Some(index) = current.filter(|&index| !known[index]) {
                if chain.len() > self.objects.len() {
                    break;
                }
                chain.push(index);
                current = self.objects[index].parent;
            }
            for &index in chain.iter().rev() {
                let object = &self.objects[index];
                worlds[index] = placed(index).unwrap_or_else(|| {
                    let local = self.local_of(index);
                    match object.parent.filter(|&parent| known[parent]) {
                        Some(parent) => worlds[parent] * local,
                        None => local,
                    }
                });
                known[index] = true;
            }
        }
        if let Some(components) = &self.constraints {
            let ids: Vec<u32> = self.objects.iter().map(|object| object.node).collect();
            let parents: Vec<Option<usize>> =
                self.objects.iter().map(|object| object.parent).collect();
            let locals = |at: usize| self.constrained_local(at);
            let follows = |at: usize| {
                self.driven_matrix(at, bodies.get(self.objects[at].entity))
                    .is_none()
            };
            let index = |id: u32| self.index.get(&id).copied();
            constraints::apply_among(
                components,
                &ids,
                &parents,
                &locals,
                &follows,
                &index,
                &mut worlds,
            );
        }
        worlds
    }

    /// Put an object at a world matrix: its body follows (keeping its
    /// velocity) and its children come along.
    pub fn set_world(&mut self, index: usize, world: Mat4) -> Result<()> {
        if self.seen_world(index).is_some() {
            return self.place_seen(index, world);
        }
        check_matrix(world)?;
        let parent = self.objects[index]
            .parent
            .map(|parent| self.world_of(parent));
        let object = &mut self.objects[index];
        object.local = parent.map_or(world, |parent| parent.inverse() * world);
        object.matrix = world;
        object.moved = true;
        let node = object.node;
        self.sync_body(index, world);
        if let Some(navigation) = &mut self.navigation {
            if navigation.is_agent(node) {
                navigation.warp(node, world);
            }
        }
        Ok(())
    }

    /// Remember where the object is now, before another thing begins to
    /// place it: its parent instead of physics, or the other way round.
    pub fn settle(&mut self, index: usize) {
        self.in_tick(|stage| stage.settle_now(index));
    }

    fn settle_now(&mut self, index: usize) {
        let world = self.world_of(index);
        let parent = self.objects[index]
            .parent
            .map(|parent| self.world_of(parent));
        let object = &mut self.objects[index];
        object.local = parent.map_or(world, |parent| parent.inverse() * world);
        object.matrix = world;
        self.sync_body(index, world);
    }

    /// The body of an object at `world`, at its place.
    pub fn sync_body(&mut self, index: usize, world: Mat4) {
        let object = &self.objects[index];
        let (entity, offset, rotation) = (object.entity, object.body_offset, object.body_rotation);
        let Ok(column) = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)
        else {
            return;
        };
        let Some(body) = column.get_mut(entity) else {
            return;
        };
        let (_, turn, position) = world.to_scale_rotation_translation();
        let orientation = (turn * rotation.inverse()).normalize();
        let upright = self.self_driven.contains(&entity);
        if !upright {
            orient(body, orientation);
            // One that does not rotate is turned by hand and stays so.
            if freeze(body, self.objects[index].rotates) {
                self.objects[index].frozen = true;
            }
        }
        let q = if upright {
            body.orientation()
        } else {
            orientation
        };
        body.position = (position + q * offset).to_array();
    }

    /// The body of an object that navigation places: at the collider's
    /// centre, turned with the object and still.
    pub fn drive_body(&mut self, index: usize, world: Mat4) {
        self.sync_body(index, world);
        let object = &self.objects[index];
        let (_, turn, position) = world.to_scale_rotation_translation();
        // Shapes that do not turn (spheres) still go round with their centre.
        let centre =
            position + (turn * object.body_rotation.inverse()).normalize() * object.body_offset;
        let entity = object.entity;
        if let Ok(column) = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)
        {
            if let Some(body) = column.get_mut(entity) {
                body.position = centre.to_array();
                body.velocity = [0.0; 3];
                if let Some(angular) = &mut body.angular {
                    angular.velocity = [0.0; 3];
                }
            }
        }
    }

    /// Whether a NavMesh Agent places the object now.
    fn walks(&self, node: u32) -> bool {
        self.navigation
            .as_ref()
            .is_some_and(|navigation| navigation.agent_matrix(node).is_some())
    }

    /// The Rigidbody a collider without its own belongs to, by place: the
    /// nearest above its object. What a character or an agent carries
    /// belongs to none, and touches nothing it stands on.
    pub fn rigidbody_of(&self, index: usize) -> Option<usize> {
        let bodies = self.world.components();
        let bodies = bodies.column::<Body3d>(BODY_COMPONENT).ok()?;
        let mut above = self.objects[index].parent;
        for _ in 0..MAX_DEPTH {
            let at = above?;
            let object = &self.objects[at];
            if self.self_driven.contains(&object.entity) || self.walks(object.node) {
                return None;
            }
            let body = bodies.get(object.entity);
            if body.is_some_and(|body| body.inverse_mass > 0.0 || body.kinematic) {
                return Some(at);
            }
            above = object.parent;
        }
        None
    }

    /// Colliders without a Rigidbody of their own follow their objects: as
    /// parts of the Rigidbody above, or, when there is none, just carried
    /// along. Dynamic bodies simulate on their own.
    /// Returns the world matrices, which this does not change, when it needed
    /// them.
    pub fn carry_static_children(&mut self) -> Result<Option<Matrices>> {
        let worlds = self.matrices();
        let version = self.version_of(&worlds);
        let changed = self.changed_between(self.carried_at, version);
        self.carried_at = version;
        let (links, targets) = match &changed {
            Some(changed) if changed.is_empty() => Default::default(),
            Some(changed) => self.what_to_carry(changed, &worlds)?,
            None => self.what_to_carry(&self.awake(), &worlds)?,
        };
        #[cfg(debug_assertions)]
        if changed.is_some() {
            let all = self.what_to_carry(&self.awake(), &worlds)?;
            assert_eq!(
                (&links, &targets),
                (&all.0, &all.1),
                "bodies carried unseen"
            );
        }
        if links.is_empty() && targets.is_empty() {
            return Ok(Some(worlds));
        }
        for (entity, link) in links {
            match link {
                Some(link) => parts::place(&mut self.world, entity, link)?,
                None => parts::detach(&mut self.world, entity)?,
            }
        }
        let bodies = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?;
        for (entity, position, turn) in targets {
            if let Some(body) = bodies.get_mut(entity) {
                body.position = position.to_array();
                orient(body, turn);
            }
        }
        Ok(Some(worlds))
    }

    /// The parts of bodies that are others now, and where bodies without a
    /// mass are to be that are somewhere else, among `some`.
    #[allow(clippy::type_complexity)]
    fn what_to_carry(
        &self,
        some: &[usize],
        worlds: &[Mat4],
    ) -> Result<(Vec<(u32, Option<ColliderPart>)>, Vec<(u32, Vec3, Quat)>)> {
        let bodies = self.world.components().column::<Body3d>(BODY_COMPONENT)?;
        let tied = parts::any(self.world.components());
        let mut targets: Vec<(u32, Vec3, Quat)> = Vec::new();
        let mut links: Vec<(u32, Option<ColliderPart>)> = Vec::new();
        for &index in some.iter().filter(|at| !self.stock.waits(**at)) {
            let object = &self.objects[index];
            let known = tied
                .then(|| parts::part_of(self.world.components(), object.entity))
                .flatten();
            let Some(parent) = object.parent else {
                if known.is_some() {
                    links.push((object.entity, None));
                }
                continue;
            };
            let Some(body) = bodies.get(object.entity) else {
                continue;
            };
            if body.inverse_mass != 0.0
                || self.self_driven.contains(&object.entity)
                || self.walks(object.node)
            {
                if known.is_some() {
                    links.push((object.entity, None));
                }
                continue;
            }
            let (_, turn, position) = worlds[index].to_scale_rotation_translation();
            let q = (turn * object.body_rotation.inverse()).normalize();
            let position = position + q * object.body_offset;
            // A kinematic Rigidbody of its own is its own.
            let above = (!body.kinematic).then_some(index);
            let owner = above.and_then(|index| self.rigidbody_of(index));
            let owner = owner.map(|at| self.objects[at].entity);
            let owned = owner.and_then(|owner| Some((owner, bodies.get(owner)?)));
            // Triangles do not turn with anything.
            let fixed = matches!(body.shape, ColliderShape::Mesh | ColliderShape::Terrain);
            let owned = owned.filter(|(_, above)| !fixed || above.inverse_mass == 0.0);
            if let Some((owner, above)) = owned {
                let back = above.orientation().conjugate();
                let link = ColliderPart {
                    owner,
                    position: (back * (position - Vec3::from_array(above.position))).to_array(),
                    rotation: (back * q).normalize().to_array(),
                };
                // Rounding is no movement: it would keep the body awake.
                let far = position.abs().max_element();
                let same = |old: ColliderPart| old.follows(&link, 1e-5 + far * 1e-6);
                if !known.is_some_and(same) {
                    links.push((object.entity, Some(link)));
                }
                if above.inverse_mass > 0.0 {
                    // It moves with the body inside the step.
                    continue;
                }
            } else if object.extra_of.is_some() {
                let of = self.objects[parent].entity;
                if known.is_none_or(|known| known.owner != of) {
                    links.push((object.entity, Some(ColliderPart::of(of))));
                }
            } else if known.is_some() {
                links.push((object.entity, None));
            }
            // To write where it is already would be news of it.
            let mut there = *body;
            there.position = position.to_array();
            orient(&mut there, q);
            if there != *body {
                targets.push((object.entity, position, q));
            }
        }
        Ok((links, targets))
    }

    /// Whether one of the objects of two entities is under the other.
    pub fn related(&self, a: u32, b: u32) -> bool {
        let index = |entity: u32| self.by_entity.get(&entity).copied();
        let (Some(a), Some(b)) = (index(a), index(b)) else {
            return false;
        };
        let above = |mut at: usize, wanted: usize| {
            for _ in 0..MAX_DEPTH {
                match self.objects[at].parent {
                    Some(parent) if parent == wanted => return true,
                    Some(parent) => at = parent,
                    None => return false,
                }
            }
            false
        };
        above(a, b) || above(b, a)
    }

    /// The object holding an entity (its further colliders count as it).
    pub fn owner_of(&self, entity: u32) -> Option<u32> {
        let object = &self.objects[*self.by_entity.get(&entity)?];
        Some(object.extra_of.unwrap_or(object.node))
    }
}

pub(crate) fn check_matrix(matrix: Mat4) -> Result<()> {
    if !matrix.is_finite() {
        return Err(Error(
            "the place, turn or size of an object is no number: a division by zero, or a size of 0 above it".into(),
        ));
    }
    let place = matrix.w_axis.truncate();
    if place.abs().max_element() > MAX_COORDINATE {
        return Err(Error(format!(
            "an object is at most {} km from the middle of the world along an axis, not at {}, {}, {}: use ctx.shift_world in a large world",
            MAX_COORDINATE / 1000.0,
            place.x,
            place.y,
            place.z
        )));
    }
    Ok(())
}
