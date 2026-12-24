//! Draws the meshes made while the game runs: puts what changed in them on
//! the graphics card and gives every part its material. Used by the game's
//! window and by the editor. Material files are read off the frame; until
//! one is there its part has the object's own look.
use crate::dynamic_mesh::{Change, MeshRef, MeshVertex, MeshWatch};
use crate::jobs::Job;
use axiom_assets::surfaces::{is_material_file, MaterialFile, MaterialLibrary, ResolvedSurface};
use axiom_assets::{Asset, MaterialSettings};
use axiom_core::{Error, Result};
use axiom_render::gpu3d::{Renderer3d, Vertex};
use axiom_render::shader::{surface_shader, CustomShader};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// An uploaded mesh whose material is used, and its tint.
pub type Look = (u32, [f32; 4]);

struct Loaded {
    surface: ResolvedSurface,
    settings: MaterialSettings,
    shader: Option<CustomShader>,
}

enum Material {
    Loading(Job<Loaded>),
    /// Uploaded; its shader is being compiled.
    Compiling(Look),
    Ready(Look),
    /// It was told about; the object's own look is used.
    Broken,
}

enum Model {
    Loading(Job<Arc<Asset>>),
    Ready(Look),
    Broken,
}

struct Drawn {
    watch: MeshWatch,
    stamp: u64,
    geometry: u32,
    /// Handles by the part and the mesh whose material it has.
    parts: HashMap<(usize, u32), u32>,
}

#[derive(Default)]
pub struct MeshPainter {
    meshes: HashMap<u64, Drawn>,
    materials: HashMap<String, Material>,
    /// Assets scripts gave to objects.
    models: HashMap<String, Model>,
    /// Uploaded meshes in the material of another, by both handles.
    dressed: HashMap<(u32, u32), u32>,
    errors: Vec<String>,
    /// What the last mesh is drawn with.
    looks: Vec<Look>,
    vertices: Vec<Vertex>,
}

fn load(root: &Path, library: &MaterialLibrary, name: &str) -> Result<Loaded> {
    let picture = [".png", ".jpg", ".jpeg", ".webp", ".bmp", ".tga"];
    let lower = name.to_ascii_lowercase();
    let material = if is_material_file(name) {
        MaterialFile::load(root, name)?
    } else if picture.iter().any(|kind| lower.ends_with(kind)) {
        // A picture alone is a material of it.
        axiom_assets::surfaces::SurfaceMaterial {
            albedo: Some(name.to_owned()),
            ..Default::default()
        }
    } else {
        let found = library.materials.get(name);
        found
            .cloned()
            .ok_or_else(|| Error("there is no such material in the scene".into()))?
    };
    // The mesh behind the material is never drawn: a square will do.
    let square: Asset = axiom_assets::builtin::Primitive::Quad.asset()?;
    Ok(Loaded {
        surface: material.resolve(root, &square)?,
        settings: material.settings(),
        shader: surface_shader(root, &material)?,
    })
}

fn convert(into: &mut Vec<Vertex>, from: &[MeshVertex]) {
    into.clear();
    into.extend(from.iter().map(|vertex| Vertex {
        position: vertex.position,
        normal: vertex.normal,
        uv: vertex.uv,
        color: vertex.color,
    }));
}

