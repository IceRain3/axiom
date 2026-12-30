//! Draws the meshes made while the game runs: puts what changed in them on
//! the graphics card and gives every part its material. Used by the game's
//! window and by the editor. Material files are read off the frame; until
//! one is there its part has the object's own look.
use crate::dynamic_mesh::{Change, MeshRef, MeshVertex, MeshWatch};
use crate::jobs::Job;
use crate::skinning::{BoneTree, ReadSkin, SkinFiles, SkinNode, SkinnedMesh};
use axiom_assets::surfaces::{is_material_file, MaterialFile, MaterialLibrary, ResolvedSurface};
use axiom_assets::{Asset, MaterialSettings};
use axiom_core::{Error, Result};
use axiom_render::gpu3d::{Renderer3d, Vertex};
use axiom_render::shader::{surface_shader, CustomShader};
use std::collections::HashMap;
use std::path::Path;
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
    /// Its file changed: the look before is used until the new one is there.
    Renewing(Look, Box<Material>),
    /// It was told about; the object's own look is used.
    Broken,
}

/// When the file of a material was written, and its size.
type Written = Option<(std::time::SystemTime, u64)>;

fn written(root: &Path, name: &str) -> Written {
    let found = std::fs::metadata(root.join(name)).ok()?;
    Some((found.modified().ok()?, found.len()))
}

enum Model {
    Loading(Job<ReadModel>),
    Ready(Look, ReadModel),
    Broken,
}

/// A model, and its bones read already.
type ReadModel = (Arc<Asset>, Option<ReadSkin>);

/// Who wears a model or material that a script gave it.
pub struct Wearer<'a> {
    pub node: u32,
    pub model: Option<&'a str>,
    pub material: Option<&'a str>,
    /// Bones a vertex hangs on at most.
    pub bones: usize,
    pub game: &'a crate::Game,
}

/// A model with bones on an object that has it from a script: the object's
/// own copy of the mesh, hung on the bones it finds in the scene.
struct Worn {
    model: String,
    /// None: the bones are not there, and it was told.
    skin: Option<(SkinnedMesh, u32)>,
    /// The tick the vertices are of, where the processor works them out.
    stamp: Option<(u64, u64)>,
    used: bool,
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
    /// The files of materials as they were read ([`Self::follow_files`]).
    files: HashMap<String, Written>,
    /// Assets scripts gave to objects.
    models: HashMap<String, Model>,
    /// Uploaded meshes in the material of another, by both handles.
    dressed: HashMap<(u32, u32), u32>,
    /// By the object that wears it.
    worn: HashMap<u32, Worn>,
    skins: SkinFiles,
    /// The bones of the last object, for the next one of the same character.
    character: crate::skinning::Character,
    /// The hierarchy, while objects of one frame look for their bones.
    tree: Option<BoneTree>,
    errors: Vec<String>,
    /// What the last mesh is drawn with.
    looks: Vec<Look>,
    /// Looks nothing is given any more; the last frame may have them.
    dropping: Vec<u32>,
    /// How often looks that were given out went away.
    pub(crate) forgotten: u64,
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

impl Material {
    /// What the renderer has of it.
    fn handles(&self) -> Vec<u32> {
        match self {
            Self::Ready(look) | Self::Compiling(look) => vec![look.0],
            Self::Renewing(look, next) => {
                let mut handles = next.handles();
                handles.push(look.0);
                handles
            }
            Self::Loading(_) | Self::Broken => Vec::new(),
        }
    }
}

fn start(root: &Path, library: &Arc<MaterialLibrary>, name: &str) -> Material {
    let (root, library, name) = (root.to_owned(), library.clone(), name.to_owned());
    Material::Loading(Job::start(move || load(&root, &library, &name)))
}

/// Bring a material on its way further; returns what went wrong.
fn advance(renderer: &mut Renderer3d, material: &mut Material) -> Option<Error> {
    match material {
        Material::Loading(job) => {
            let loaded = job.take()?;
            match loaded.and_then(|loaded| MeshPainter::ready(renderer, &loaded)) {
                Ok(look) => *material = Material::Compiling(look),
                Err(error) => {
                    *material = Material::Broken;
                    return Some(error);
                }
            }
        }
        Material::Compiling(_) => {}
        _ => return None,
    }
    if let Material::Compiling(look) = material {
        if renderer.shader_ready(look.0) {
            *material = Material::Ready(*look);
        }
    }
    None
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
        wearer: &Wearer<'_>,
        own: Look,
    ) -> Result<Look> {
        let model = wearer
            .model
            .and_then(|path| Some((path, self.model(renderer, root, path)?)));
        let shown = match model {
            Some((path, look)) => {
                let hung = self.hang(renderer, root, path, wearer)?;
                (hung.unwrap_or(look.0), look.1)
            }
            // Its own until the files are read.
            None => own,
        };
        let Some(look) = wearer
            .material
            .and_then(|name| self.material(renderer, root, library, name))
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
        Ok((handle, look.1))
    }

