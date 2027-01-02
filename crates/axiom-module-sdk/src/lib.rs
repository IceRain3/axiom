//! What a game module written in Rust uses. A module is a library of plain
//! functions that scripts call:
//!
//! ```rust,ignore
//! use axiom_module_sdk::{Bytes, Floats};
//!
//! /// `module.run("smooth", [heights, 0.5])`
//! #[no_mangle]
//! pub extern "C" fn smooth(heights: Floats, by: f32) {
//!     let mut values = heights.to_vec();
//!     for at in 1..values.len() {
//!         values[at] += (values[at - 1] - values[at]) * by;
//!     }
//!     heights.write(0, &values);
//! }
//! ```
//!
//! Parameters and results are `i32`, `i64`, `f32`, `f64`, the lists
//! [`Bytes`], [`Ints`] and [`Floats`], and [`Mesh`]; a `vec3` of a script
//! arrives as three `f32`. Whole pieces are copied between a list and the
//! module, so read once, work on a `Vec` and write once.
//!
//! What goes wrong (a place outside a list, triangles of vertices there are
//! not) ends the function; the script gets the reason as its error. A
//! `static` keeps its value between calls, but not between calls in the
//! background: each of those begins anew.

use std::marker::PhantomData;

#[cfg(target_arch = "wasm32")]
mod host {
    #[link(wasm_import_module = "axiom_game")]
    extern "C" {
        pub fn list_len(list: i32) -> i32;
        pub fn list_kind(list: i32) -> i32;
        pub fn list_read(list: i32, from: i32, count: i32, to: *mut u8);
        pub fn list_write(list: i32, at: i32, count: i32, from: *const u8);
        pub fn list_resize(list: i32, count: i32);
        #[allow(clippy::too_many_arguments)]
        pub fn mesh_set(
            mesh: i32,
            vertices: *const f32,
            count: i32,
            normals: *const f32,
            uvs: *const f32,
            colors: *const u8,
            indices: *const i32,
            index_count: i32,
        );
        pub fn mesh_parts(mesh: i32, parts: *const i32, count: i32, names: *const u8, size: i32);
        pub fn mesh_fitted() -> i32;
        pub fn memory_used() -> i64;
        pub fn memory_limit() -> i64;
        pub fn log(text: *const u8, len: i32);
        pub fn fail(text: *const u8, len: i32);
        pub fn panic(text: *const u8, len: i32);
        pub fn object_get(id: i64, name: *const u8, len: i32) -> f64;
        pub fn object_set(id: i64, name: *const u8, len: i32, value: f64);
        pub fn object_get_vector(id: i64, name: *const u8, len: i32, to: *mut f32);
        pub fn object_set_vector(id: i64, name: *const u8, len: i32, x: f32, y: f32, z: f32);
        pub fn objects_get_positions(ids: *const i64, count: i32, to: *mut f32);
        pub fn objects_set_positions(ids: *const i64, count: i32, from: *const f32);
        pub fn scene_raycast(
            rays: *const f32,
            count: i32,
            distance: f32,
            ignore: i64,
            layers: i32,
            triggers: i32,
            to: *mut u8,
        );
        pub fn object_set_mesh(id: i64, name: *const u8, len: i32, mesh: i32);
        pub fn object_find(name: *const u8, len: i32) -> i64;
        pub fn object_set_text(id: i64, name: *const u8, len: i32, text: *const u8, size: i32);
        pub fn object_spawn(path: *const u8, len: i32, x: f32, y: f32, z: f32) -> i64;
        pub fn object_copy(id: i64, x: f32, y: f32, z: f32) -> i64;
        pub fn object_destroy(id: i64);
        pub fn object_component(id: i64, name: *const u8, len: i32, json: *const u8, size: i32);
        pub fn object_component_enable(id: i64, name: *const u8, len: i32, on: i32);
        pub fn object_component_read(
            id: i64,
            name: *const u8,
            len: i32,
            to: *mut u8,
            room: i32,
        ) -> i32;
        pub fn object_create(name: *const u8, len: i32, x: f32, y: f32, z: f32) -> i64;
        pub fn scene_add(path: *const u8, len: i32, x: f32, y: f32, z: f32);
        pub fn scene_progress(path: *const u8, len: i32) -> f64;
        pub fn scene_unload(path: *const u8, len: i32);
    }
}

