//! Unity's **Mesh Filter**, **Mesh Renderer** and **Skinned Mesh Renderer**
//! for scene objects. An object's mesh is its node's asset (the Mesh
//! Filter); objects with a mesh have a renderer unless it was removed. The
//! renderer settings decide whether the mesh is drawn, whether it casts
//! and receives shadows, and (skinned meshes) how many bones move each
//! vertex and whether it is skinned off screen.
use axiom_core::{Error, Result};
use glam::{Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Renderer entries per scene.
pub const MAX_MESH_COMPONENTS: usize = axiom_scene::MAX_NODES;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowCasting {
    Off,
    #[default]
    On,
    /// Casts its shadow but is not drawn.
    ShadowsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MeshRendererSettings {
    pub enabled: bool,
    pub cast_shadows: ShadowCasting,
    pub receive_shadows: bool,
    /// Drawn over the world, with the camera's angle for that.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub in_front: bool,
}

impl Default for MeshRendererSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            cast_shadows: ShadowCasting::On,
            receive_shadows: true,
            in_front: false,
        }
    }
}

/// Bones per vertex.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinQuality {
    /// As imported (up to four).
    #[default]
    Auto,
    OneBone,
    TwoBones,
    FourBones,
}

impl SkinQuality {
    pub fn bones(self) -> usize {
        match self {
            Self::OneBone => 1,
            Self::TwoBones => 2,
            Self::Auto | Self::FourBones => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkinnedMeshRendererSettings {
    pub enabled: bool,
    pub cast_shadows: ShadowCasting,
    pub receive_shadows: bool,
    pub quality: SkinQuality,
    /// Deform even when the mesh is outside the camera's view.
    pub update_when_offscreen: bool,
    /// See [`MeshRendererSettings::in_front`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub in_front: bool,
}

impl Default for SkinnedMeshRendererSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            cast_shadows: ShadowCasting::On,
            receive_shadows: true,
            quality: SkinQuality::Auto,
            update_when_offscreen: false,
            in_front: false,
        }
    }
}

/// How a renderer draws its mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendererDraw {
    pub cast: bool,
    pub receive: bool,
    /// Only in the shadow map.
    pub shadows_only: bool,
}

impl RendererDraw {
    pub const DEFAULT: Self = Self {
        cast: true,
        receive: true,
        shadows_only: false,
    };

    fn of(enabled: bool, cast: ShadowCasting, receive: bool) -> Option<Self> {
        enabled.then_some(Self {
            cast: cast != ShadowCasting::Off,
            receive,
            shadows_only: cast == ShadowCasting::ShadowsOnly,
        })
    }
}

/// Renderer settings by object. Objects with a mesh and no entry use the
/// default settings; `without_renderer` lists those whose renderer was
/// removed, and `empty_filters` the objects with a Mesh Filter but no mesh.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MeshComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub renderers: BTreeMap<u32, MeshRendererSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub skinned: BTreeMap<u32, SkinnedMeshRendererSettings>,
    /// How much of the shapes of its mesh an object has, where that is not
    /// what the model says.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shapes: BTreeMap<u32, BTreeMap<String, f32>>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub without_renderer: BTreeSet<u32>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub empty_filters: BTreeSet<u32>,
}

impl MeshComponents {
    pub fn is_empty(&self) -> bool {
        self.renderers.is_empty()
            && self.skinned.is_empty()
            && self.shapes.is_empty()
            && self.without_renderer.is_empty()
            && self.empty_filters.is_empty()
    }

    /// Every object with an entry.
    pub fn objects(&self) -> BTreeSet<u32> {
        self.renderers
            .keys()
            .chain(self.skinned.keys())
            .chain(self.shapes.keys())
            .chain(&self.without_renderer)
            .chain(&self.empty_filters)
            .copied()
            .collect()
    }

    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        let objects = self.objects();
        if self.renderers.len() + self.skinned.len() > MAX_MESH_COMPONENTS
            || self.without_renderer.len() + self.empty_filters.len() > MAX_MESH_COMPONENTS
        {
            return Err(Error("too many mesh components".into()));
        }
        let weights = self.shapes.values().flat_map(BTreeMap::values);
        if weights
            .into_iter()
            .any(|w| !w.is_finite() || w.abs() > 10.0)
        {
            return Err(Error("the weight of a shape is from -10 to 10".into()));
        }
        if objects.iter().any(|id| !known(*id)) {
            return Err(Error("mesh component on an unknown object".into()));
        }
        if self
            .renderers
            .keys()
            .any(|id| self.skinned.contains_key(id))
        {
            return Err(Error(
                "an object has a Mesh Renderer or a Skinned Mesh Renderer, not both".into(),
            ));
        }
        if self
            .renderers
            .keys()
            .chain(self.skinned.keys())
            .any(|id| self.without_renderer.contains(id))
        {
            return Err(Error("a removed renderer has no settings".into()));
        }
        Ok(())
    }

    /// How the mesh of `id` is drawn (None: not drawn). `skinned` tells
    /// which renderer its mesh has.
    pub fn draw(&self, id: u32, skinned: bool) -> Option<RendererDraw> {
        if self.without_renderer.contains(&id) {
            return None;
        }
        if skinned {
            let settings = self.skinned.get(&id).copied().unwrap_or_default();
            RendererDraw::of(
                settings.enabled,
                settings.cast_shadows,
                settings.receive_shadows,
            )
        } else {
            let settings = self.renderers.get(&id).copied().unwrap_or_default();
            RendererDraw::of(
                settings.enabled,
                settings.cast_shadows,
                settings.receive_shadows,
            )
        }
    }

    /// Whether the renderer of `id` itself is drawn over the world.
    pub fn in_front(&self, id: u32) -> bool {
        self.renderers.get(&id).is_some_and(|it| it.in_front)
            || self.skinned.get(&id).is_some_and(|it| it.in_front)
    }

    /// The objects that are drawn over the world; those under them are too.
    pub fn fronts(&self) -> impl Iterator<Item = u32> + '_ {
        self.renderers
            .keys()
            .chain(self.skinned.keys())
            .copied()
            .filter(|id| self.in_front(*id))
    }

    /// The Skinned Mesh Renderer settings of `id` (the defaults without an
    /// entry).
    pub fn skin(&self, id: u32) -> SkinnedMeshRendererSettings {
        self.skinned.get(&id).copied().unwrap_or_default()
    }

    /// Keep only objects for which `keep` holds.
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.renderers.retain(|id, _| keep(*id));
        self.skinned.retain(|id, _| keep(*id));
        self.shapes.retain(|id, _| keep(*id));
        self.without_renderer.retain(|id| keep(*id));
        self.empty_filters.retain(|id| keep(*id));
    }

    /// Copy the entries of `from` to `to` (duplicates, prefabs).
    pub fn copy_object(&mut self, from: &Self, source: u32, target: u32) {
        if let Some(settings) = from.renderers.get(&source) {
            self.renderers.insert(target, *settings);
        }
        if let Some(settings) = from.skinned.get(&source) {
            self.skinned.insert(target, *settings);
        }
        if let Some(shapes) = from.shapes.get(&source) {
            self.shapes.insert(target, shapes.clone());
        }
        if from.without_renderer.contains(&source) {
            self.without_renderer.insert(target);
        }
        if from.empty_filters.contains(&source) {
            self.empty_filters.insert(target);
        }
    }

    /// Renumber objects; entries `map` gives no number are dropped.
    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> Self {
        let mut out = Self::default();
        for old in self.objects() {
            if let Some(new) = map(old) {
                out.copy_object(self, old, new);
            }
        }
        out
    }
}