    /// Whether the look of an object with these stays the same from frame to
    /// frame: the files were read, and no bones move the mesh.
    pub(crate) fn settled(&self, model: Option<&str>, material: Option<&str>) -> bool {
        model.is_none_or(|model| match self.models.get(model) {
            Some(Model::Ready(_, (asset, _))) => !asset.material.deforms(),
            Some(Model::Broken) => true,
            _ => false,
        }) && material.is_none_or(|name| {
            let known = self.materials.get(name);
            matches!(known, Some(Material::Ready(_) | Material::Broken))
        })
    }

    /// Whether an object is drawn with a model a script gave it, not with
    /// its own mesh.
    pub fn wears(&self, model: &str) -> bool {
        matches!(self.models.get(model), Some(Model::Ready(..)))
    }

    /// The copy of a model with bones that moves with those of an object;
    /// None for one without, or when they are not there.
    fn hang(
        &mut self,
        renderer: &mut Renderer3d,
        root: &Path,
        path: &str,
        wearer: &Wearer<'_>,
    ) -> Result<Option<u32>> {
        let Some(Model::Ready(look, (asset, _))) = self.models.get(path) else {
            return Ok(None);
        };
        if !asset.material.deforms() {
            return Ok(None);
        }
        let (look, asset, node, game) = (*look, asset.clone(), wearer.node, wearer.game);
        if self.worn.get(&node).is_none_or(|worn| worn.model != path) {
            self.take_off(renderer, node)?;
            let tree = self.tree.get_or_insert_with(|| {
                let nodes = game.hierarchy();
                let nodes: Vec<_> = nodes
                    .map(|(id, parent, name)| SkinNode { id, parent, name })
                    .collect();
                BoneTree::new(&nodes)
            });
            let bound = SkinnedMesh::bind_in(root, tree, node, &asset, &mut self.skins);
            let skin = match bound {
                Ok(Some(mesh)) => {
                    let handle = if renderer.can_skin() {
                        renderer.create_dressed_mesh(look.0, look.0)?
                    } else {
                        // The processor writes vertices of its own.
                        let handle = renderer.upload_asset(&asset)?;
                        let settings = MaterialSettings::from_manifest(&asset.material);
                        renderer.set_material(handle, settings)?;
                        handle
                    };
                    Some((mesh, handle))
                }
                Ok(None) => None,
                Err(error) => {
                    self.errors.push(format!("the model {path}: {error}"));
                    None
                }
            };
            let worn = Worn {
                model: path.to_owned(),
                skin,
                stamp: None,
                used: true,
            };
            self.worn.insert(node, worn);
        }
        let worn = self.worn.get_mut(&node).expect("it was put on");
        worn.used = true;
        let Some((mesh, handle)) = &mut worn.skin else {
            return Ok(None);
        };
        mesh.set_max_influences(wearer.bones);
        let stamp = Some((game.reset_epoch(), game.world().tick()));
        // Bones are on their way between two ticks where the card moves them.
        if renderer.can_skin() || worn.stamp != stamp {
            mesh.set_shapes(game.shapes(node));
            let places = game.places();
            mesh.show_of(&mut self.character, renderer, *handle, |id| {
                places.world(id)
            })?;
            worn.stamp = stamp;
        }
        Ok(Some(*handle))
    }

    /// An object wears its model no more.
    fn take_off(&mut self, renderer: &mut Renderer3d, node: u32) -> Result<()> {
        let Some((_, handle)) = self.worn.remove(&node).and_then(|worn| worn.skin) else {
            return Ok(());
        };
        self.forget(renderer, handle)?;
        renderer.remove_copy(handle)
    }