impl MeshPainter {
    /// What to draw `mesh` with, as (handle, tint) for each of its parts.
    /// `own` is the object's own look.
    pub fn draw(
        &mut self,
        renderer: &mut Renderer3d,
        root: &Path,
        library: &Arc<MaterialLibrary>,
        mesh: &MeshRef,
        own: Look,
    ) -> Result<&[Look]> {
        self.looks.clear();
        self.upload(renderer, mesh)?;
        let (Some(data), true) = (mesh.data(), self.meshes.contains_key(&mesh.id())) else {
            return Ok(&self.looks);
        };
        for (at, part) in data.parts.iter().enumerate() {
            if part.count == 0 {
                continue;
            }
            let look = match part.material.as_str() {
                "" => own,
                name => self.material(renderer, root, library, name).unwrap_or(own),
            };
            let Some(drawn) = self.meshes.get_mut(&mesh.id()) else {
                break;
            };
            let handle = match drawn.parts.get(&(at, look.0)) {
                Some(handle) => *handle,
                None => {
                    let range = part.start..part.start + part.count;
                    let handle = renderer.create_mesh_part(
                        drawn.geometry,
                        range,
                        data.part_box(part),
                        look.0,
                    )?;
                    drawn.parts.insert((at, look.0), handle);
                    handle
                }
            };
            self.looks.push((handle, look.1));
        }
        Ok(&self.looks)
    }

    /// The look of an object whose asset or material a script replaced;
    /// `own` until the files are read.
    pub fn worn(
        &mut self,
        renderer: &mut Renderer3d,
        root: &Path,
        library: &Arc<MaterialLibrary>,
        (model, material): (Option<&str>, Option<&str>),
        own: Look,
    ) -> Result<Look> {
        let shown = match model {
            Some(path) => self.model(renderer, root, path).unwrap_or(own),
            None => own,
        };
        let Some(look) = material.and_then(|name| self.material(renderer, root, library, name))
        else {
            return Ok(shown);
        };
        let key = (shown.0, look.0);
        let handle = match self.dressed.get(&key) {
            Some(handle) => *handle,
            None => {
                let handle = renderer.create_dressed_mesh(shown.0, look.0)?;
                self.dressed.insert(key, handle);
                handle
            }
        };
        renderer.follow_mesh(handle, shown.0);
        Ok((handle, look.1))
    }

    fn model(&mut self, renderer: &mut Renderer3d, root: &Path, path: &str) -> Option<Look> {
        let job = match self.models.get(path) {
            Some(Model::Ready(look)) => return Some(*look),
            Some(Model::Broken) => return None,
            Some(Model::Loading(job)) => job,
            None => {
                let (root, name) = (root.to_owned(), path.to_owned());
                let job = Job::start(move || {
                    // A simple shape goes by its name: "Sphere".
                    let mut shapes = axiom_assets::builtin::Primitive::ALL.into_iter();
                    if let Some(shape) = shapes.find(|shape| shape.name() == name) {
                        return shape.asset().map(Arc::new);
                    }
                    let mut store = axiom_assets::AssetStore::default();
                    let id = store.load(&root, Path::new(&name))?;
                    store.get(id)
                });
                self.models.insert(path.to_owned(), Model::Loading(job));
                return None;
            }
        };
        let ready = job.take()?.and_then(|asset| {
            let settings = MaterialSettings::from_manifest(&asset.material);
            let handle = renderer.upload_asset_maps(&asset, [None, None])?;
            renderer.set_material(handle, settings)?;
            Ok((handle, settings.tint))
        });
        let (model, look) = match ready {
            Ok(look) => (Model::Ready(look), Some(look)),
            Err(error) => {
                self.errors.push(format!("the model {path}: {error}"));
                (Model::Broken, None)
            }
        };
        self.models.insert(path.to_owned(), model);
        look
    }

    /// A mesh of the host is unloaded: nothing shows it any more.
    pub fn forget(&mut self, renderer: &mut Renderer3d, mesh: u32) -> Result<()> {
        let mut result = Ok(());
        self.dressed.retain(|&(shown, look), &mut handle| {
            let gone = shown == mesh || look == mesh;
            if gone {
                result = renderer.remove_mesh_part(handle);
            }
            !gone
        });
        result
    }

