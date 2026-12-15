//! Compiled transform animation for a fixed scene topology.
use crate::{sample, Clip, Player};
use axiom_core::{Error, Result};
use axiom_scene::{Scene, Transform};
use glam::Mat4;
use std::collections::BTreeMap;

#[derive(Clone)]
struct NodeBinding {
    local: Transform,
    parent: Option<usize>,
    track: Option<usize>,
    affected: bool,
}

/// Owns the playback clock, immutable authored topology and two preallocated
/// matrix buffers. Sampling never clones a scene or rebuilds an ID map.
#[derive(Clone)]
pub struct RuntimePose {
    player: Player,
    nodes: Vec<NodeBinding>,
    indices: BTreeMap<u32, usize>,
    matrices: Vec<Mat4>,
    scratch: Vec<Mat4>,
}

impl RuntimePose {
    pub fn new(clip: Clip, scene: &Scene) -> Result<Self> {
        let player = Player::new(clip, scene)?;
        let mut indices: BTreeMap<u32, usize> = BTreeMap::new();
        let mut nodes: Vec<NodeBinding> = Vec::with_capacity(scene.document().nodes.len());
        let tracks: BTreeMap<_, _> = player
            .clip()
            .tracks
            .iter()
            .enumerate()
            .map(|(index, track)| (track.node, index))
            .collect();
        for node in &scene.document().nodes {
            let parent = node.parent.map(|id| indices[&id]);
            let track = tracks.get(&node.id).copied();
            let affected = track.is_some() || parent.is_some_and(|p| nodes[p].affected);
            indices.insert(node.id, nodes.len());
            nodes.push(NodeBinding {
                local: node.transform,
                parent,
                track,
                affected,
            });
        }
        let count = nodes.len();
        let mut result = Self {
            player,
            nodes,
            indices,
            matrices: vec![Mat4::IDENTITY; count],
            scratch: vec![Mat4::IDENTITY; count],
        };
        result.evaluate()?;
        Ok(result)
    }

    pub fn clip(&self) -> &Clip {
        self.player.clip()
    }

    pub fn time(&self) -> f32 {
        self.player.time()
    }

    pub fn playing(&self) -> bool {
        self.player.playing()
    }

    pub fn play(&mut self) -> Result<()> {
        self.change(Player::play)
    }

    pub fn pause(&mut self) {
        self.player.pause();
    }

    pub fn set_speed(&mut self, speed: f32) -> Result<()> {
        self.player.set_speed(speed)
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.player.set_looping(looping);
    }

    pub fn seek(&mut self, time: f32) -> Result<()> {
        if !(0.0..=self.player.clip().duration).contains(&time) {
            return Err(Error("invalid animation time".into()));
        }
        self.change(|player| player.time = time)
    }

    pub fn advance(&mut self, seconds: f32) -> Result<()> {
        if !(0.0..=60.0).contains(&seconds) {
            return Err(Error("invalid animation delta".into()));
        }
        self.change(|player| {
            // The delta is validated above; advance has no other error path.
            player.advance(seconds).expect("validated animation delta");
        })
    }

    pub fn reset(&mut self) -> Result<()> {
        self.change(|player| {
            player.stop();
            player.play();
        })
    }

    pub fn matrix_at(&self, index: usize) -> Option<Mat4> {
        self.matrices.get(index).copied()
    }

    pub fn world_matrix(&self, node: u32) -> Option<Mat4> {
        self.matrix_at(*self.indices.get(&node)?)
    }

    /// True for a tracked node or any descendant of a tracked node.
    pub fn affects(&self, node: u32) -> bool {
        self.indices
            .get(&node)
            .is_some_and(|&index| self.nodes[index].affected)
    }

    fn change(&mut self, update: impl FnOnce(&mut Player)) -> Result<()> {
        let time = self.player.time;
        let playing = self.player.playing;
        update(&mut self.player);
        if self.player.time != time {
            if let Err(error) = self.evaluate() {
                self.player.time = time;
                self.player.playing = playing;
                return Err(error);
            }
        }
        Ok(())
    }

    fn evaluate(&mut self) -> Result<()> {
        for (index, node) in self.nodes.iter().enumerate() {
            let local = node.track.map_or(node.local, |track| {
                sample(&self.player.clip().tracks[track], self.player.time())
            });
            let local = local.matrix()?;
            let matrix = node.parent.map_or(local, |p| self.scratch[p] * local);
            let scale = matrix.x_axis.truncate().length();
            if !matrix.is_finite()
                || !(0.001..=1000.0).contains(&scale)
                || matrix.w_axis.truncate().abs().max_element() > 1e6
            {
                return Err(Error("animated world transform exceeds limits".into()));
            }
            self.scratch[index] = matrix;
        }
        std::mem::swap(&mut self.matrices, &mut self.scratch);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Interpolation, Keyframe, Track};
    use axiom_scene::{Document, Node};

    #[test]
    fn compiled_pose_matches_authoring_samples_and_reuses_buffers() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/animation.json")).unwrap();
        let clip =
            Clip::from_json(include_bytes!("../../../testdata/animations/demo.json")).unwrap();
        let player = Player::new(clip.clone(), &scene).unwrap();
        let mut runtime = RuntimePose::new(clip, &scene).unwrap();
        let buffers = [runtime.matrices.as_ptr(), runtime.scratch.as_ptr()];
        for time in [0.0, 0.1, 0.5, 1.0, 2.0, 3.9] {
            runtime.seek(time).unwrap();
            let expected = player.sample_at(&scene, time).unwrap();
            for (node, matrix) in expected.iter() {
                assert_eq!(runtime.world_matrix(node.id), Some(*matrix));
            }
            assert!(buffers.contains(&runtime.matrices.as_ptr()));
        }
        runtime.reset().unwrap();
        assert_eq!(runtime.time(), 0.0);
        runtime.advance(0.5).unwrap();
        assert_eq!(runtime.time(), 0.5);
        runtime.pause();
        runtime.advance(1.0).unwrap();
        assert_eq!(runtime.time(), 0.5);
    }

    #[test]
    fn invalid_composed_sample_does_not_publish_pose_or_clock() {
        let scene = Scene::new(Document {
            version: 1,
            nodes: [None, Some(1)]
                .into_iter()
                .enumerate()
                .map(|(index, parent)| Node {
                    id: index as u32 + 1,
                    name: format!("Node {index}"),
                    parent,
                    asset: None,
                    transform: Transform::default(),
                })
                .collect(),
        })
        .unwrap();
        let clip = Clip {
            version: 1,
            name: "Scale".into(),
            duration: 1.0,
            tracks: [1, 2]
                .into_iter()
                .map(|node| Track {
                    node,
                    interpolation: Interpolation::Linear,
                    keys: vec![
                        Keyframe {
                            time: 0.0,
                            transform: Transform::default(),
                        },
                        Keyframe {
                            time: 1.0,
                            transform: Transform {
                                scale: [100.0; 3],
                                ..Default::default()
                            },
                        },
                    ],
                })
                .collect(),
        };
        let mut pose = RuntimePose::new(clip, &scene).unwrap();
        pose.play().unwrap();
        let old = pose.world_matrix(2);
        assert!(pose.advance(0.9).is_err());
        assert_eq!(pose.time(), 0.0);
        assert!(pose.playing());
        assert_eq!(pose.world_matrix(2), old);
        pose.advance(0.1).unwrap();
        assert_ne!(pose.world_matrix(2), old);
    }
}
