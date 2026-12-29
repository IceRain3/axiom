//! Persisted perspective camera components attached to ordinary scene nodes.
use axiom_core::{Error, Result};
use axiom_render::scene3d::Camera3d;
use axiom_scene::Scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a camera draws behind the scene (Unity's Clear Flags).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraClear {
    /// The object's Skybox component, or the default gradient sky.
    #[default]
    Skybox,
    /// The background colour.
    SolidColor,
}

/// Cameras saved before Clear Flags existed keep their dark background.
fn legacy_clear() -> CameraClear {
    CameraClear::SolidColor
}

fn legacy_background() -> [f32; 3] {
    axiom_render::scene3d::DEFAULT_BACKGROUND
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSettings {
    pub fov_degrees: f32,
    #[serde(default = "legacy_clear")]
    pub clear: CameraClear,
    /// Linear colour 0..1 (Solid Color).
    #[serde(default = "legacy_background")]
    pub background: [f32; 3],
    /// Of what is drawn over the world ("In Front" of a renderer); none:
    /// the same as the world's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_fov_degrees: Option<f32>,
    /// Metres between which it sees things.
    #[serde(default = "nearest", skip_serializing_if = "is_nearest")]
    pub near: f32,
    #[serde(default = "farthest", skip_serializing_if = "is_farthest")]
    pub far: f32,
    /// Everything in its true size: metres from the middle to the upper edge
    /// of the picture. None: by the field of view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orthographic: Option<f32>,
}

fn nearest() -> f32 {
    0.1
}

fn is_nearest(near: &f32) -> bool {
    *near == nearest()
}

fn farthest() -> f32 {
    2000.0
}

fn is_farthest(far: &f32) -> bool {
    *far == farthest()
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            fov_degrees: 50.0,
            clear: CameraClear::Skybox,
            background: [0.19, 0.3, 0.47],
            front_fov_degrees: None,
            near: nearest(),
            far: farthest(),
            orthographic: None,
        }
    }
}

impl CameraSettings {
    pub fn validate(&self) -> Result<()> {
        let angles = 1.0..=179.0;
        if !angles.contains(&self.fov_degrees)
            || self
                .front_fov_degrees
                .is_some_and(|fov| !angles.contains(&fov))
            || !self.background.iter().all(|v| (0.0..=1.0).contains(v))
        {
            return Err(Error("invalid camera settings".into()));
        }
        Camera3d::check_lens(self.near, self.far, self.orthographic)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraRig {
    pub components: BTreeMap<u32, CameraSettings>,
    pub main: Option<u32>,
}

impl CameraRig {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty() && self.main.is_none()
    }

    /// Camera looks down local -Z; inherited world transform determines its pose.
    /// Its own Y axis is up on the screen, so a roll tilts the picture.
    pub fn resolve(&self, scene: &Scene, id: u32) -> Result<Camera3d> {
        let settings = self
            .components
            .get(&id)
            .ok_or_else(|| Error("unknown camera".into()))?;
        let matrix = scene.world_matrix(id)?;
        let eye = matrix.w_axis.truncate();
        let direction = -matrix.z_axis.truncate().normalize();
        let camera = Camera3d {
            eye: eye.to_array(),
            target: (eye + direction).to_array(),
            fov_degrees: settings.fov_degrees,
            up: matrix.y_axis.truncate().normalize().to_array(),
            near: settings.near,
            far: settings.far,
            orthographic: settings.orthographic,
        };
        camera.view_projection(1.0)?;
        Ok(camera)
    }

    pub(crate) fn validate(&self, scene: &Scene) -> Result<()> {
        if self
            .main
            .is_some_and(|id| !self.components.contains_key(&id))
        {
            return Err(Error("main camera must reference a camera node".into()));
        }
        for (&id, settings) in &self.components {
            settings.validate()?;
            self.resolve(scene, id)?;
        }
        Ok(())
    }
}