/// Whether a box (`min`..`max` in the space of `world`) may be inside the
/// view of `view_projection`: false only when all corners lie outside one
/// clip plane.
pub fn maybe_visible(view_projection: Mat4, world: Mat4, min: Vec3, max: Vec3) -> bool {
    let matrix = view_projection * world;
    let corners: Vec<Vec4> = (0..8)
        .map(|index| {
            let corner = Vec3::new(
                if index & 1 == 0 { min.x } else { max.x },
                if index & 2 == 0 { min.y } else { max.y },
                if index & 4 == 0 { min.z } else { max.z },
            );
            matrix * corner.extend(1.0)
        })
        .collect();
    if corners.iter().any(|corner| !corner.is_finite()) {
        return true;
    }
    let outside = |test: &dyn Fn(&Vec4) -> bool| corners.iter().all(test);
    !(outside(&|c| c.x < -c.w)
        || outside(&|c| c.x > c.w)
        || outside(&|c| c.y < -c.w)
        || outside(&|c| c.y > c.w)
        || outside(&|c| c.z < 0.0)
        || outside(&|c| c.z > c.w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderers_decide_drawing_and_shadows() {
        let mut meshes = MeshComponents::default();
        assert_eq!(meshes.draw(1, false), Some(RendererDraw::DEFAULT));
        meshes.renderers.insert(
            1,
            MeshRendererSettings {
                cast_shadows: ShadowCasting::ShadowsOnly,
                receive_shadows: false,
                ..Default::default()
            },
        );
        let draw = meshes.draw(1, false).unwrap();
        assert!(draw.shadows_only && draw.cast && !draw.receive);
        meshes.renderers.get_mut(&1).unwrap().enabled = false;
        assert_eq!(meshes.draw(1, false), None);
        meshes.without_renderer.insert(2);
        assert_eq!(meshes.draw(2, true), None);
        meshes.skinned.insert(
            3,
            SkinnedMeshRendererSettings {
                cast_shadows: ShadowCasting::Off,
                quality: SkinQuality::TwoBones,
                ..Default::default()
            },
        );
        assert!(!meshes.draw(3, true).unwrap().cast);
        assert_eq!(meshes.skin(3).quality.bones(), 2);
        assert!(meshes.validate(|id| id < 10).is_ok());
        assert!(meshes.validate(|id| id < 3).is_err(), "unknown object");
        meshes.skinned.insert(1, Default::default());
        assert!(meshes.validate(|_| true).is_err(), "both renderers");
        meshes.skinned.remove(&1);
        meshes.without_renderer.insert(3);
        assert!(meshes.validate(|_| true).is_err(), "removed with settings");
        meshes.without_renderer.remove(&3);
        let copied = meshes.rekey(|id| {
            [(3, 30), (2, 20)]
                .into_iter()
                .find(|(a, _)| *a == id)
                .map(|(_, b)| b)
        });
        assert!(copied.skinned.contains_key(&30) && copied.without_renderer.contains(&20));
        assert!(!copied.renderers.contains_key(&1));
        meshes.retain(|id| id != 3);
        assert!(meshes.skinned.is_empty());
    }

    #[test]
    fn boxes_behind_or_beside_the_camera_are_off_screen() {
        let view_projection = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0)
            * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let unit = (Vec3::splat(-0.5), Vec3::splat(0.5));
        assert!(maybe_visible(
            view_projection,
            Mat4::IDENTITY,
            unit.0,
            unit.1
        ));
        let behind = Mat4::from_translation(Vec3::new(0.0, 0.0, 20.0));
        assert!(!maybe_visible(view_projection, behind, unit.0, unit.1));
        let aside = Mat4::from_translation(Vec3::new(40.0, 0.0, 0.0));
        assert!(!maybe_visible(view_projection, aside, unit.0, unit.1));
    }
}