    fn upload(&mut self, renderer: &mut Renderer3d, mesh: &MeshRef) -> Result<()> {
        let known = self.meshes.get(&mesh.id()).map(|drawn| drawn.stamp);
        let Some(update) = mesh.since(known) else {
            return Ok(());
        };
        let data = &update.data;
        let Some(drawn) = self.meshes.get_mut(&mesh.id()) else {
            convert(&mut self.vertices, &data.vertices);
            let geometry = renderer.create_geometry(&self.vertices, &data.indices)?;
            self.meshes.insert(
                mesh.id(),
                Drawn {
                    watch: mesh.watch(),
                    stamp: update.stamp,
                    geometry,
                    parts: HashMap::new(),
                },
            );
            return Ok(());
        };
        drawn.stamp = update.stamp;
        for change in update.changes.iter().flatten() {
            match change {
                Change::Vertices(range) => {
                    convert(&mut self.vertices, &data.vertices[range.clone()]);
                    renderer.update_geometry_vertices(
                        drawn.geometry,
                        range.start,
                        &self.vertices,
                        [data.min, data.max],
                    )?;
                }
                Change::Indices(range) => renderer.update_geometry_indices(
                    drawn.geometry,
                    range.start,
                    &data.indices[range.clone()],
                )?,
            }
        }
        if update.changes.is_none() {
            convert(&mut self.vertices, &data.vertices);
            renderer.replace_geometry(drawn.geometry, &self.vertices, &data.indices)?;
            // Parts there are no more go, the others show the new numbers.
            let mut left = Vec::new();
            for (&(at, look), &handle) in &drawn.parts {
                match data.parts.get(at).filter(|part| part.count > 0) {
                    Some(part) => renderer.set_mesh_part(
                        handle,
                        drawn.geometry,
                        part.start..part.start + part.count,
                        data.part_box(part),
                    )?,
                    None => left.push((at, look, handle)),
                }
            }
            for (at, look, handle) in left {
                drawn.parts.remove(&(at, look));
                renderer.remove_mesh_part(handle)?;
            }
        } else {
            // Culling follows the box around the vertices.
            for (&(at, _), &handle) in &drawn.parts {
                let part = &data.parts[at];
                let range = part.start..part.start + part.count;
                renderer.set_mesh_part(handle, drawn.geometry, range, data.part_box(part))?;
            }
        }
        Ok(())
    }