/// Outside a game there is nothing to reach: tests of a module call its own
/// functions with vectors.
#[cfg(not(target_arch = "wasm32"))]
mod host {
    macro_rules! only_in_a_game {
        ($($name:ident($($kind:ty),*) $(-> $out:ty)?;)*) => {
            $(#[allow(clippy::too_many_arguments)]
            pub unsafe fn $name($(_: $kind),*) $(-> $out)? {
                panic!(concat!(stringify!($name), " works only in a game"))
            })*
        };
    }
    only_in_a_game! {
        list_len(i32) -> i32;
        list_kind(i32) -> i32;
        list_read(i32, i32, i32, *mut u8);
        list_write(i32, i32, i32, *const u8);
        list_resize(i32, i32);
        mesh_set(i32, *const f32, i32, *const f32, *const f32, *const u8, *const i32, i32);
        mesh_parts(i32, *const i32, i32, *const u8, i32);
        mesh_fitted() -> i32;
        memory_used() -> i64;
        memory_limit() -> i64;
        log(*const u8, i32);
        fail(*const u8, i32);
        object_get(i64, *const u8, i32) -> f64;
        object_set(i64, *const u8, i32, f64);
        object_get_vector(i64, *const u8, i32, *mut f32);
        object_set_vector(i64, *const u8, i32, f32, f32, f32);
        objects_get_positions(*const i64, i32, *mut f32);
        objects_set_positions(*const i64, i32, *const f32);
        scene_raycast(*const f32, i32, f32, i64, i32, i32, *mut u8);
        object_set_mesh(i64, *const u8, i32, i32);
        object_find(*const u8, i32) -> i64;
        object_set_text(i64, *const u8, i32, *const u8, i32);
        object_spawn(*const u8, i32, f32, f32, f32) -> i64;
        object_copy(i64, f32, f32, f32) -> i64;
        object_destroy(i64);
        object_component(i64, *const u8, i32, *const u8, i32);
        object_component_enable(i64, *const u8, i32, i32);
        object_component_read(i64, *const u8, i32, *mut u8, i32) -> i32;
        object_create(*const u8, i32, f32, f32, f32) -> i64;
        scene_add(*const u8, i32, f32, f32, f32);
        scene_progress(*const u8, i32) -> f64;
        scene_unload(*const u8, i32);
    }
}

mod kinds {
    /// Numbers a list can hold.
    pub trait Value: Copy + Default {
        const KIND: i32;
        const NAME: &'static str;
    }
    impl Value for u8 {
        const KIND: i32 = 0;
        const NAME: &'static str = "bytes";
    }
    impl Value for i32 {
        const KIND: i32 = 1;
        const NAME: &'static str = "ints";
    }
    impl Value for f32 {
        const KIND: i32 = 2;
        const NAME: &'static str = "floats";
    }
}

/// A list a script made with `floats(n)`, `ints(n)` or `bytes(n)`. It holds
/// until the function returns.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct List<T: kinds::Value>(i32, PhantomData<T>);

pub type Bytes = List<u8>;
pub type Ints = List<i32>;
pub type Floats = List<f32>;

// The host checks every place and count of what these pass on, and copies
// values of the list's kind: `check` makes sure that it is `T`.
impl<T: kinds::Value> List<T> {
    fn check(self) {
        // SAFETY: a handle and nothing else.
        if unsafe { host::list_kind(self.0) } != T::KIND {
            fail(&format!("the function wants a list of {}", T::NAME));
        }
    }

