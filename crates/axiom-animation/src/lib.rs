//! Bounded transform clips and deterministic, device-independent playback.
#![forbid(unsafe_code)]

pub mod avatar;
mod blend;
mod commands;
pub mod controller;
pub mod edit;
#[cfg(feature = "gltf-skin")]
pub mod gltf_skin;
pub mod humanoid;
pub mod ik;
pub mod model;
pub mod root_motion;
mod runtime;
#[cfg(feature = "skin")]
pub mod skin;
pub use blend::blend_pose;
pub use commands::AnimationPlugin;
pub use runtime::RuntimePose;

use axiom_core::{Error, Result};
use axiom_scene::{Scene, Transform};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

pub const MAX_TRACKS: usize = 256;
pub const MAX_KEYS: usize = 16384;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    Step,
    #[default]
    Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    pub time: f32,
    pub transform: Transform,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub node: u32,
    #[serde(default)]
    pub interpolation: Interpolation,
    pub keys: Vec<Keyframe>,
}

/// The version of clips; those of version 1 had the angles of old scenes.
pub const CLIP_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "ClipAsWritten")]
pub struct Clip {
    /// What is in memory is of the present version, whatever is said here.
    #[serde(serialize_with = "present")]
    pub version: u32,
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<Track>,
}

fn present<S: serde::Serializer>(_: &u32, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.serialize_u32(CLIP_VERSION)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename = "Clip")]
struct ClipAsWritten {
    version: u32,
    name: String,
    duration: f32,
    tracks: Vec<Track>,
}

impl From<ClipAsWritten> for Clip {
    fn from(own: ClipAsWritten) -> Self {
        let ClipAsWritten {
            version,
            mut tracks,
            ..
        } = own;
        for key in tracks.iter_mut().flat_map(|track| &mut track.keys) {
            key.transform = key.transform.of_version(version);
        }
        let known = (1..=CLIP_VERSION).contains(&version);
        Self {
            version: if known { CLIP_VERSION } else { version },
            name: own.name,
            duration: own.duration,
            tracks,
        }
    }
}

impl Clip {
    pub fn validate(&self) -> Result<()> {
        if !(1..=CLIP_VERSION).contains(&self.version)
            || self.name.trim().is_empty()
            || self.name.chars().count() > 128
            || !(0.01..=600.0).contains(&self.duration)
            || self.tracks.is_empty()
            || self.tracks.len() > MAX_TRACKS
        {
            return Err(Error("invalid animation clip".into()));
        }
        let mut nodes = BTreeSet::new();
        let mut total = 0;
        for track in &self.tracks {
            if track.node == 0
                || !nodes.insert(track.node)
                || track.keys.is_empty()
                || track.keys.len() > MAX_KEYS - total
            {
                return Err(Error("invalid animation track or key limit".into()));
            }
            total += track.keys.len();
            let mut last = -1.0;
            for key in &track.keys {
                if !(0.0..=self.duration).contains(&key.time) || key.time <= last {
                    return Err(Error(
                        "key times must be strictly increasing within the clip".into(),
                    ));
                }
                key.transform.matrix()?;
                last = key.time;
            }
        }
        Ok(())
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("animation exceeds byte limit".into()));
        }
        let clip: Self = serde_json::from_slice(bytes).map_err(|e| Error(e.to_string()))?;
        clip.validate()?;
        Ok(clip)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|e| Error(e.to_string()))?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error(e.to_string()))?;
        Self::from_json(&bytes)
    }
}

/// A player owns a validated clip and playback state. The original scene stays
/// unchanged; sampling returns a separately validated pose.
#[derive(Clone)]
pub struct Player {
    clip: Clip,
    time: f32,
    speed: f32,
    looping: bool,
    playing: bool,
}

impl Player {
    pub fn new(clip: Clip, scene: &Scene) -> Result<Self> {
        clip.validate()?;
        for track in &clip.tracks {
            scene.world_matrix(track.node)?;
        }
        let player = Self {
            clip,
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: false,
        };
        player.pose(scene)?;
        Ok(player)
    }

