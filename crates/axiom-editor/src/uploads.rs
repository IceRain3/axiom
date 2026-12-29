//! What the Scene View has on the graphics card. After an edit only the
//! meshes, textures and materials that changed are read and uploaded again;
//! everything else keeps its handle.
use crate::viewport::Bounds;
use axiom_assets::cache::Stamps;
use axiom_assets::surfaces::{resource_path, ResolvedSurface, SurfaceMaterial};
use axiom_assets::{Asset, MaterialSettings};
use axiom_core::{Error, Result};
use axiom_render::gpu3d::Renderer3d;
use axiom_render::shader::CustomShader;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// The part of the renderer that holds meshes.
pub(crate) trait Card {
    fn upload(&mut self, asset: &Asset) -> Result<u32>;
    fn upload_surface(&mut self, surface: &ResolvedSurface) -> Result<u32>;
    fn set_shader(&mut self, handle: u32, shader: &CustomShader) -> Result<()>;
    fn set_material(&mut self, handle: u32, settings: MaterialSettings) -> Result<()>;
    fn unload(&mut self, handle: u32);
}

impl Card for Renderer3d {
    fn upload(&mut self, asset: &Asset) -> Result<u32> {
        self.upload_asset(asset)
    }
    fn upload_surface(&mut self, surface: &ResolvedSurface) -> Result<u32> {
        Renderer3d::upload_surface(self, surface)
    }
    fn set_shader(&mut self, handle: u32, shader: &CustomShader) -> Result<()> {
        pollster::block_on(self.set_surface_shader(handle, shader))
    }
    fn set_material(&mut self, handle: u32, settings: MaterialSettings) -> Result<()> {
        Renderer3d::set_material(self, handle, settings)
    }
    fn unload(&mut self, handle: u32) {
        let _ = self.unload_asset(handle);
    }
}

/// How a mesh looks: its own settings, or a material assigned to it.
#[derive(Clone, Copy)]
pub(crate) enum Look<'a> {
    Own(Option<MaterialSettings>),
    Material(&'a SurfaceMaterial),
}

impl Look<'_> {
    fn lacks_files(&self, root: &Path) -> bool {
        match self {
            Self::Own(_) => false,
            Self::Material(material) => {
                material.load_textures(root).is_err()
                    || axiom_render::shader::surface_shader(root, material).is_err()
            }
        }
    }
}

struct Upload {
    handle: u32,
    asset: Arc<Asset>,
    bounds: Bounds,
    /// The assigned material and its textures and shader as uploaded.
    material: Option<(SurfaceMaterial, Stamps)>,
    used: bool,
}

/// An uploaded mesh: its handle, tint and box.
pub(crate) type Uploaded = (u32, [f32; 4], Bounds);

/// Uploads by slot: a mesh, a mesh with a material, or an object's own copy.
#[derive(Default)]
pub(crate) struct Uploads {
    slots: BTreeMap<String, Upload>,
    /// What is wrong with materials that lost a picture or a shader: what
    /// wears them has their numbers alone.
    pub lost: Vec<String>,
}

/// Whether two materials differ only in numbers (colour, roughness, …) that
/// are set without a new upload.
fn same_files(a: &SurfaceMaterial, b: &SurfaceMaterial) -> bool {
    a.shader == b.shader
        && a.custom_shader == b.custom_shader
        && a.albedo == b.albedo
        && a.normal == b.normal
        && a.metallic_map == b.metallic_map
        && a.roughness_map == b.roughness_map
        && a.emissive_map == b.emissive_map
        && a.occlusion_map == b.occlusion_map
}

impl Uploads {
    /// Start a pass over everything the scene shows.
    pub fn begin(&mut self) {
        self.lost.clear();
        for upload in self.slots.values_mut() {
            upload.used = false;
        }
    }

    /// Unload what the pass since `begin` did not ask for.
    pub fn finish(&mut self, card: &mut impl Card) {
        self.slots.retain(|_, upload| {
            if !upload.used {
                card.unload(upload.handle);
            }
            upload.used
        });
    }

    /// The slot must be uploaded anew (its vertices or picture on the card
    /// are no longer the asset's).
    pub fn forget(&mut self, card: &mut impl Card, slot: &str) {
        if let Some(upload) = self.slots.remove(slot) {
            card.unload(upload.handle);
        }
    }