    fn model(&mut self, renderer: &mut Renderer3d, root: &Path, path: &str) -> Option<Look> {
        let job = match self.models.get(path) {
            Some(Model::Ready(look, _)) => return Some(*look),
            Some(Model::Broken) => return None,
            Some(Model::Loading(job)) => job,
            None => {
                let (root, name) = (root.to_owned(), path.to_owned());
                let job = Job::start(move || {
                    // A simple shape goes by its name: "Sphere".
                    let mut shapes = axiom_assets::builtin::Primitive::ALL.into_iter();
                    if let Some(shape) = shapes.find(|shape| shape.name() == name) {
                        return shape.asset().map(|asset| (Arc::new(asset), None));
                    }
                    let mut store = axiom_assets::AssetStore::default();
                    let id = store.load(&root, Path::new(&name))?;
                    let asset = store.get(id)?;
                    let skin = SkinnedMesh::read(&root, &asset)?;
                    Ok((asset, skin))
                });
                self.models.insert(path.to_owned(), Model::Loading(job));
                return None;
            }
        };
        let ready = job.take()?.and_then(|(asset, skin)| {
            let settings = MaterialSettings::from_manifest(&asset.material);
            let handle = renderer.upload_asset(&asset)?;
            renderer.set_material(handle, settings)?;
            Ok(((handle, settings.tint), (asset, skin)))
        });
        let (model, look) = match ready {
            Ok((look, asset)) => (Model::Ready(look, asset), Some(look)),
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
                self.forgotten += 1;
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

    /// Read materials again whose files changed since: an editor where they
    /// are worked on while the game runs. The old look stays until then.
    pub fn follow_files(&mut self, root: &Path, library: &Arc<MaterialLibrary>) {
        for (name, known) in &mut self.files {
            let now = written(root, name);
            if now.is_none() || now == *known {
                continue;
            }
            *known = now;
            let Some(material) = self.materials.get_mut(name) else {
                continue;
            };
            let next = Box::new(start(root, library, name));
            *material = match std::mem::replace(material, Material::Broken) {
                Material::Ready(look) => Material::Renewing(look, next),
                // One that is half ready is not shown yet.
                Material::Renewing(look, _) => Material::Renewing(look, next),
                Material::Loading(_) | Material::Compiling(_) | Material::Broken => *next,
            };
        }
    }

    /// The look of a material by name, None while there is none.
    fn material(
        &mut self,
        renderer: &mut Renderer3d,
        root: &Path,
        library: &Arc<MaterialLibrary>,
        name: &str,
    ) -> Option<Look> {
        let material = match self.materials.get_mut(name) {
            Some(Material::Ready(look)) => return Some(*look),
            Some(Material::Broken) => return None,
            Some(material) => material,
            None => {
                if is_material_file(name) {
                    self.files.insert(name.to_owned(), written(root, name));
                }
                let material = start(root, library, name);
                self.materials.insert(name.to_owned(), material);
                return None;
            }
        };
        let old = match material {
            Material::Renewing(look, _) => Some(*look),
            _ => None,
        };
        let next = match &mut *material {
            Material::Renewing(_, next) => &mut **next,
            own => own,
        };
        if let Some(error) = advance(renderer, next) {
            self.errors
                .push(format!("the material {name} of a mesh: {error}"));
        }
        let (Some(old), true) = (old, matches!(next, Material::Ready(_) | Material::Broken)) else {
            return match next {
                Material::Ready(look) => Some(*look),
                _ => old,
            };
        };
        let next = std::mem::replace(next, Material::Broken);
        let Material::Ready(look) = next else {
            // What was there before a mistake in the file goes on.
            *material = Material::Ready(old);
            return Some(old);
        };
        *material = Material::Ready(look);
        // Others of this frame are to be drawn with it already.
        self.dropping.push(old.0);
        Some(look)
    }

    /// Take a look out that nothing is to be drawn with any more.
    fn drop_look(&mut self, renderer: &mut Renderer3d, look: u32) -> Result<()> {
        self.forgotten += 1;
        for drawn in self.meshes.values_mut() {
            let old = drawn.parts.extract_if(|(_, own), _| *own == look);
            for (_, handle) in old {
                renderer.remove_mesh_part(handle)?;
            }
        }
        self.forget(renderer, look)?;
        renderer.unload_asset(look)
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
        self.character.forget();
        for look in std::mem::take(&mut self.dropping) {
            self.drop_look(renderer, look)?;
        }
        self.errors.extend(renderer.take_shader_errors());
        let gone = self.meshes.iter().filter(|(_, drawn)| drawn.watch.gone());
        let gone: Vec<u64> = gone.map(|(id, _)| *id).collect();
        for id in gone {
            if let Some(drawn) = self.meshes.remove(&id) {
                drawn.unload(renderer)?;
            }
        }
        // Those that were not drawn in the last frame.
        self.tree = None;
        let mut off = Vec::new();
        for (node, worn) in &mut self.worn {
            if !std::mem::replace(&mut worn.used, false) {
                off.push(*node);
            }
        }
        for node in off {
            self.take_off(renderer, node)?;
        }
        Ok(std::mem::take(&mut self.errors))
    }

    /// Give everything back to a renderer that goes on (another game).
    pub fn unload(&mut self, renderer: &mut Renderer3d) -> Result<()> {
        self.forgotten += 1;
        for (_, drawn) in self.meshes.drain() {
            drawn.unload(renderer)?;
        }
        let worn: Vec<u32> = self.worn.keys().copied().collect();
        for node in worn {
            self.take_off(renderer, node)?;
        }
        for (_, handle) in self.dressed.drain() {
            renderer.remove_mesh_part(handle)?;
        }
        for (_, model) in self.models.drain() {
            if let Model::Ready((handle, _), _) = model {
                renderer.unload_asset(handle)?;
            }
        }
        self.files.clear();
        for look in self.dropping.drain(..) {
            renderer.unload_asset(look)?;
        }
        for (_, material) in self.materials.drain() {
            for handle in material.handles() {
                renderer.unload_asset(handle)?;
            }
        }
        Ok(())
    }

    /// Whether files are still being read.
    pub fn loading(&self) -> bool {
        self.materials
            .values()
            .any(|material| !matches!(material, Material::Ready(_) | Material::Broken))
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
                                    glow: [0.0; 4],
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

    /// The file of a material a script gave is written while it is worn: the
    /// object changes, without a moment of another look.
    #[test]
    fn a_changed_material_file_is_seen_at_once() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-renew-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let paint = |tint: [f32; 4], more: usize| {
            let file = MaterialFile::new(axiom_assets::surfaces::SurfaceMaterial {
                shader: axiom_assets::surfaces::SurfaceShader::Unlit,
                tint,
                ..Default::default()
            });
            let mut text = serde_json::to_vec(&file).unwrap();
            // Another size: the time of the file may be the same.
            text.extend(vec![b' '; more]);
            std::fs::write(root.join("A.amat"), text).unwrap();
        };
        paint([1.0, 0.0, 0.0, 1.0], 0);
        let mut renderer = offscreen(&context);
        renderer.set_background([0.0, 0.0, 1.0]).unwrap();
        let mut painter = MeshPainter::default();
        let library = Arc::default();
        let mesh = MeshRef::new(&Memory::default(), two("A.amat")).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 4.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let mut target = None;
        // Several objects wear it: the first has the old look when the new
        // one comes in the middle of a frame.
        let others = [(); 3].map(|()| MeshRef::new(&Memory::default(), two("A.amat")).unwrap());
        let mut see = |painter: &mut MeshPainter, renderer: &mut Renderer3d| {
            painter.finish(renderer).unwrap();
            let mut looks = Vec::new();
            for (at, mesh) in others.iter().chain([&mesh]).enumerate() {
                if at == 1 {
                    painter.follow_files(&root, &library);
                    for material in painter.materials.values() {
                        if let Material::Renewing(_, next) = material {
                            if let Material::Loading(job) = &**next {
                                job.settle();
                            }
                        }
                    }
                }
                let own = painter.draw(renderer, &root, &library, mesh, (0, [1.0; 4]));
                looks.extend_from_slice(own.unwrap());
            }
            let list: Vec<(u32, [Instance3d; 1])> = looks
                .iter()
                .map(|(handle, tint)| {
                    let one = Instance3d {
                        model: glam::Mat4::IDENTITY.to_cols_array_2d(),
                        color: [tint[0], tint[1], tint[2], 1.0],
                        values: [0.0; 4],
                        glow: [0.0; 4],
                    };
                    (*handle, [one])
                })
                .collect();
            let mut list: Vec<_> = list.iter().map(|(at, one)| (*at, &one[..])).collect();
            list.sort_by_key(|(at, _)| *at);
            renderer
                .render_to(&mut target, [64, 64], &list, &camera)
                .unwrap();
            halves(&context, target.as_ref().unwrap())[1]
        };
        let mut until = |painter: &mut MeshPainter, wanted: [u8; 3], before: Option<[u8; 3]>| {
            let begun = Instant::now();
            loop {
                let seen = see(painter, &mut renderer);
                if seen == wanted {
                    break;
                }
                if let Some(before) = before {
                    assert_eq!(seen, before, "the old look stays until then");
                }
                assert!(begun.elapsed() < Duration::from_secs(20), "{seen:?}");
            }
            painter.finish(&mut renderer).unwrap()
        };
        until(&mut painter, [255, 0, 0], None);
        paint([0.0, 1.0, 0.0, 1.0], 1);
        assert!(until(&mut painter, [0, 255, 0], Some([255, 0, 0])).is_empty());
        // A mistake in the file is told; what was there goes on.
        std::fs::write(root.join("A.amat"), "{").unwrap();
        painter.follow_files(&root, &library);
        let begun = Instant::now();
        let mut told = Vec::new();
        while told.is_empty() && begun.elapsed() < Duration::from_secs(20) {
            told = until(&mut painter, [0, 255, 0], None);
        }
        assert!(told[0].contains("A.amat"), "{told:?}");
        paint([1.0, 1.0, 0.0, 1.0], 2);
        until(&mut painter, [255, 255, 0], Some([0, 255, 0]));
        std::fs::remove_dir_all(&root).unwrap();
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
                            glow: [0.0; 4],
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
        let same = |a: &[u8; 3], b: &[u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 3);
        assert!(left[1] > 20 && same(&left, &right), "{left:?} {right:?}");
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
        assert!(same(&left, &right), "{left:?} {right:?}");
        // An asset given by a script, in a material given by a script.
        let mut look = (0, [1.0; 4]);
        let game = figures(1);
        for wanted in [
            (Some("Sphere"), Some("Red.amat")),
            (Some("None.json"), None),
        ] {
            loop {
                let own = (0, [1.0; 4]);
                look = painter
                    .worn(
                        &mut renderer,
                        &root,
                        &library,
                        &Wearer {
                            material: wanted.1,
                            ..wearer(&game, 4, wanted.0)
                        },
                        own,
                    )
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

    /// A bar from the hips up over the arm, made with its origin `aside`, of
    /// so many rings.
    fn bar(root: &Path, name: &str, rings: usize, width: f32, aside: f32) {
        use std::fmt::Write;
        let (mut text, mut influences) = (String::new(), Vec::new());
        for ring in 0..=rings {
            let y = ring as f32 / rings as f32 * 2.0;
            for x in [-width, width] {
                writeln!(text, "v {} {y} 0\nvn 0 0 1\nvt 0 0", x + aside).unwrap();
            }
        }
        for ring in 0..rings {
            let at = ring * 2 + 1;
            for [a, b, c] in [[at, at + 1, at + 3], [at, at + 3, at + 2]] {
                writeln!(text, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").unwrap();
            }
        }
        std::fs::write(root.join(format!("{name}.obj")), &text).unwrap();
        let mesh = axiom_assets::decode_mesh(text.as_bytes()).unwrap();
        for vertex in &mesh.vertices {
            let arm = u16::from(vertex.position[1] > 1.0);
            influences.push(
                serde_json::json!({"joints": [arm, 0, 0, 0], "weights": [1.0, 0.0, 0.0, 0.0]}),
            );
        }
        let bind = |y: f32| glam::Mat4::from_translation(glam::Vec3::new(-aside, -y, 0.0));
        let skin = serde_json::json!({
            "version": 1, "joints": ["Hips", "Hips/Arm"],
            "inverse_binds": [bind(0.0).to_cols_array(), bind(1.0).to_cols_array()],
            "influences": influences,
        });
        std::fs::write(root.join(format!("{name}.askin")), skin.to_string()).unwrap();
        let manifest = serde_json::json!({
            "mesh": format!("{name}.obj"), "texture": "white.ppm",
            "tint": [1, 1, 1, 1], "skin": format!("{name}.askin"),
        });
        std::fs::write(root.join(format!("{name}.json")), manifest.to_string()).unwrap();
    }

    fn bars(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(root.join("white.ppm"), "P3 1 1 255 255 255 255").unwrap();
        bar(root, "thin", 4, 0.2, 0.0);
        bar(root, "wide", 9, 0.5, 3.0);
        let lost = std::fs::read_to_string(root.join("thin.askin")).unwrap();
        std::fs::write(
            root.join("lost.askin"),
            lost.replace("Hips/Arm", "Hips/Tail"),
        )
        .unwrap();
        let manifest = std::fs::read_to_string(root.join("thin.json")).unwrap();
        let manifest = manifest.replace("thin.askin", "lost.askin");
        std::fs::write(root.join("lost.json"), manifest).unwrap();
    }

    /// `count` figures whose arm a clip bends without end.
    fn figures(count: u32) -> crate::Game {
        use axiom_animation::model::{Channel, ModelClip, Property};
        let mut nodes = Vec::new();
        for figure in 0..count {
            let first = figure * 4 + 1;
            for (at, name, parent, y) in [
                (0, "Figure", None, 0.0),
                (1, "Hips", Some(first), 0.0),
                (2, "Arm", Some(first + 1), 1.0),
                (3, "Body", Some(first), 0.0),
            ] {
                nodes.push(axiom_scene::Node {
                    id: first + at,
                    name: name.into(),
                    parent,
                    transform: axiom_scene::Transform {
                        translation: [0.0, y, 0.0],
                        ..Default::default()
                    },
                    asset: (at == 3).then(|| "thin.json".to_owned()),
                });
            }
        }
        let scene = axiom_scene::Scene::new(axiom_scene::Document { version: 1, nodes }).unwrap();
        let turn = |angle| glam::Quat::from_rotation_z(angle).to_array();
        let clip = Arc::new(ModelClip {
            version: 1,
            name: "Bend".into(),
            duration: 1.0,
            channels: vec![Channel {
                path: "Hips/Arm".into(),
                property: Property::Rotation,
                interpolation: Default::default(),
                times: vec![0.0, 1.0],
                values: vec![turn(0.0), turn(1.5)],
            }],
            skeleton: Vec::new(),
            avatar: None,
            ..Default::default()
        });
        let settings = crate::animators::AnimatorSettings {
            clips: vec!["Bend.aanim".into()],
            ..Default::default()
        };
        let animators = (0..count)
            .map(|at| (at * 4 + 1, settings.clone()))
            .collect();
        crate::script_tests::game_with(&scene, vec![], &[], |setup| {
            setup.set_animators(
                &animators,
                &[("Bend.aanim".to_owned(), clip.clone())].into(),
            )
        })
    }

    fn wearer<'a>(game: &'a crate::Game, node: u32, model: Option<&'a str>) -> Wearer<'a> {
        Wearer {
            node,
            model,
            material: None,
            bones: 4,
            game,
        }
    }

    /// A figure gets another body from a script in the middle of a clip, and
    /// its own again: each moves with the bones it was made for.
    #[test]
    fn a_model_from_a_script_moves_with_the_bones() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-worn-{}", std::process::id()));
        bars(&root);
        let mut renderer = offscreen(&context);
        let mut painter = MeshPainter::default();
        let library = Arc::new(MaterialLibrary::default());
        let mut game = figures(1);
        let camera = Camera3d {
            eye: [0.0, 1.0, 5.0],
            target: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        let draw = |renderer: &mut Renderer3d, handle: u32| {
            let instance = Instance3d {
                model: glam::Mat4::IDENTITY.to_cols_array_2d(),
                color: [1.0; 4],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            let mut target = None;
            renderer
                .render_to(&mut target, [64, 64], &[(handle, &[instance])], &camera)
                .unwrap();
            context.read_pixels(target.unwrap().texture())
        };
        // How it has to look: worked out by the processor.
        let wanted = |renderer: &mut Renderer3d, game: &crate::Game, name: &str| {
            let mut store = axiom_assets::AssetStore::default();
            let id = store
                .load(&root, Path::new(&format!("{name}.json")))
                .unwrap();
            let asset = store.get(id).unwrap();
            let nodes: Vec<_> = game
                .hierarchy()
                .map(|(id, parent, name)| SkinNode { id, parent, name })
                .collect();
            let mut files = SkinFiles::default();
            let mut mesh = SkinnedMesh::bind(&root, &nodes, 4, &asset, &mut files)
                .unwrap()
                .unwrap();
            mesh.deform(|id| game.node_world(id));
            let handle = renderer.upload_asset(&asset).unwrap();
            renderer
                .update_mesh_vertices(handle, mesh.vertices())
                .unwrap();
            draw(renderer, handle)
        };
        let mut store = axiom_assets::AssetStore::default();
        let id = store.load(&root, Path::new("thin.json")).unwrap();
        let first = store.get(id).unwrap();
        let own = (renderer.upload_asset(&first).unwrap(), [1.0; 4]);
        let mut seen = Vec::new();
        for (at, name) in ["wide", "thin", "wide"].into_iter().enumerate() {
            crate::script_tests::steps(&mut game, 12);
            let path = format!("{name}.json");
            let clip = |game: &crate::Game| game.animator_status(1).unwrap().time;
            let time = clip(&game);
            // Until the file is read the object has its own mesh.
            let since = Instant::now();
            let handle = loop {
                painter.finish(&mut renderer).unwrap();
                let wearer = wearer(&game, 4, Some(&path));
                let (handle, _) = painter
                    .worn(&mut renderer, &root, &library, &wearer, own)
                    .unwrap();
                if handle != own.0 {
                    break handle;
                }
                assert!(at < 2 && since.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(1));
            };
            let picture = draw(&mut renderer, handle);
            let wanted = wanted(&mut renderer, &game, name);
            let apart = picture
                .iter()
                .zip(&wanted)
                .filter(|(a, b)| a.abs_diff(**b) > 3);
            assert!(apart.count() < 40, "{name}");
            assert!(!seen.contains(&picture), "{name} moves");
            seen.push(picture);
            assert_eq!(clip(&game), time, "the clip goes on");
        }
        // Its own again, and nothing of the others is left behind.
        painter.finish(&mut renderer).unwrap();
        assert_eq!(painter.worn.len(), 1);
        painter.finish(&mut renderer).unwrap();
        assert!(painter.worn.is_empty());
        // No such bone: told once, with the file and the bone.
        let mut told = Vec::new();
        for _ in 0..400 {
            told.extend(painter.finish(&mut renderer).unwrap());
            let wearer = wearer(&game, 4, Some("lost.json"));
            painter
                .worn(&mut renderer, &root, &library, &wearer, own)
                .unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains("lost.askin") && told[0].contains("Hips/Tail"),
            "{told:?}"
        );
        painter.unload(&mut renderer).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A figure with bones and a material from a script looks as one that
    /// has that material by itself: whatever is ready first, also when it was
    /// out of sight before, and when the material changes on the way.
    #[test]
    fn another_material_moves_with_the_bones() {
        use axiom_assets::surfaces::SurfaceMaterial;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-dressed-{}", std::process::id()));
        bars(&root);
        let of = |tint: [f32; 4]| SurfaceMaterial {
            tint,
            ..Default::default()
        };
        let mut library = MaterialLibrary::default();
        let (red, blue) = ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        library.materials.insert("Red".into(), of(red));
        library.materials.insert("Blue".into(), of(blue));
        let library = Arc::new(library);
        let mut game = figures(1);
        crate::script_tests::steps(&mut game, 40);
        let mut store = axiom_assets::AssetStore::default();
        let load = |store: &mut axiom_assets::AssetStore, name: &str| {
            let id = store.load(&root, Path::new(name)).unwrap();
            store.get(id).unwrap()
        };
        let thin = load(&mut store, "thin.json");
        let nodes: Vec<_> = game
            .hierarchy()
            .map(|(id, parent, name)| SkinNode { id, parent, name })
            .collect();
        let bind = || {
            let mut files = SkinFiles::default();
            let mesh = SkinnedMesh::bind(&root, &nodes, 4, &thin, &mut files);
            mesh.unwrap().unwrap()
        };
        let camera = Camera3d {
            eye: [0.0, 1.0, 5.0],
            target: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        // Only shapes and colours, wherever the figure stands.
        let draw = |renderer: &mut Renderer3d, (handle, tint): Look| {
            let instance = Instance3d {
                model: glam::Mat4::IDENTITY.to_cols_array_2d(),
                color: tint,
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            let mut target = None;
            renderer
                .render_to(&mut target, [64, 64], &[(handle, &[instance])], &camera)
                .unwrap();
            context.read_pixels(target.unwrap().texture())
        };
        // The material on a mesh whose vertices are where the bones put them.
        let wanted = |renderer: &mut Renderer3d, name: &str, tint: [f32; 4]| {
            let mut store = axiom_assets::AssetStore::default();
            let asset = load(&mut store, name);
            let mut files = SkinFiles::default();
            let mesh = SkinnedMesh::bind(&root, &nodes, 4, &asset, &mut files);
            let mut mesh = mesh.unwrap().unwrap();
            mesh.deform(|id| game.node_world(id));
            let look = of(tint).resolve(&root, &asset).unwrap().asset;
            let handle = renderer.upload_asset(&look).unwrap();
            renderer.set_material(handle, of(tint).settings()).unwrap();
            renderer
                .update_mesh_vertices(handle, mesh.vertices())
                .unwrap();
            draw(renderer, (handle, tint))
        };
        let alike = |a: &[u8], b: &[u8], what: &str| {
            let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
            let apart = pixels.filter(|(a, b)| (0..3).any(|at| a[at].abs_diff(b[at]) > 60));
            let apart = apart.count();
            assert!(apart < 10, "{what}: {apart} pixels");
        };
        let wearer = |model: Option<&'static str>, material: &'static str| Wearer {
            node: 4,
            model,
            material: Some(material),
            bones: 4,
            game: &game,
        };
        // Its own mesh; the bones before the material, or long after it.
        for late in [false, true] {
            let mut renderer = offscreen(&context);
            let mut painter = MeshPainter::default();
            let own = (renderer.upload_asset(&thin).unwrap(), [1.0; 4]);
            let mut mesh = bind();
            let mut pose = |renderer: &mut Renderer3d| {
                mesh.show(renderer, own.0, |id| game.node_world(id))
                    .unwrap()
            };
            if !late {
                pose(&mut renderer);
            }
            let dress = |painter: &mut MeshPainter, renderer: &mut Renderer3d, name| {
                let since = Instant::now();
                loop {
                    painter.finish(renderer).unwrap();
                    let wearer = wearer(None, name);
                    let look = painter.worn(renderer, &root, &library, &wearer, own);
                    let look = look.unwrap();
                    if painter.settled(None, Some(name)) {
                        return look;
                    }
                    assert!(since.elapsed() < Duration::from_secs(20));
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            let look = dress(&mut painter, &mut renderer, "Red");
            // Settled: from here on nobody asks for the look again.
            draw(&mut renderer, look);
            pose(&mut renderer);
            let picture = draw(&mut renderer, look);
            alike(&picture, &wanted(&mut renderer, "thin.json", red), "red");
            let look = dress(&mut painter, &mut renderer, "Blue");
            let picture = draw(&mut renderer, look);
            alike(&picture, &wanted(&mut renderer, "thin.json", blue), "blue");
        }
        // Model and material from a script, one of them there before the other.
        for first in [None, Some("model"), Some("material")] {
            let mut renderer = offscreen(&context);
            let mut painter = MeshPainter::default();
            let own = (renderer.upload_asset(&thin).unwrap(), [1.0; 4]);
            let since = Instant::now();
            let asked = |painter: &mut MeshPainter, renderer: &mut Renderer3d, model, material| {
                painter.finish(renderer).unwrap();
                let wearer = Wearer {
                    model,
                    material,
                    ..wearer(None, "Red")
                };
                let look = painter.worn(renderer, &root, &library, &wearer, own);
                assert!(since.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(1));
                look.unwrap()
            };
            let (model, material) = (Some("wide.json"), Some("Red"));
            let ready = |painter: &MeshPainter, model: Option<&str>, material: Option<&str>| {
                model.is_none_or(|model| painter.wears(model)) && painter.settled(None, material)
            };
            let before = match first {
                Some("model") => (model, None),
                Some(_) => (None, material),
                None => (None, None),
            };
            while !ready(&painter, before.0, before.1) {
                asked(&mut painter, &mut renderer, before.0, before.1);
            }
            while !ready(&painter, model, material) {
                asked(&mut painter, &mut renderer, model, material);
            }
            let look = asked(&mut painter, &mut renderer, model, material);
            let picture = draw(&mut renderer, look);
            let wanted = wanted(&mut renderer, "wide.json", red);
            alike(&picture, &wanted, first.unwrap_or("together"));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
