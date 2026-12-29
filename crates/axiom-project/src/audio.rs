//! Audio Source components (Unity's AudioSource) on scene objects: a clip
//! file, volume, pitch, looping, play on start and 3D falloff. The listener
//! is the main camera. Clips are decoded by hosts before play, never in a
//! frame or device callback.
use crate::Project;
use axiom_core::{Error, Result};
use axiom_game::limits::of_the_scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Sources a scene can have (the mixer's voice budget).
pub const MAX_AUDIO_SOURCES: usize = 1024;
/// Clip files a source may reference.
pub const AUDIO_EXTENSIONS: [&str; 4] = ["wav", "ogg", "mp3", "flac"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSourceSettings {
    /// Audio file relative to the asset root; None plays nothing.
    #[serde(default)]
    pub clip: Option<String>,
    /// 0..1.
    pub volume: f32,
    /// Speed and pitch, 0.1..3.
    pub pitch: f32,
    #[serde(rename = "loop")]
    pub looping: bool,
    /// Start when the game starts (Unity's Play On Awake).
    pub play_on_start: bool,
    /// 3D sound: quieter with distance and panned; otherwise 2D (music).
    pub spatial: bool,
    /// Distance at which a 3D sound fades out, 0.1..1000 units.
    pub range: f32,
    /// The group whose volume it has as well: `sounds`, `music`, `voice` or
    /// any other name.
    #[serde(default = "sounds", skip_serializing_if = "is_sounds")]
    pub group: String,
}

fn sounds() -> String {
    axiom_game::app::SOUNDS.into()
}

fn is_sounds(group: &String) -> bool {
    group == axiom_game::app::SOUNDS
}

impl Default for AudioSourceSettings {
    fn default() -> Self {
        Self {
            clip: None,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            play_on_start: true,
            spatial: true,
            range: 20.0,
            group: sounds(),
        }
    }
}

/// A relative audio clip path inside the asset root.
pub fn check_audio_path(path: &str) -> Result<&Path> {
    let relative = Path::new(path);
    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || !AUDIO_EXTENSIONS.contains(&extension.as_str())
    {
        return Err(Error(format!(
            "expected a relative audio file ({})",
            AUDIO_EXTENSIONS.join(", ")
        )));
    }
    Ok(relative)
}

impl AudioSourceSettings {
    pub fn validate(&self) -> Result<()> {
        if let Some(clip) = &self.clip {
            check_audio_path(clip)?;
        }
        axiom_game::limits::within(
            "an Audio Source",
            &[
                ("volume", &[self.volume], 0.0, 1.0),
                ("pitch", &[self.pitch], 0.1, 3.0),
                ("range", &[self.range], 0.1, 1000.0),
            ],
        )?;
        if !axiom_game::app::valid_group(&self.group) {
            return Err(Error("invalid audio source settings".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSources {
    pub components: BTreeMap<u32, AudioSourceSettings>,
}

impl AudioSources {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    pub(crate) fn validate(&self, project: &Project) -> Result<()> {
        let count = of_the_scene(self.components.keys());
        axiom_game::limits::check("audio sources", MAX_AUDIO_SOURCES, count)?;
        if self.is_empty() {
            return Ok(());
        }
        let nodes = project.nodes_by_id();
        for (id, source) in &self.components {
            if !nodes.contains_key(id) {
                return Err(Error("audio source on an unknown object".into()));
            }
            source.validate()?;
        }
        Ok(())
    }

    /// Distinct clip files in use, sorted.
    pub fn clips(&self) -> Vec<&str> {
        let mut clips: Vec<&str> = self
            .components
            .values()
            .filter_map(|source| source.clip.as_deref())
            .collect();
        clips.sort_unstable();
        clips.dedup();
        clips
    }
}

impl Project {
    /// A copy with an Audio Source added, replaced (Some) or removed (None).
    pub fn stage_audio(&self, id: u32, settings: Option<AudioSourceSettings>) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown audio object".into()));
        }
        let mut candidate = self.clone();
        match settings {
            Some(settings) => {
                settings.validate()?;
                candidate.audio.components.insert(id, settings);
            }
            None => {
                candidate
                    .audio
                    .components
                    .remove(&id)
                    .ok_or_else(|| Error("the object has no audio source".into()))?;
            }
        }
        candidate.audio.validate(&candidate)?;
        Ok(candidate)
    }

    /// The canonical file of a clip, which must be inside the asset root.
    pub fn audio_asset_path(root: &Path, clip: &str) -> Result<PathBuf> {
        let relative = check_audio_path(clip)?;
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let canonical = root
            .join(relative)
            .canonicalize()
            .map_err(|_| Error(format!("audio file {clip} not found")))?;
        if !canonical.starts_with(&root) || !canonical.is_file() {
            return Err(Error(format!(
                "audio file {clip} must be a regular file inside the asset root"
            )));
        }
        Ok(canonical)
    }
}

#[cfg(feature = "audio")]
impl Project {
    /// Decoded clips and the scene's sources for `axiom_game::audio::SceneAudio`.
    /// `load` decodes a clip path (hosts may cache); this is host-side I/O,
    /// done before play, never per frame.
    pub fn scene_audio(
        &self,
        mut load: impl FnMut(&str) -> Result<axiom_audio::Clip>,
    ) -> Result<(Vec<axiom_audio::Clip>, Vec<axiom_game::audio::SceneSource>)> {
        let clips = self
            .audio
            .clips()
            .iter()
            .map(|path| load(path).map_err(|error| Error(format!("{path}: {}", error.0))))
            .collect::<Result<Vec<_>>>()?;
        Ok((clips, self.scene_audio_sources()))
    }

    /// The paths of the clips and the sources that name them.
    pub fn scene_sounds(&self) -> (Vec<String>, Vec<axiom_game::audio::SceneSource>) {
        let clips = self.audio.clips().into_iter().map(str::to_owned).collect();
        (clips, self.scene_audio_sources())
    }

    /// The scene's sources; clip indices follow [`AudioSources::clips`].
    pub fn scene_audio_sources(&self) -> Vec<axiom_game::audio::SceneSource> {
        let paths = self.audio.clips();
        self.audio
            .components
            .iter()
            .map(|(&node, source)| axiom_game::audio::SceneSource {
                node,
                clip: source
                    .clip
                    .as_deref()
                    .and_then(|clip| paths.iter().position(|path| *path == clip)),
                volume: source.volume,
                pitch: source.pitch,
                looping: source.looping,
                play_on_start: source.play_on_start,
                spatial: source.spatial,
                range: source.range,
                effects: self
                    .audio_effects
                    .components
                    // The object's filters apply to each of its sources.
                    .get(&self.owner_of(node))
                    .map(crate::AudioEffectSettings::effects)
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// Clips loaded from the asset root.
    pub fn load_scene_audio(
        &self,
        root: &Path,
    ) -> Result<(Vec<axiom_audio::Clip>, Vec<axiom_game::audio::SceneSource>)> {
        self.scene_audio(|clip| axiom_audio::Clip::load(&Self::audio_asset_path(root, clip)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};

    fn project() -> Project {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "Radio".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        Project::from_scene(&root, &scene, None, None).unwrap()
    }

    #[test]
    fn audio_sources_are_validated_saved_and_removed() {
        let project = project();
        let settings = AudioSourceSettings {
            clip: Some("audio/tone.ogg".into()),
            looping: true,
            ..Default::default()
        };
        let staged = project.stage_audio(1, Some(settings.clone())).unwrap();
        staged.validated_scene().unwrap();
        assert_eq!(staged.audio.clips(), ["audio/tone.ogg"]);
        let text = serde_json::to_string(&staged).unwrap();
        assert!(text.contains(r#""loop":true"#));
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.audio, staged.audio);

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        assert!(Project::audio_asset_path(&root, "audio/tone.ogg").is_ok());
        assert!(Project::audio_asset_path(&root, "audio/missing.ogg").is_err());
        for bad in ["../x.ogg", "/abs.ogg", "audio/gate.json", ""] {
            let settings = AudioSourceSettings {
                clip: Some(bad.into()),
                ..Default::default()
            };
            assert!(project.stage_audio(1, Some(settings)).is_err(), "{bad}");
        }
        let loud = AudioSourceSettings {
            volume: 2.0,
            ..Default::default()
        };
        assert!(project.stage_audio(1, Some(loud)).is_err());
        assert!(project.stage_audio(9, Some(settings.clone())).is_err());
        #[cfg(feature = "audio")]
        {
            let (clips, sources) = staged.load_scene_audio(&root).unwrap();
            assert_eq!(clips.len(), 1);
            assert_eq!(sources[0].clip, Some(0));
            assert!(sources[0].looping);
        }
        let removed = staged.stage_audio(1, None).unwrap();
        assert!(removed.audio.is_empty());
        assert!(project.stage_audio(1, None).is_err());
    }
}
