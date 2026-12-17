//! Video Player frames for the renderers: clips opened from the project,
//! the frame at each player's time decoded when it changes, and the
//! textures of camera-plane players.
use crate::effects::{EffectComponents, VideoRenderMode, VideoSettings};
use axiom_assets::video::VideoClip;
use axiom_assets::Texture;
use axiom_render::gpu3d::Renderer3d;
use std::collections::BTreeMap;
use std::path::Path;

struct Slot {
    settings: VideoSettings,
    clip: Option<VideoClip>,
    /// The clip file's modification time when it was opened (or failed).
    stamp: Option<std::time::SystemTime>,
    /// The frame index shown and its pixels.
    shown: Option<usize>,
    frame: Option<Texture>,
    /// Effect texture of a camera-plane player.
    plane: Option<u32>,
    plane_stale: bool,
}

#[derive(Default)]
pub struct VideoFrames {
    slots: BTreeMap<u32, Slot>,
}

impl VideoFrames {
    /// Open the clips the players name (again when their settings
    /// change). Returns a message for each clip that cannot be read.
    pub fn sync(
        &mut self,
        renderer: Option<&mut Renderer3d>,
        root: &Path,
        components: &EffectComponents,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let mut released = Vec::new();
        self.slots.retain(|id, slot| {
            // A clip file that changed (or appeared) is opened again.
            let keep = components.video_players.get(id) == Some(&slot.settings)
                && crate::effects::file_stamp(root, &slot.settings.clip) == slot.stamp;
            if !keep {
                released.extend(slot.plane);
            }
            keep
        });
        if let Some(renderer) = renderer {
            for handle in released {
                let _ = renderer.unload_effect_texture(handle);
            }
        }
        for (&id, settings) in &components.video_players {
            if self.slots.contains_key(&id) {
                continue;
            }
            let clip = if settings.clip.is_empty() {
                None
            } else {
                match axiom_assets::resolve_file(root, Path::new(&settings.clip))
                    .and_then(|path| VideoClip::open(&path))
                {
                    Ok(clip) => Some(clip),
                    Err(error) => {
                        errors.push(format!("Video Player {}: {error}", settings.clip));
                        None
                    }
                }
            };
            self.slots.insert(
                id,
                Slot {
                    settings: settings.clone(),
                    clip,
                    stamp: crate::effects::file_stamp(root, &settings.clip),
                    shown: None,
                    frame: None,
                    plane: None,
                    plane_stale: true,
                },
            );
        }
        errors
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Decode the frames at the players' times (`time`: seconds into the
    /// clip, None for a player not running). Returns the players whose
    /// frame changed.
    pub fn advance(&mut self, time: impl Fn(u32) -> Option<f32>) -> Vec<u32> {
        let mut changed = Vec::new();
        for (&id, slot) in &mut self.slots {
            let Some(clip) = &slot.clip else {
                continue;
            };
            if slot.settings.render_mode == VideoRenderMode::ApiOnly {
                continue;
            }
            let index = clip.frame_at(time(id).unwrap_or(0.0));
            if slot.shown == Some(index) {
                continue;
            }
            match clip.decode(index) {
                Ok(frame) => {
                    slot.frame = Some(frame);
                    slot.shown = Some(index);
                    slot.plane_stale = true;
                    changed.push(id);
                }
                Err(_) => slot.shown = Some(index),
            }
        }
        changed
    }

    pub fn settings(&self, id: u32) -> Option<&VideoSettings> {
        self.slots.get(&id).map(|slot| &slot.settings)
    }

    pub fn frame(&self, id: u32) -> Option<&Texture> {
        self.slots.get(&id)?.frame.as_ref()
    }

    /// Upload the new frames of camera-plane players.
    pub fn upload_planes(&mut self, renderer: &mut Renderer3d) -> axiom_core::Result<()> {
        for slot in self.slots.values_mut() {
            let plane = matches!(
                slot.settings.render_mode,
                VideoRenderMode::CameraFarPlane | VideoRenderMode::CameraNearPlane
            );
            let (true, true, Some(frame)) = (plane, slot.plane_stale, &slot.frame) else {
                continue;
            };
            match slot.plane {
                Some(handle) => renderer.replace_effect_texture(handle, frame)?,
                None => slot.plane = Some(renderer.upload_effect_texture(frame)?),
            }
            slot.plane_stale = false;
        }
        Ok(())
    }

    /// A camera-plane player's texture and its size.
    pub fn plane(&self, id: u32) -> Option<(u32, [u32; 2])> {
        let slot = self.slots.get(&id)?;
        let frame = slot.frame.as_ref()?;
        Some((slot.plane?, [frame.width, frame.height]))
    }

    /// Forget GPU textures (a new renderer).
    pub fn unload(&mut self, renderer: &mut Renderer3d) {
        for slot in self.slots.values_mut() {
            if let Some(handle) = slot.plane.take() {
                let _ = renderer.unload_effect_texture(handle);
            }
            slot.plane_stale = true;
        }
    }

    /// Players that draw on their object's mesh.
    pub fn material_players(&self) -> impl Iterator<Item = u32> + '_ {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.settings.render_mode == VideoRenderMode::MaterialOverride)
            .map(|(id, _)| *id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_follow_the_players_time() {
        let root = std::env::temp_dir().join(format!("axiom-video-frames-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Video")).unwrap();
        let frame = |shade: u8| Texture {
            width: 8,
            height: 8,
            rgba: (0..64).flat_map(|_| [shade, shade, shade, 255]).collect(),
        };
        axiom_assets::video::write_mjpeg_avi(
            &root.join("Video/clip.avi"),
            &[frame(0), frame(250)],
            2,
            90,
        )
        .unwrap();
        let mut components = EffectComponents::default();
        components.video_players.insert(
            3,
            VideoSettings {
                clip: "Video/clip.avi".into(),
                ..Default::default()
            },
        );
        components.video_players.insert(
            4,
            VideoSettings {
                clip: "Video/missing.avi".into(),
                ..Default::default()
            },
        );
        let mut frames = VideoFrames::default();
        let errors = frames.sync(None, &root, &components);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(frames.advance(|_| Some(0.0)), [3]);
        assert!(frames.advance(|_| Some(0.1)).is_empty());
        assert_eq!(frames.advance(|_| Some(0.6)), [3]);
        assert!(frames.frame(3).unwrap().rgba[0] > 200);
        assert_eq!(frames.material_players().collect::<Vec<_>>(), [3, 4]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