    pub fn len(self) -> usize {
        // SAFETY: a handle and nothing else.
        unsafe { host::list_len(self.0) as usize }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Fill `into` with the values from `from` on.
    pub fn read(self, from: usize, into: &mut [T]) {
        self.check();
        // SAFETY: the host writes `into.len()` values there; any bytes are
        // a value of `T`.
        unsafe {
            host::list_read(
                self.0,
                from as i32,
                into.len() as i32,
                into.as_mut_ptr().cast(),
            )
        }
    }

    /// Copy `values` over those from `at` on.
    pub fn write(self, at: usize, values: &[T]) {
        self.check();
        // SAFETY: the host only reads `values.len()` values there.
        unsafe {
            host::list_write(
                self.0,
                at as i32,
                values.len() as i32,
                values.as_ptr().cast(),
            )
        }
    }

    pub fn to_vec(self) -> Vec<T> {
        let mut values = vec![T::default(); self.len()];
        self.read(0, &mut values);
        values
    }

    /// Make it longer (with zeros) or shorter.
    pub fn resize(self, count: usize) {
        // SAFETY: numbers only.
        unsafe { host::list_resize(self.0, count as i32) }
    }

    /// Hold these values and no others.
    pub fn set(self, values: &[T]) {
        self.resize(values.len());
        self.write(0, values);
    }
}

/// A mesh a script made with `ctx.create_mesh(…)`.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Mesh(i32);

/// What a mesh is to be made of. Empty `normals`, `uvs` and `colors` are
/// left out.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    /// Three a triangle, counter-clockwise seen from outside.
    pub indices: Vec<i32>,
    /// Which triangles have which material, as `parts` of
    /// `ctx.create_mesh`. Without any, all have the object's own.
    pub parts: Vec<Part>,
}

/// Triangles of a mesh with a material of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    /// The first of its `indices` and how many there are.
    pub start: usize,
    pub count: usize,
    /// `"Materials/Water.amat"`; empty: the material of the object.
    pub material: String,
}

impl MeshData {
    /// The triangles added from now on have this material:
    ///
    /// ```
    /// # let mut data = axiom_module_sdk::MeshData::default();
    /// # let side = [[0.0; 3]; 4];
    /// data.part("Materials/Ground.amat");
    /// data.face(side, [0.0, 1.0, 0.0], [255; 4]);
    /// data.part("Materials/Water.amat");
    /// data.face(side, [0.0, 1.0, 0.0], [255; 4]);
    /// ```
    pub fn part(&mut self, material: &str) {
        self.end_part();
        if self.parts.is_empty() && !self.indices.is_empty() {
            // What was there before has the object's own.
            self.parts.push(Part {
                count: self.indices.len(),
                ..Part::default()
            });
        }
        self.parts.push(Part {
            start: self.indices.len(),
            count: 0,
            material: material.to_owned(),
        });
    }

    /// The last part goes up to the triangles there are now.
    fn end_part(&mut self) {
        if let Some(last) = self.parts.last_mut() {
            if last.count == 0 {
                last.count = self.indices.len() - last.start;
            }
        }
    }