    pub fn clip(&self) -> &Clip {
        &self.clip
    }

    pub fn time(&self) -> f32 {
        self.time
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn set_speed(&mut self, speed: f32) -> Result<()> {
        if !(-4.0..=4.0).contains(&speed) {
            return Err(Error("invalid playback speed".into()));
        }
        self.speed = speed;
        Ok(())
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    pub fn play(&mut self) {
        if !self.looping {
            if self.speed > 0.0 && self.time >= self.clip.duration {
                self.time = 0.0;
            } else if self.speed < 0.0 && self.time <= 0.0 {
                self.time = self.clip.duration;
            }
        }
        self.playing = true;
    }

    pub fn pause(&mut self) {
        self.playing = false;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.time = 0.0;
    }

    pub fn seek(&mut self, time: f32) -> Result<()> {
        if !(0.0..=self.clip.duration).contains(&time) {
            return Err(Error("invalid animation time".into()));
        }
        self.time = time;
        Ok(())
    }

    pub fn advance(&mut self, seconds: f32) -> Result<()> {
        if !(0.0..=60.0).contains(&seconds) {
            return Err(Error("invalid animation delta".into()));
        }
        if !self.playing || seconds == 0.0 || self.speed == 0.0 {
            return Ok(());
        }
        let next = self.time + seconds * self.speed;
        if self.looping {
            self.time = next.rem_euclid(self.clip.duration);
        } else {
            self.time = next.clamp(0.0, self.clip.duration);
            if next <= 0.0 || next >= self.clip.duration {
                self.playing = false;
            }
        }
        Ok(())
    }

    pub fn sample_at(&self, scene: &Scene, time: f32) -> Result<Scene> {
        if !(0.0..=self.clip.duration).contains(&time) {
            return Err(Error("invalid animation time".into()));
        }
        self.pose_at(scene, time)
    }

    pub fn pose(&self, scene: &Scene) -> Result<Scene> {
        self.pose_at(scene, self.time)
    }

    fn pose_at(&self, scene: &Scene, time: f32) -> Result<Scene> {
        let mut document = scene.document().clone();
        for track in &self.clip.tracks {
            let node = document
                .nodes
                .iter_mut()
                .find(|node| node.id == track.node)
                .ok_or_else(|| Error(format!("missing animated node: {}", track.node)))?;
            node.transform = sample(track, time);
        }
        Scene::new(document)
    }
}

fn sample(track: &Track, time: f32) -> Transform {
    let end = track.keys.partition_point(|key| key.time <= time);
    if end == 0 {
        return track.keys[0].transform;
    }
    let a = track.keys[end - 1];
    if end == track.keys.len() || track.interpolation == Interpolation::Step || a.time == time {
        return a.transform;
    }
    let b = track.keys[end];
    let t = (time - a.time) / (b.time - a.time);
    interpolate(a.transform, b.transform, t)
}

fn interpolate(a: Transform, b: Transform, t: f32) -> Transform {
    if t == 0.0 || a == b {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    let (from, to) = (axiom_scene::turn(a.rotation), axiom_scene::turn(b.rotation));
    Transform {
        translation: Vec3::from_array(a.translation)
            .lerp(Vec3::from_array(b.translation), t)
            .to_array(),
        rotation: axiom_scene::angles(from.slerp(to, t)),
        scale: Vec3::from_array(a.scale)
            .lerp(Vec3::from_array(b.scale), t)
            .to_array()
            .map(axiom_scene::clamp_scale),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node};

    fn fixture() -> (Clip, Scene) {
        let clip = Clip {
            version: 1,
            name: "Test".into(),
            duration: 2.0,
            tracks: vec![Track {
                node: 1,
                interpolation: Interpolation::Linear,
                keys: vec![
                    Keyframe {
                        time: 0.0,
                        transform: Transform::default(),
                    },
                    Keyframe {
                        time: 2.0,
                        transform: Transform {
                            translation: [4.0, 0.0, 0.0],
                            scale: [2.0; 3],
                            ..Default::default()
                        },
                    },
                ],
            }],
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                Node {
                    id: 1,
                    name: "Parent".into(),
                    parent: None,
                    transform: Transform::default(),
                    asset: None,
                },
                Node {
                    id: 2,
                    name: "Child".into(),
                    parent: Some(1),
                    transform: Transform {
                        translation: [1.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    asset: None,
                },
            ],
        })
        .unwrap();
        (clip, scene)
    }

    #[test]
    fn interpolates_transform_and_preserves_base_scene() {
        let (clip, scene) = fixture();
        let mut player = Player::new(clip, &scene).unwrap();
        player.seek(1.0).unwrap();
        let pose = player.pose(&scene).unwrap();
        assert_eq!(pose.document().nodes[0].transform.scale, [1.5; 3]);
        assert_eq!(pose.world_matrix(2).unwrap().w_axis.x, 3.5);
        assert_eq!(scene.world_matrix(2).unwrap().w_axis.x, 1.0);
    }

    #[test]
    fn quaternion_midpoint_and_step_sampling() {
        let (mut clip, scene) = fixture();
        clip.tracks[0].keys[1].transform.rotation[1] = std::f32::consts::FRAC_PI_2;
        let mut player = Player::new(clip.clone(), &scene).unwrap();
        player.seek(1.0).unwrap();
        let axis = player
            .pose(&scene)
            .unwrap()
            .world_matrix(1)
            .unwrap()
            .x_axis
            .truncate()
            .normalize();
        assert!((axis.x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((axis.z + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        clip.tracks[0].interpolation = Interpolation::Step;
        let mut player = Player::new(clip, &scene).unwrap();
        player.seek(1.0).unwrap();
        assert_eq!(player.pose(&scene).unwrap().document(), scene.document());
    }

    #[test]
    fn playback_loop_pause_reverse_and_end() {
        let (clip, scene) = fixture();
        let mut player = Player::new(clip, &scene).unwrap();
        player.play();
        player.advance(2.5).unwrap();
        assert_eq!(player.time(), 0.5);
        player.pause();
        player.advance(1.0).unwrap();
        assert_eq!(player.time(), 0.5);
        player.set_speed(-1.0).unwrap();
        player.play();
        player.advance(1.0).unwrap();
        assert_eq!(player.time(), 1.5);
        player.set_looping(false);
        player.advance(2.0).unwrap();
        assert_eq!(player.time(), 0.0);
        assert!(!player.playing());
        player.play();
        assert_eq!(player.time(), 2.0);
        player.stop();
        assert!(!player.playing());
    }

    #[test]
    fn rejects_invalid_clips_and_player_updates() {
        let (mut clip, scene) = fixture();
        let mut player = Player::new(clip.clone(), &scene).unwrap();
        assert!(player.seek(f32::NAN).is_err());
        assert!(player.set_speed(5.0).is_err());
        assert!(player.advance(-1.0).is_err());
        assert_eq!(player.time(), 0.0);
        clip.tracks[0].keys[1].time = 0.0;
        assert!(clip.validate().is_err());
        let (mut clip, _) = fixture();
        clip.tracks[0].node = 99;
        assert!(Player::new(clip, &scene).is_err());
    }

    #[test]
    fn bundled_clip_and_scene_sample_across_duration() {
        let clip =
            Clip::from_json(include_bytes!("../../../testdata/animations/demo.json")).unwrap();
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/animation.json")).unwrap();
        let duration = clip.duration;
        let mut player = Player::new(clip, &scene).unwrap();
        for i in 0..=120 {
            player.seek(duration * i as f32 / 120.0).unwrap();
            assert_eq!(player.pose(&scene).unwrap().document().nodes.len(), 4);
        }
    }
}