    pub fn clear(&mut self, card: &mut impl Card) {
        for upload in std::mem::take(&mut self.slots).into_values() {
            card.unload(upload.handle);
        }
    }

    /// `asset` in `slot` with a look. The flag tells whether it was
    /// uploaded now (true) or still was there.
    pub fn get(
        &mut self,
        card: &mut impl Card,
        root: &Path,
        slot: &str,
        asset: &Arc<Asset>,
        look: Look<'_>,
    ) -> Result<(Uploaded, bool)> {
        let kept = self
            .slots
            .get(slot)
            .is_some_and(|upload| Arc::ptr_eq(&upload.asset, asset) && upload.wears(look));
        if !kept {
            self.forget(card, slot);
            let upload = match Upload::new(card, root, asset, look) {
                Ok(upload) => upload,
                Err(error) if look.lacks_files(root) => {
                    self.lost.push(error.0);
                    Upload::bare(card, root, asset, look)?
                }
                // Room for a scene full of other meshes.
                Err(_) if self.slots.values().any(|upload| !upload.used) => {
                    self.finish(card);
                    Upload::new(card, root, asset, look)?
                }
                Err(error) => return Err(error),
            };
            self.slots.insert(slot.to_owned(), upload);
        }
        let upload = self
            .slots
            .get_mut(slot)
            .ok_or_else(|| Error("mesh not uploaded".into()))?;
        upload.used = true;
        let settings = match look {
            Look::Own(settings) => {
                settings.unwrap_or_else(|| MaterialSettings::from_manifest(&asset.material))
            }
            Look::Material(material) => {
                if let Some((worn, _)) = &mut upload.material {
                    if worn != material {
                        worn.clone_from(material);
                    }
                }
                material.settings()
            }
        };
        card.set_material(upload.handle, settings)?;
        Ok(((upload.handle, settings.tint, upload.bounds), !kept))
    }
}

impl Upload {
    fn new(card: &mut impl Card, root: &Path, asset: &Arc<Asset>, look: Look<'_>) -> Result<Self> {
        let bounds =
            Bounds::from_positions(asset.mesh.vertices.iter().map(|vertex| vertex.position))
                .ok_or_else(|| Error("invalid scene mesh bounds".into()))?;
        let (handle, material) = match look {
            Look::Own(_) => (card.upload(asset)?, None),
            Look::Material(material) => {
                let files = material
                    .dependencies()
                    .map(|path| resource_path(root, path))
                    .collect::<Result<Vec<_>>>()?;
                let stamps = Stamps::take(files);
                let surface = material.resolve(root, asset)?;
                let shader = axiom_render::shader::surface_shader(root, material)?;
                let handle = card.upload_surface(&surface)?;
                if let Some(shader) = shader {
                    if let Err(error) = card.set_shader(handle, &shader) {
                        card.unload(handle);
                        return Err(error);
                    }
                }
                (handle, Some((material.clone(), stamps)))
            }
        };
        Ok(Self {
            handle,
            asset: asset.clone(),
            bounds,
            material,
            used: true,
        })
    }

    /// With the numbers of a material that lost its files, until they are
    /// back.
    fn bare(card: &mut impl Card, root: &Path, asset: &Arc<Asset>, look: Look<'_>) -> Result<Self> {
        let Look::Material(material) = look else {
            return Self::new(card, root, asset, look);
        };
        let numbers = SurfaceMaterial {
            custom_shader: None,
            albedo: None,
            normal: None,
            metallic_map: None,
            roughness_map: None,
            emissive_map: None,
            occlusion_map: None,
            ..material.clone()
        };
        let mut upload = Self::new(card, root, asset, Look::Material(&numbers))?;
        let files = material.dependencies().map(|path| root.join(path));
        let stamps = Stamps::take(files.collect());
        upload.material = Some((material.clone(), stamps));
        Ok(upload)
    }