    /// Add a flat four-cornered face, its corners counter-clockwise seen
    /// from outside.
    pub fn face(&mut self, corners: [[f32; 3]; 4], normal: [f32; 3], color: [u8; 4]) {
        let first = self.vertices.len() as i32;
        self.vertices.extend(corners);
        self.normals.extend([normal; 4]);
        self.uvs
            .extend([[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
        self.colors.extend([color; 4]);
        self.indices
            .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }
}

fn or_none<T>(list: &[T], vertices: usize, name: &str) -> *const T {
    if list.is_empty() {
        return std::ptr::null();
    }
    if list.len() != vertices {
        fail(&format!("{} {name} for {vertices} vertices", list.len()));
    }
    list.as_ptr()
}

impl Mesh {
    /// Replace all of the mesh.
    /// False when the memory of the game has no room for it: the mesh is as
    /// it was, and the console tells.
    pub fn set(self, data: &MeshData) -> bool {
        let count = data.vertices.len();
        if !data.parts.is_empty() {
            let (mut numbers, mut names) = (Vec::new(), String::new());
            for (at, part) in data.parts.iter().enumerate() {
                // The last one of `part` is still open.
                let open = at + 1 == data.parts.len() && part.count == 0;
                let count = if open {
                    data.indices.len().saturating_sub(part.start)
                } else {
                    part.count
                };
                numbers.extend([part.start, count, part.material.len()].map(|n| n as i32));
                names.push_str(&part.material);
            }
            // SAFETY: three numbers a part, and the names one after another.
            unsafe {
                host::mesh_parts(
                    self.0,
                    numbers.as_ptr(),
                    data.parts.len() as i32,
                    names.as_ptr(),
                    names.len() as i32,
                )
            }
        }
        // SAFETY: every list has as many entries as told, or is null.
        unsafe {
            host::mesh_set(
                self.0,
                data.vertices.as_ptr().cast(),
                count as i32,
                or_none(&data.normals, count, "normals").cast(),
                or_none(&data.uvs, count, "uvs").cast(),
                or_none(&data.colors, count, "colors").cast(),
                data.indices.as_ptr(),
                data.indices.len() as i32,
            )
        }
        // SAFETY: a number and nothing else.
        unsafe { host::mesh_fitted() != 0 }
    }
}

/// The engine calls this first: a panic tells its text and its line from
/// then on.
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn axiom_start() {
    std::panic::set_hook(Box::new(|panic| {
        let said = panic.payload();
        let said = said
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| said.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("without a text");
        let text = match panic.location() {
            Some(place) => format!("{said} ({}:{})", place.file(), place.line()),
            None => said.to_owned(),
        };
        // SAFETY: the host reads the text.
        unsafe { host::panic(text.as_ptr(), text.len() as i32) }
    }));
}

/// Bytes that the lists and meshes of the game take now.
pub fn memory_used() -> u64 {
    // SAFETY: a number and nothing else.
    unsafe { host::memory_used() as u64 }
}

/// Most bytes they may take. A mesh there is no room for stays as it was.
pub fn memory_limit() -> u64 {
    // SAFETY: a number and nothing else.
    unsafe { host::memory_limit() as u64 }
}

/// Write a line to the console.
pub fn log(text: &str) {
    // SAFETY: the host reads the text.
    unsafe { host::log(text.as_ptr(), text.len() as i32) }
}

/// End the function: the script gets the text as its error. The module can
/// be called again.
pub fn fail(text: &str) -> ! {
    // SAFETY: the host reads the text and does not come back.
    unsafe { host::fail(text.as_ptr(), text.len() as i32) }
    unreachable!()
}

/// Where many objects are. Much quicker than one after another.
pub fn positions(of: &[Object]) -> Vec<[f32; 3]> {
    let mut places = vec![[0.0; 3]; of.len()];
    // SAFETY: an object is its id; the host writes three numbers for each.
    unsafe {
        host::objects_get_positions(
            of.as_ptr().cast(),
            of.len() as i32,
            places.as_mut_ptr().cast(),
        )
    }
    places
}

/// Put many objects somewhere at once; there are as many places as objects.
pub fn set_positions(of: &[Object], places: &[[f32; 3]]) {
    assert_eq!(of.len(), places.len(), "a place for each object");
    // SAFETY: an object is its id; the host reads three numbers for each.
    unsafe {
        host::objects_set_positions(of.as_ptr().cast(), of.len() as i32, places.as_ptr().cast())
    }
}

/// Where a ray begins and which way it goes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub from: [f32; 3],
    pub way: [f32; 3],
}

/// What a ray met first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// None for a collider that is of no object.
    pub object: Option<Object>,
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// Rays into the colliders of the scene.
///
/// ```rust,ignore
/// let eyes = Rays::new(50.0).ignore(me);
/// if let Some(hit) = eyes.cast(from, way) { … }
/// let hits = eyes.cast_many(&rays);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Rays {
    distance: f32,
    ignore: i64,
    layers: u32,
    triggers: bool,
}

impl Rays {
    /// Rays of this length, that meet everything.
    pub fn new(distance: f32) -> Self {
        Self {
            distance,
            ignore: -1,
            layers: u32::MAX,
            triggers: true,
        }
    }

    /// Go through this object: the one that looks.
    pub fn ignore(self, object: Object) -> Self {
        Self {
            ignore: object.0,
            ..self
        }
    }

    /// Meet only colliders on one of these layers.
    pub fn layers(self, layers: u32) -> Self {
        Self { layers, ..self }
    }

    /// Whether triggers stop them.
    pub fn triggers(self, triggers: bool) -> Self {
        Self { triggers, ..self }
    }

    pub fn cast(self, from: [f32; 3], way: [f32; 3]) -> Option<Hit> {
        self.cast_many(&[Ray { from, way }])[0]
    }