    /// Load materials before anything wears them. Returns those that are
    /// ready, and those that never will be: an error was told.
    pub fn prepare<'a>(
        &mut self,
        renderer: &mut Renderer3d,
        root: &Path,
        library: &Arc<MaterialLibrary>,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut ready = Vec::new();
        for name in names {
            let known = self.material(renderer, root, library, name).is_some();
            if known || matches!(self.materials.get(name), Some(Material::Broken)) {
                ready.push(name.to_owned());
            }
        }
        ready
    }

    /// The look of a material by name, None while there is none.
    fn material(
        &mut self,
        renderer: &mut Renderer3d,
        root: &Path,
        library: &Arc<MaterialLibrary>,
        name: &str,
    ) -> Option<Look> {
        let job = match self.materials.get(name) {
            Some(Material::Ready(look)) => return Some(*look),
            Some(Material::Broken) => return None,
            Some(Material::Compiling(look)) => {
                let look = *look;
                if !renderer.shader_ready(look.0) {
                    return None;
                }
                self.materials
                    .insert(name.to_owned(), Material::Ready(look));
                return Some(look);
            }
            Some(Material::Loading(job)) => job,
            None => {
                let (path, library, wanted): (PathBuf, _, _) =
                    (root.to_owned(), library.clone(), name.to_owned());
                let job = Job::start(move || load(&path, &library, &wanted));
                self.materials
                    .insert(name.to_owned(), Material::Loading(job));
                return None;
            }
        };
        let ready = match job.take()? {
            Ok(loaded) => Self::ready(renderer, &loaded),
            Err(error) => Err(error),
        };
        let (material, look) = match ready {
            Ok(look) if !renderer.shader_ready(look.0) => (Material::Compiling(look), None),
            Ok(look) => (Material::Ready(look), Some(look)),
            Err(error) => {
                self.errors
                    .push(format!("the material {name} of a mesh: {error}"));
                (Material::Broken, None)
            }
        };
        self.materials.insert(name.to_owned(), material);
        look
    }

    fn ready(renderer: &mut Renderer3d, loaded: &Loaded) -> Result<Look> {
        let handle = renderer.upload_surface(&loaded.surface)?;
        let finished = renderer
            .set_material(handle, loaded.settings)
            .and_then(|()| match &loaded.shader {
                Some(shader) => pollster::block_on(renderer.set_surface_shader(handle, shader)),
                None => Ok(()),
            });
        if let Err(error) = finished {
            renderer.unload_asset(handle)?;
            return Err(error);
        }
        Ok((handle, loaded.settings.tint))
    }

    /// After a frame: let go of meshes that are gone. Returns what went
    /// wrong since the last time, for the console.
    pub fn finish(&mut self, renderer: &mut Renderer3d) -> Result<Vec<String>> {
        self.errors.extend(renderer.take_shader_errors());
        let gone = self.meshes.iter().filter(|(_, drawn)| drawn.watch.gone());
        let gone: Vec<u64> = gone.map(|(id, _)| *id).collect();
        for id in gone {
            if let Some(drawn) = self.meshes.remove(&id) {
                drawn.unload(renderer)?;
            }
        }
        Ok(std::mem::take(&mut self.errors))
    }

    /// Give everything back to a renderer that goes on (another game).
    pub fn unload(&mut self, renderer: &mut Renderer3d) -> Result<()> {
        for (_, drawn) in self.meshes.drain() {
            drawn.unload(renderer)?;
        }
        for (_, handle) in self.dressed.drain() {
            renderer.remove_mesh_part(handle)?;
        }
        for (_, model) in self.models.drain() {
            if let Model::Ready((handle, _)) = model {
                renderer.unload_asset(handle)?;
            }
        }
        for (_, material) in self.materials.drain() {
            if let Material::Ready((handle, _)) = material {
                renderer.unload_asset(handle)?;
            }
        }
        Ok(())
    }

    /// Whether files are still being read.
    pub fn loading(&self) -> bool {
        self.materials
            .values()
            .any(|material| matches!(material, Material::Loading(_) | Material::Compiling(_)))
            || self
                .models
                .values()
                .any(|model| matches!(model, Model::Loading(_)))
    }
}

