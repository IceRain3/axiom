//! Bounded native linear-blend skinning in common mesh/skeleton model space.
use crate::{Clip, RuntimePose};
use axiom_assets::{Mesh, Vertex, MAX_VERTICES};
use axiom_core::{Error, Result};
use axiom_scene::Scene;
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_JOINTS: usize = 256;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Influence {
    /// Indices into SkinDefinition::joints, not authored node IDs.
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkinDefinition {
    pub joints: Vec<u32>,
    pub influences: Vec<Influence>,
}

struct Joint {
    node: u32,
    inverse_bind: Mat4,
    matrix: Mat4,
    normal: Mat4,
}

/// Fixed-topology animated mesh with four joint influences per vertex.
/// All CPU buffers are allocated at construction; a failed sample preserves
/// the last published vertices and playback time.
pub struct SkinPlayer {
    pose: RuntimePose,
    duration: f32,
    joints: Vec<Joint>,
    mesh_inverse: Mat4,
    influences: Vec<Influence>,
    bind: Vec<Vertex>,
    vertices: Vec<Vertex>,
    scratch: Vec<Vertex>,
}

impl SkinPlayer {
    pub fn new(mesh: &Mesh, rig: &Scene, clip: Clip, skin: SkinDefinition) -> Result<Self> {
        Self::build(mesh, rig, clip, skin, Mat4::IDENTITY, None)
    }

    /// Source inverse binds map mesh-local vertices into joint space.
    /// mesh_inverse maps the sampled rig world into the static mesh space.
    pub fn with_inverse_binds(
        mesh: &Mesh,
        rig: &Scene,
        clip: Clip,
        skin: SkinDefinition,
        mesh_inverse: Mat4,
        inverse_binds: &[Mat4],
    ) -> Result<Self> {
        if inverse_binds.len() != skin.joints.len() {
            return Err(Error("inverse bind count mismatch".into()));
        }
        Self::build(mesh, rig, clip, skin, mesh_inverse, Some(inverse_binds))
    }

    fn build(
        mesh: &Mesh,
        rig: &Scene,
        clip: Clip,
        mut skin: SkinDefinition,
        mesh_inverse: Mat4,
        inverse_binds: Option<&[Mat4]>,
    ) -> Result<Self> {
        if mesh.vertices.is_empty()
            || mesh.vertices.len() > MAX_VERTICES
            || mesh.vertices.len() != skin.influences.len()
            || skin.joints.is_empty()
            || skin.joints.len() > MAX_JOINTS
        {
            return Err(Error("invalid skin dimensions".into()));
        }
        if !valid_matrix(mesh_inverse) {
            return Err(Error("invalid mesh inverse transform".into()));
        }
        let mut unique = BTreeSet::new();
        let mut joints = Vec::with_capacity(skin.joints.len());
        for (index, node) in skin.joints.into_iter().enumerate() {
            if !unique.insert(node) {
                return Err(Error("duplicate skin joint".into()));
            }
            let bind = rig.world_matrix(node)?;
            let inverse_bind = inverse_binds.map_or_else(|| bind.inverse(), |values| values[index]);
            if !valid_matrix(inverse_bind) {
                return Err(Error("invalid inverse bind matrix".into()));
            }
            joints.push(Joint {
                node,
                inverse_bind,
                matrix: Mat4::IDENTITY,
                normal: Mat4::IDENTITY,
            });
        }
        for influence in &mut skin.influences {
            if influence.weights.iter().any(|w| !(0.0..=1.0).contains(w)) {
                return Err(Error("invalid skin weight".into()));
            }
            let total: f32 = influence.weights.iter().sum();
            if (total - 1.0).abs() > 0.001 {
                return Err(Error("skin weights must sum to one".into()));
            }
            for (index, weight) in influence.joints.iter().zip(&mut influence.weights) {
                if *weight > 0.0 && usize::from(*index) >= joints.len() {
                    return Err(Error("unknown skin joint index".into()));
                }
                *weight /= total;
            }
        }
        for vertex in &mesh.vertices {
            if !valid_vertex(vertex) {
                return Err(Error("invalid bind vertex".into()));
            }
        }
        let duration = clip.duration;
        let mut pose = RuntimePose::new(clip, rig)?;
        pose.play()?;
        let mut result = Self {
            pose,
            duration,
            joints,
            mesh_inverse,
            influences: skin.influences,
            bind: mesh.vertices.clone(),
            vertices: mesh.vertices.clone(),
            scratch: mesh.vertices.clone(),
        };
        result.evaluate()?;
        Ok(result)
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    pub fn time(&self) -> f32 {
        self.pose.time()
    }

    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices
    }

    pub fn seek(&mut self, time: f32) -> Result<()> {
        let old = self.pose.time();
        self.pose.seek(time)?;
        if time != old {
            if let Err(error) = self.evaluate() {
                // Old time and pose were already validated.
                self.pose.seek(old).expect("previous valid skin pose");
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn advance(&mut self, seconds: f32) -> Result<()> {
        if !(0.0..=60.0).contains(&seconds) {
            return Err(Error("invalid skin delta".into()));
        }
        self.seek((self.time() + seconds).rem_euclid(self.duration))
    }

    pub fn reset(&mut self) -> Result<()> {
        self.seek(0.0)
    }

    fn evaluate(&mut self) -> Result<()> {
        for joint in &mut self.joints {
            joint.matrix = self.mesh_inverse
                * self
                    .pose
                    .world_matrix(joint.node)
                    .ok_or_else(|| Error("missing skin joint pose".into()))?
                * joint.inverse_bind;
            joint.normal = joint.matrix.inverse().transpose();
            if !joint.matrix.is_finite() || !joint.normal.is_finite() {
                return Err(Error("invalid skin joint matrix".into()));
            }
        }
        for ((bind, influence), target) in self
            .bind
            .iter()
            .zip(&self.influences)
            .zip(&mut self.scratch)
        {
            let mut position = Vec3::ZERO;
            let mut normal = Vec3::ZERO;
            for (&index, &weight) in influence.joints.iter().zip(&influence.weights) {
                if weight == 0.0 {
                    continue;
                }
                let joint = &self.joints[usize::from(index)];
                position += joint
                    .matrix
                    .transform_point3(Vec3::from_array(bind.position))
                    * weight;
                normal += joint
                    .normal
                    .transform_vector3(Vec3::from_array(bind.normal))
                    * weight;
            }
            let vertex = Vertex {
                position: position.to_array(),
                normal: normal.normalize_or_zero().to_array(),
                uv: bind.uv,
            };
            if !valid_vertex(&vertex) {
                return Err(Error("invalid deformed vertex".into()));
            }
            *target = vertex;
        }
        std::mem::swap(&mut self.vertices, &mut self.scratch);
        Ok(())
    }
}

fn valid_matrix(matrix: Mat4) -> bool {
    matrix.is_finite()
        && matrix.inverse().is_finite()
        && matrix.x_axis.w.abs() < 1e-5
        && matrix.y_axis.w.abs() < 1e-5
        && matrix.z_axis.w.abs() < 1e-5
        && (matrix.w_axis.w - 1.0).abs() < 1e-5
}

fn valid_vertex(vertex: &Vertex) -> bool {
    vertex
        .position
        .iter()
        .chain(&vertex.normal)
        .chain(&vertex.uv)
        .all(|v| v.is_finite() && v.abs() <= 1e6)
        && Vec3::from_array(vertex.normal).length_squared() > 1e-8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Interpolation, Keyframe, Track};
    use axiom_scene::{Document, Node, Transform};

    fn fixture() -> (Mesh, Scene, Clip, SkinDefinition) {
        let child = Transform {
            translation: [1.0, 0.0, 0.0],
            ..Default::default()
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                Node {
                    id: 1,
                    name: "Root".into(),
                    parent: None,
                    transform: Transform::default(),
                    asset: None,
                },
                Node {
                    id: 2,
                    name: "Joint".into(),
                    parent: Some(1),
                    transform: child,
                    asset: None,
                },
            ],
        })
        .unwrap();
        let clip = Clip {
            version: 1,
            name: "Bend".into(),
            duration: 1.0,
            tracks: vec![Track {
                node: 2,
                interpolation: Interpolation::Linear,
                keys: vec![
                    Keyframe {
                        time: 0.0,
                        transform: child,
                    },
                    Keyframe {
                        time: 1.0,
                        transform: Transform {
                            rotation: [0.0, 0.0, std::f32::consts::FRAC_PI_2],
                            ..child
                        },
                    },
                ],
            }],
        };
        let mesh = Mesh {
            vertices: vec![
                Vertex {
                    position: [2.0, 0.0, 0.0],
                    normal: [1.0, 0.0, 0.0],
                    uv: [0.1, 0.2],
                };
                3
            ],
            indices: vec![0, 1, 2],
        };
        let skin = SkinDefinition {
            joints: vec![1, 2],
            influences: vec![
                Influence {
                    joints: [1, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                },
                Influence {
                    joints: [0, 1, 0, 0],
                    weights: [0.5, 0.5, 0.0, 0.0],
                },
                Influence {
                    joints: [0, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                },
            ],
        };
        (mesh, scene, clip, skin)
    }

    #[test]
    fn inverse_bind_and_weighted_joint_deformation() {
        let (mesh, rig, clip, skin) = fixture();
        let mut player = SkinPlayer::new(&mesh, &rig, clip, skin).unwrap();
        let buffers = [player.vertices.as_ptr(), player.scratch.as_ptr()];
        assert_eq!(player.vertices()[0].position, [2.0, 0.0, 0.0]);
        player.seek(1.0).unwrap();
        let near = |a, b| (Vec3::from_array(a) - Vec3::from_array(b)).length() < 1e-5;
        assert!(near(player.vertices()[0].position, [1.0, 1.0, 0.0]));
        assert!(near(player.vertices()[1].position, [1.5, 0.5, 0.0]));
        assert!(near(player.vertices()[0].normal, [0.0, 1.0, 0.0]));
        assert_eq!(player.vertices()[2].position, [2.0, 0.0, 0.0]);
        assert_eq!(player.vertices()[0].uv, mesh.vertices[0].uv);
        assert!(buffers.contains(&player.vertices.as_ptr()));
        player.reset().unwrap();
        assert_eq!(player.vertices()[0].position, [2.0, 0.0, 0.0]);
        assert_eq!(player.time(), 0.0);
    }

    #[test]
    fn malformed_skin_and_invalid_sample_are_rejected() {
        let (mesh, rig, clip, mut skin) = fixture();
        skin.influences[0].weights[0] = 0.5;
        assert!(SkinPlayer::new(&mesh, &rig, clip.clone(), skin.clone()).is_err());
        skin.influences[0].weights[0] = 1.0;
        skin.influences[0].joints[0] = 2;
        assert!(SkinPlayer::new(&mesh, &rig, clip.clone(), skin.clone()).is_err());
        skin.influences[0].joints[0] = 1;
        let mut player = SkinPlayer::new(&mesh, &rig, clip, skin).unwrap();
        assert!(player.seek(f32::NAN).is_err());
        assert_eq!(player.time(), 0.0);
        assert_eq!(player.vertices()[0].position, [2.0, 0.0, 0.0]);
    }
}