    /// What each of them meets. Many at once are much quicker than one after
    /// another.
    pub fn cast_many(self, rays: &[Ray]) -> Vec<Option<Hit>> {
        let mut found = vec![[0u8; 40]; rays.len()];
        // SAFETY: a ray is six numbers; the host writes 40 bytes for each.
        unsafe {
            host::scene_raycast(
                rays.as_ptr().cast(),
                rays.len() as i32,
                self.distance,
                self.ignore,
                self.layers as i32,
                self.triggers.into(),
                found.as_mut_ptr().cast(),
            )
        }
        found.iter().map(hit).collect()
    }
}

fn hit(bytes: &[u8; 40]) -> Option<Hit> {
    let mut id = [0; 8];
    id.copy_from_slice(&bytes[..8]);
    let id = i64::from_le_bytes(id);
    let number = |at: usize| {
        let at = 8 + at * 4;
        f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    };
    let distance = number(0);
    (distance >= 0.0).then(|| Hit {
        object: (id >= 0).then_some(Object(id)),
        distance,
        point: [1, 2, 3].map(number),
        normal: [4, 5, 6].map(number),
    })
}

/// An object of the scene by its id. The module needs `"permissions":
/// ["scene"]` in its `.wasm.json`, and it does not work in the background.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Object(pub i64);

impl Object {
    /// The first object of that name.
    pub fn find(name: &str) -> Option<Self> {
        // SAFETY: the host reads the name.
        let id = unsafe { host::object_find(name.as_ptr(), name.len() as i32) };
        (id >= 0).then_some(Self(id))
    }

    /// A number or a flag (1 or 0) scripts read: `"mass"`, `"visible"`.
    pub fn get(self, name: &str) -> f64 {
        // SAFETY: the host reads the name.
        unsafe { host::object_get(self.0, name.as_ptr(), name.len() as i32) }
    }

    pub fn set(self, name: &str, value: f64) {
        // SAFETY: the host reads the name.
        unsafe { host::object_set(self.0, name.as_ptr(), name.len() as i32, value) }
    }

    /// A vector scripts read: `"position"`, `"velocity"`.
    pub fn vector(self, name: &str) -> [f32; 3] {
        let mut value = [0.0; 3];
        // SAFETY: the host reads the name and writes three numbers.
        unsafe {
            host::object_get_vector(self.0, name.as_ptr(), name.len() as i32, value.as_mut_ptr())
        }
        value
    }

    pub fn set_vector(self, name: &str, [x, y, z]: [f32; 3]) {
        // SAFETY: the host reads the name.
        unsafe { host::object_set_vector(self.0, name.as_ptr(), name.len() as i32, x, y, z) }
    }

    /// Give it a mesh: `"mesh"` or `"collider_mesh"`; None takes it away.
    pub fn set_mesh(self, name: &str, mesh: Option<Mesh>) {
        let mesh = mesh.map_or(-1, |mesh| mesh.0);
        // SAFETY: the host reads the name.
        unsafe { host::object_set_mesh(self.0, name.as_ptr(), name.len() as i32, mesh) }
    }

    /// A text: `"model"`, `"material"`, `"name"`; None is the object's own.
    pub fn set_text(self, name: &str, text: Option<&str>) {
        let (at, size) = optional(text);
        // SAFETY: the host reads the name and the text.
        unsafe { host::object_set_text(self.0, name.as_ptr(), name.len() as i32, at, size) }
    }

    /// An instance of a prefab: `"Prefabs/Shot"`. None: the game is full.
    pub fn spawn(prefab: &str, [x, y, z]: [f32; 3]) -> Option<Self> {
        // SAFETY: the host reads the path.
        let id = unsafe { host::object_spawn(prefab.as_ptr(), prefab.len() as i32, x, y, z) };
        (id >= 0).then_some(Self(id))
    }

    /// An object with nothing on it. None: the game is full.
    pub fn create(name: &str, [x, y, z]: [f32; 3]) -> Option<Self> {
        // SAFETY: the host reads the name.
        let id = unsafe { host::object_create(name.as_ptr(), name.len() as i32, x, y, z) };
        (id >= 0).then_some(Self(id))
    }

    /// A copy of the object as it is now.
    pub fn copy(self, [x, y, z]: [f32; 3]) -> Option<Self> {
        // SAFETY: only numbers.
        let id = unsafe { host::object_copy(self.0, x, y, z) };
        (id >= 0).then_some(Self(id))
    }

    /// It leaves the game when the scripts of this step are done.
    pub fn destroy(self) {
        // SAFETY: only a number.
        unsafe { host::object_destroy(self.0) }
    }