impl Drawn {
    fn unload(self, renderer: &mut Renderer3d) -> Result<()> {
        for handle in self.parts.into_values() {
            renderer.remove_mesh_part(handle)?;
        }
        renderer.remove_geometry(self.geometry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffers::Memory;
    use crate::dynamic_mesh::{Colors, MeshData, MeshPart, MeshSource, VertexChange};
    use axiom_render::gpu3d::{GpuContext, RenderTarget};
    use axiom_render::scene3d::{Camera3d, Instance3d};
    use std::time::{Duration, Instant};

    fn offscreen(context: &GpuContext) -> Renderer3d {
        let format = axiom_render::gpu3d::wgpu::TextureFormat::Rgba8Unorm;
        pollster::block_on(Renderer3d::offscreen(context, format)).unwrap()
    }

    /// The colour of the middle of the left and of the right half.
    fn halves(context: &GpuContext, target: &RenderTarget) -> [[u8; 3]; 2] {
        let pixels = context.read_pixels(target.texture());
        [16, 48].map(|x| {
            let at = (32 * 64 + x) * 4;
            [pixels[at], pixels[at + 1], pixels[at + 2]]
        })
    }

    /// Two squares side by side, each a part.
    fn two(right: &str) -> MeshData {
        let mut vertices = Vec::new();
        for x in [-2.0f32, 0.0] {
            for (dx, y) in [(0.0, -2.0), (2.0, -2.0), (2.0, 2.0), (0.0, 2.0)] {
                vertices.extend([x + dx, y, 0.0]);
            }
        }
        let part = |start, material: &str| MeshPart {
            start,
            count: 6,
            material: material.into(),
        };
        MeshData::new(&MeshSource {
            vertices: &vertices,
            indices: &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
            parts: vec![part(0, ""), part(6, right)],
            ..Default::default()
        })
        .unwrap()
    }

    /// Neighbours of ice over water look the same at their border as inside.
    #[test]
    fn layers_of_neighbours_show_through_each_other() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-layers-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for (name, tint) in [
            ("Ice.amat", [0.8, 0.9, 1.0, 0.4]),
            ("Water.amat", [0.0, 0.1, 0.9, 0.7]),
        ] {
            let file = MaterialFile::new(axiom_assets::surfaces::SurfaceMaterial {
                shader: axiom_assets::surfaces::SurfaceShader::Unlit,
                tint,
                blend: axiom_assets::Blend::Alpha,
                ..Default::default()
            });
            std::fs::write(root.join(name), serde_json::to_vec(&file).unwrap()).unwrap();
        }
        let library = Arc::default();
        let memory = Memory::default();
        // A square of 8 m at x, ice at 1 m and water at 0, in this order or
        // the other one.
        let block = |x: f32, ice_first: bool| {
            let mut vertices = Vec::new();
            for y in if ice_first { [1.0, 0.0] } else { [0.0, 1.0] } {
                for (dx, z) in [(0.0, 4.0), (8.0, 4.0), (8.0, -4.0), (0.0, -4.0)] {
                    vertices.extend([x + dx, y, z]);
                }
            }
            let names = if ice_first {
                ["Ice.amat", "Water.amat"]
            } else {
                ["Water.amat", "Ice.amat"]
            };
            let part = |at: usize| MeshPart {
                start: at * 6,
                count: 6,
                material: names[at].into(),
            };
            let data = MeshData::new(&MeshSource {
                vertices: &vertices,
                indices: &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
                parts: vec![part(0), part(1)],
                ..Default::default()
            });
            MeshRef::new(&memory, data.unwrap()).unwrap()
        };
        for ice_first in [true, false] {
            for eye in [[-6.0f32, 3.0, 0.0], [6.0, 3.0, 0.0], [-1.0, 2.0, 1.0]] {
                let mut renderer = offscreen(&context);
                renderer.set_background([1.0; 3]).unwrap();
                let mut painter = MeshPainter::default();
                let meshes = [block(-8.0, ice_first), block(0.0, ice_first)];
                let camera = Camera3d {
                    eye,
                    target: [0.0, 0.5, 0.0],
                    fov_degrees: 40.0,
                    ..Default::default()
                };
                let mut target = None;
                loop {
                    let waits = painter.loading() || target.is_none();
                    let mut batches: Vec<(u32, [Instance3d; 1])> = Vec::new();
                    for mesh in &meshes {
                        let looks = painter
                            .draw(&mut renderer, &root, &library, mesh, (0, [1.0; 4]))
                            .unwrap();
                        batches.extend(looks.iter().map(|(handle, color)| {
                            let model = glam::Mat4::IDENTITY.to_cols_array_2d();
                            let color = [color[0], color[1], color[2], 1.0];
                            let values = [0.0; 4];
                            (
                                *handle,
                                [Instance3d {
                                    model,
                                    color,
                                    values,
                                }],
                            )
                        }));
                    }
                    batches.sort_by_key(|(handle, _)| *handle);
                    // A round after the last material came.
                    if !painter.loading() {
                        let list: Vec<_> =
                            batches.iter().map(|(at, one)| (*at, &one[..])).collect();
                        renderer
                            .render_to(&mut target, [64, 64], &list, &camera)
                            .unwrap();
                        if !waits {
                            break;
                        }
                    }
                }
                let pixels = context.read_pixels(target.as_ref().unwrap().texture());
                for y in 0..64 {
                    let at = (y * 64 + 32) * 4;
                    let [r, g, b] = [pixels[at], pixels[at + 1], pixels[at + 2]];
                    // Nothing, ice alone at its far rim, or ice over water;
                    // water over ice is darker.
                    assert!(
                        r > 110,
                        "{ice_first} {eye:?}, row {y}: {r} {g} {b}: water over ice"
                    );
                }
                let middle = (40 * 64 + 32) * 4;
                assert!(pixels[middle] < 160, "both are seen");
            }
        }
    }

    #[test]
    fn meshes_are_drawn_changed_and_forgotten() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = offscreen(&context);
        renderer.set_background([0.0; 3]).unwrap();
        let root = std::env::temp_dir().join(format!("axiom-painter-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let red = MaterialFile::new(axiom_assets::surfaces::SurfaceMaterial {
            tint: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        });
        std::fs::write(root.join("Red.amat"), serde_json::to_vec(&red).unwrap()).unwrap();
        let library = Arc::default();
        let memory = Memory::default();
        let mesh = MeshRef::new(&memory, two("Red.amat")).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 3.0],
            target: [0.0; 3],
            fov_degrees: 45.0,
            ..Default::default()
        };
        let mut painter = MeshPainter::default();
        let mut target = None;
        let mut draw = |painter: &mut MeshPainter, renderer: &mut Renderer3d, mesh: &MeshRef| {
            let looks = painter
                .draw(renderer, &root, &library, mesh, (0, [1.0; 4]))
                .unwrap();
            let batches: Vec<(u32, [Instance3d; 1])> = looks
                .iter()
                .map(|(handle, color)| {
                    let model = glam::Mat4::IDENTITY.to_cols_array_2d();
                    let color = [color[0], color[1], color[2], 1.0];
                    (
                        *handle,
                        [Instance3d {
                            model,
                            color,
                            values: [0.0; 4],
                        }],
                    )
                })
                .collect();
            let batches: Vec<_> = batches.iter().map(|(at, list)| (*at, &list[..])).collect();
            renderer
                .render_to(&mut target, [64, 64], &batches, &camera)
                .unwrap();
            halves(&context, target.as_ref().unwrap())
        };
        // The material is still being read: the object's own look.
        let [left, right] = draw(&mut painter, &mut renderer, &mesh);
        assert!(left[1] > 20 && left == right, "{left:?} {right:?}");
        let end = Instant::now() + Duration::from_secs(20);
        while painter.loading() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(2));
            draw(&mut painter, &mut renderer, &mesh);
        }
        assert!(painter.finish(&mut renderer).unwrap().is_empty());
        let [left, right] = draw(&mut painter, &mut renderer, &mesh);
        assert!(left[1] > 20, "{left:?}");
        assert!(right[0] > 20 && right[1] < 5, "{right:?}");
        // Green vertices on the left, in place.
        let green = [0u8, 255, 0, 255].repeat(4);
        let change = VertexChange {
            colors: Some(Colors::Bytes(&green)),
            ..Default::default()
        };
        mesh.update(0, &change).unwrap();
        let [left, _] = draw(&mut painter, &mut renderer, &mesh);
        assert!(left[1] > 20 && left[0] < 5, "{left:?}");
        // The right square is taken away, then all.
        mesh.update_indices(6, &[0; 6]).unwrap();
        let [_, right] = draw(&mut painter, &mut renderer, &mesh);
        assert_eq!(right, [0; 3]);
        mesh.set(MeshData::default()).unwrap();
        assert_eq!(draw(&mut painter, &mut renderer, &mesh), [[0; 3]; 2]);
        // An unknown material is told about once and drawn as the object.
        mesh.set(two("None.amat")).unwrap();
        draw(&mut painter, &mut renderer, &mesh);
        while painter.loading() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(2));
            draw(&mut painter, &mut renderer, &mesh);
        }
        let errors = painter.finish(&mut renderer).unwrap();
        assert!(
            errors.len() == 1 && errors[0].contains("None.amat"),
            "{errors:?}"
        );
        let [left, right] = draw(&mut painter, &mut renderer, &mesh);
        assert_eq!(left, right);
        // An asset given by a script, in a material given by a script.
        let mut look = (0, [1.0; 4]);
        for wanted in [
            (Some("Sphere"), Some("Red.amat")),
            (Some("None.json"), None),
        ] {
            loop {
                let own = (0, [1.0; 4]);
                look = painter
                    .worn(&mut renderer, &root, &library, wanted, own)
                    .unwrap();
                if !painter.loading() {
                    break;
                }
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
            if wanted.1.is_some() {
                assert!(look.0 != 0 && look.1 == [1.0, 0.0, 0.0, 1.0], "{look:?}");
                painter.forget(&mut renderer, 0).unwrap();
            }
        }
        assert_eq!(look.0, 0, "a missing model leaves the object as it is");
        let errors = painter.finish(&mut renderer).unwrap();
        assert!(errors[0].contains("None.json"), "{errors:?}");
        // Replaced and new meshes leave nothing behind.
        let mut mesh = mesh;
        draw(&mut painter, &mut renderer, &mesh);
        let used = renderer.geometry_usage();
        for _ in 0..1000 {
            mesh = MeshRef::new(&memory, two("")).unwrap();
            painter
                .draw(&mut renderer, &root, &library, &mesh, (0, [1.0; 4]))
                .unwrap();
            painter.finish(&mut renderer).unwrap();
        }
        assert_eq!(renderer.geometry_usage(), used);
        mesh.free();
        painter.finish(&mut renderer).unwrap();
        // The red sphere stays for others.
        assert_eq!(renderer.geometry_usage(), (0, 1, 0));
        painter.unload(&mut renderer).unwrap();
        assert_eq!(renderer.geometry_usage(), (0, 0, 0));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `cargo test --release -p axiom-game --features render replacing -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn replacing_ten_thousand_triangles() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            return;
        };
        let mut renderer = offscreen(&context);
        // A field of 71 by 71 squares, 10 082 triangles.
        let side = 72i32;
        let mut indices = Vec::new();
        for z in 0..side - 1 {
            for x in 0..side - 1 {
                let at = z * side + x;
                indices.extend([at, at + side, at + 1, at + 1, at + side, at + side + 1]);
            }
        }
        // As a voxel or cut mesh has them: every triangle its own corners.
        let split: Vec<i32> = (0..indices.len() as i32).collect();
        let memory = Memory::default();
        let mut painter = MeshPainter::default();
        let library = Arc::default();
        for (name, shared) in [("shared corners", true), ("own corners", false)] {
            let mesh = MeshRef::new(&memory, MeshData::default()).unwrap();
            let mut parts = [Vec::new(), Vec::new(), Vec::new()];
            for round in 0..200 {
                let grid: Vec<[f32; 3]> = (0..side * side)
                    .map(|at| {
                        let (x, z) = ((at % side) as f32, (at / side) as f32);
                        [x, (x * 0.3 + round as f32).sin(), z]
                    })
                    .collect();
                let corners: Vec<f32> = if shared {
                    grid.concat()
                } else {
                    let corners = indices.iter().map(|at| grid[*at as usize]);
                    corners.collect::<Vec<_>>().concat()
                };
                let source = MeshSource {
                    vertices: &corners,
                    indices: if shared { &indices } else { &split },
                    ..Default::default()
                };
                let start = Instant::now();
                let data = MeshData::new(&source).unwrap();
                parts[0].push(start.elapsed());
                mesh.set(data).unwrap();
                painter
                    .draw(
                        &mut renderer,
                        Path::new("."),
                        &library,
                        &mesh,
                        (0, [1.0; 4]),
                    )
                    .unwrap();
                parts[1].push(start.elapsed());
                renderer.queue().submit([]);
                parts[2].push(start.elapsed());
            }
            let [checked, sent, all] = parts.map(|mut times| {
                times.sort();
                (times[100], times[198])
            });
            println!("{name}: checked {checked:?}, on the card {sent:?}, submitted {all:?} (median, 99%)");
        }
    }
}