    /// Whether it can take this look without a new upload.
    fn wears(&self, look: Look<'_>) -> bool {
        match (&self.material, look) {
            (None, Look::Own(_)) => true,
            (Some((worn, stamps)), Look::Material(material)) => {
                same_files(worn, material) && stamps.current()
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_assets::cache::AssetCache;

    /// Counts what would go to the graphics card.
    #[derive(Default)]
    struct Fake {
        next: u32,
        live: BTreeMap<u32, MaterialSettings>,
        uploads: usize,
        room: Option<usize>,
    }

    impl Fake {
        fn add(&mut self) -> Result<u32> {
            if self.room.is_some_and(|room| self.live.len() >= room) {
                return Err(Error("full".into()));
            }
            self.next += 1;
            self.uploads += 1;
            self.live.insert(self.next, MaterialSettings::default());
            Ok(self.next)
        }
    }

    impl Card for Fake {
        fn upload(&mut self, _: &Asset) -> Result<u32> {
            self.add()
        }
        fn upload_surface(&mut self, _: &ResolvedSurface) -> Result<u32> {
            self.add()
        }
        fn set_shader(&mut self, _: u32, _: &CustomShader) -> Result<()> {
            Ok(())
        }
        fn set_material(&mut self, handle: u32, settings: MaterialSettings) -> Result<()> {
            *self.live.get_mut(&handle).expect("a live handle") = settings;
            Ok(())
        }
        fn unload(&mut self, handle: u32) {
            self.live.remove(&handle).expect("a live handle");
        }
    }

    fn sphere(assets: &mut AssetCache, root: &Path) -> Arc<Asset> {
        assets.asset(root, "__axiom_builtin__/sphere.json").unwrap()
    }

    #[test]
    fn only_what_changed_is_uploaded_again() {
        let root = std::env::temp_dir().join(format!("axiom-uploads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("skin.ppm"), b"P6\n1 1\n255\n\xff\xff\xff").unwrap();
        let mut card = Fake::default();
        let mut uploads = Uploads::default();
        let mut assets = AssetCache::default();
        let mut blue = SurfaceMaterial {
            tint: [0.0, 0.0, 1.0, 1.0],
            albedo: Some("skin.ppm".into()),
            ..Default::default()
        };
        let mut pass = |card: &mut Fake, material: Option<&SurfaceMaterial>| {
            assets.begin();
            uploads.begin();
            let asset = sphere(&mut assets, &root);
            let own = uploads.get(card, &root, "own", &asset, Look::Own(None));
            let worn = material
                .map(|material| uploads.get(card, &root, "worn", &asset, Look::Material(material)));
            uploads.finish(card);
            assets.finish();
            (own.unwrap(), worn.transpose().unwrap())
        };
        let (own, worn) = pass(&mut card, Some(&blue));
        let ((handle, tint, _), new) = worn.unwrap();
        assert!(own.1 && new && tint == blue.tint);
        assert_eq!(card.uploads, 2);
        // Nothing changed; then only a number did.
        assert!(!pass(&mut card, Some(&blue)).1.unwrap().1);
        blue.tint = [1.0, 0.0, 0.0, 1.0];
        let ((same, tint, _), new) = pass(&mut card, Some(&blue)).1.unwrap();
        assert!(!new && same == handle && tint == blue.tint);
        assert_eq!(card.live[&handle], blue.settings());
        assert_eq!(card.uploads, 2);
        // The picture changed on disk, then the material names none.
        std::fs::write(
            root.join("skin.ppm"),
            b"P6\n2 1\n255\n\xff\xff\xff\x00\x00\x00",
        )
        .unwrap();
        assert!(pass(&mut card, Some(&blue)).1.unwrap().1);
        blue.albedo = None;
        assert!(pass(&mut card, Some(&blue)).1.unwrap().1);
        assert_eq!(card.uploads, 4);
        assert_eq!(card.live.len(), 2, "replaced uploads are freed");
        // The object with the material is gone.
        assert!(!pass(&mut card, None).0 .1);
        assert_eq!(card.live.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_full_card_frees_what_the_scene_no_longer_shows() {
        let root = std::env::temp_dir();
        let mut card = Fake {
            room: Some(2),
            ..Default::default()
        };
        let mut uploads = Uploads::default();
        let asset = sphere(&mut AssetCache::default(), &root);
        let mut show = |card: &mut Fake, slots: &[&str]| {
            uploads.begin();
            let result = slots.iter().try_for_each(|slot| {
                uploads
                    .get(card, &root, slot, &asset, Look::Own(None))
                    .map(|_| ())
            });
            uploads.finish(card);
            result
        };
        show(&mut card, &["a", "b"]).unwrap();
        show(&mut card, &["c", "d"]).unwrap();
        assert_eq!(card.live.len(), 2);
        assert!(show(&mut card, &["c", "d", "e"]).is_err());
    }
}