    /// Give it a component, or change the settings named in `json` (an
    /// object, `"{}"` for none) of the one it has.
    pub fn set_component(self, name: &str, json: &str) {
        let (at, size) = optional(Some(json));
        // SAFETY: the host reads the name and the settings.
        unsafe { host::object_component(self.0, name.as_ptr(), name.len() as i32, at, size) }
    }

    /// Switch a component on or off; it keeps its settings.
    pub fn enable_component(self, name: &str, on: bool) {
        // SAFETY: the host reads the name.
        unsafe {
            host::object_component_enable(self.0, name.as_ptr(), name.len() as i32, on.into())
        }
    }

    /// The settings of a component as JSON, None when it has no such one.
    pub fn component(self, name: &str) -> Option<String> {
        let mut json = vec![0; 1024];
        loop {
            let room = json.len() as i32;
            // SAFETY: the host writes at most `room` bytes.
            let length = unsafe {
                let (at, len) = (name.as_ptr(), name.len() as i32);
                host::object_component_read(self.0, at, len, json.as_mut_ptr(), room)
            };
            let length = usize::try_from(length).ok()?;
            if length <= json.len() {
                json.truncate(length);
                return String::from_utf8(json).ok();
            }
            json.resize(length, 0);
        }
    }

    pub fn remove_component(self, name: &str) {
        let (at, size) = optional(None);
        // SAFETY: the host reads the name.
        unsafe { host::object_component(self.0, name.as_ptr(), name.len() as i32, at, size) }
    }
}

fn optional(text: Option<&str>) -> (*const u8, i32) {
    text.map_or((core::ptr::null(), -1), |text| {
        (text.as_ptr(), text.len() as i32)
    })
}

/// Another scene in the running one, by its path: `Scene("Scenes/Cave")`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scene<'a>(pub &'a str);

/// How far a scene is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Loading {
    /// 0 to 1.
    Loads(f64),
    /// It is there, under this object.
    Ready(Object),
    /// It failed (the console says why) or was not asked for.
    None,
}

impl Scene<'_> {
    /// Load it in the background and put it into the game at a place.
    pub fn add(self, [x, y, z]: [f32; 3]) {
        // SAFETY: the host reads the path.
        unsafe { host::scene_add(self.0.as_ptr(), self.0.len() as i32, x, y, z) }
    }

    pub fn progress(self) -> Loading {
        // SAFETY: the host reads the path.
        let at = unsafe { host::scene_progress(self.0.as_ptr(), self.0.len() as i32) };
        match at {
            at if at < 0.0 => Loading::None,
            at if at < 1.0 => Loading::Loads(at),
            at => Loading::Ready(Object(at as i64 - 1)),
        }
    }

    pub fn unload(self) {
        // SAFETY: the host reads the path.
        unsafe { host::scene_unload(self.0.as_ptr(), self.0.len() as i32) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_go_up_to_the_next_one() {
        let mut data = MeshData::default();
        let side = [[0.0; 3]; 4];
        data.face(side, [0.0, 1.0, 0.0], [255; 4]);
        data.part("Water");
        data.face(side, [0.0, 1.0, 0.0], [255; 4]);
        data.face(side, [0.0, 1.0, 0.0], [255; 4]);
        data.part("Ice");
        let part = |start, count, material: &str| Part {
            start,
            count,
            material: material.into(),
        };
        assert_eq!(
            data.parts,
            [part(0, 6, ""), part(6, 12, "Water"), part(18, 0, "Ice")]
        );
    }

    #[test]
    fn faces_make_two_triangles_each() {
        let mut data = MeshData::default();
        let square = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        data.face(square, [0.0, 0.0, 1.0], [255; 4]);
        data.face(square, [0.0, 0.0, 1.0], [9; 4]);
        assert_eq!(data.vertices.len(), 8);
        assert_eq!(data.indices[6..], [4, 5, 6, 4, 6, 7]);
        assert_eq!((data.colors[4], data.uvs.len()), ([9; 4], 8));
    }

    #[test]
    #[should_panic(expected = "works only in a game")]
    fn outside_a_game_there_are_no_lists() {
        List::<f32>(0, PhantomData).len();
    }
}
