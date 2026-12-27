//! Project-wide settings stored beside the scenes as `ProjectSettings.json`
//! in the asset root: the product name, the player window and the input
//! actions shared by every scene.
use axiom_core::{Error, Result};
use axiom_input::{keys::is_control_name, Action, ActionMap, Binding, MAX_ACTIONS, MAX_BINDINGS};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

pub const SETTINGS_FILE: &str = "ProjectSettings.json";
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// A named action: an axis (negative keys give -1, positive keys +1) or a
/// button (positive keys only). Scripts read `ctx.input.<name>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputAction {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negative: Vec<String>,
    #[serde(default)]
    pub positive: Vec<String>,
}

impl InputAction {
    fn new(name: &str, negative: &[&str], positive: &[&str]) -> Self {
        let keys = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect();
        Self {
            name: name.into(),
            negative: keys(negative),
            positive: keys(positive),
        }
    }

    pub fn is_axis(&self) -> bool {
        !self.negative.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowSettings {
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fullscreen: false,
        }
    }
}

/// Build Settings (Unity's File → Build Settings, simplified).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildSettings {
    /// Unoptimized player (Unity's Development Build): compiles faster,
    /// runs slower.
    pub development: bool,
    /// Play the scene's Audio Sources in the built game.
    pub sound: bool,
    /// Start the game after a successful build.
    pub run_after: bool,
    /// Folders of the project that go into the game whole, for files whose
    /// paths scripts put together.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self {
            development: false,
            sound: true,
            run_after: false,
            folders: Vec::new(),
        }
    }
}

/// Whether the game may talk to other computers (`ctx.net_…`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSettings {
    pub enabled: bool,
}

impl NetworkSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl BuildSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectSettings {
    pub version: u32,
    /// Window title and the built executable's name.
    pub product_name: String,
    pub window: WindowSettings,
    pub input: Vec<InputAction>,
    #[serde(skip_serializing_if = "BuildSettings::is_default")]
    pub build: BuildSettings,
    #[serde(skip_serializing_if = "NetworkSettings::is_default")]
    pub network: NetworkSettings,
    /// Most MiB the lists and meshes of scripts and modules take, 64…8192.
    #[serde(skip_serializing_if = "is_usual_memory")]
    pub script_memory_mb: u32,
    /// Most operations of one call of a script, 100 000…1 000 000 000.
    #[serde(skip_serializing_if = "is_usual_operations")]
    pub script_operations: u32,
    /// Most sounds at once, 1…256.
    #[serde(skip_serializing_if = "is_usual_voices")]
    pub audio_voices: u32,
    /// Volumes of groups of sounds, 0 to 1; that of all is `master`. A
    /// group that is not here has 1.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sound_volumes: std::collections::BTreeMap<String, f32>,
}

const SCRIPT_OPERATIONS: u32 = axiom_game::behaviors::MAX_OPERATIONS as u32;

fn is_usual_operations(most: &u32) -> bool {
    *most == SCRIPT_OPERATIONS
}

const AUDIO_VOICES: u32 = 32;

fn is_usual_voices(voices: &u32) -> bool {
    *voices == AUDIO_VOICES
}

const SCRIPT_MEMORY_MB: u32 = (axiom_game::buffers::MAX_MEMORY >> 20) as u32;

fn is_usual_memory(mb: &u32) -> bool {
    *mb == SCRIPT_MEMORY_MB
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            version: 1,
            product_name: "Game".into(),
            window: WindowSettings::default(),
            input: default_actions(),
            build: BuildSettings::default(),
            network: NetworkSettings::default(),
            script_memory_mb: SCRIPT_MEMORY_MB,
            script_operations: SCRIPT_OPERATIONS,
            audio_voices: AUDIO_VOICES,
            sound_volumes: Default::default(),
        }
    }
}

/// `move_x`/`move_z` (WASD, arrows and the left stick, also
/// `ctx.input_x`/`input_z`), `jump` (Space, the gamepad's south button)
/// and `fire` (left mouse button, the right bumper).
pub fn default_actions() -> Vec<InputAction> {
    vec![
        InputAction::new("move_x", &["A", "Left"], &["D", "Right", "PadLeftX"]),
        InputAction::new("move_z", &["W", "Up", "PadLeftY"], &["S", "Down"]),
        InputAction::new("jump", &[], &["Space", "PadSouth"]),
        InputAction::new("fire", &[], &["MouseLeft", "PadRB"]),
    ]
}

/// The compiled action map and the key name of each control slot: every
/// control there is, those of the actions first, so that the player may
/// choose others.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledInput {
    pub map: ActionMap,
    /// `slots[i]` is the key of control `i`.
    pub slots: Vec<String>,
}

impl CompiledInput {
    /// Whether an action of the project is bound to a gamepad.
    pub fn uses_gamepads(&self) -> bool {
        let bindings = self.map.actions.iter().flat_map(|action| &action.bindings);
        let mut names = bindings.filter_map(|own| self.slots.get(usize::from(own.control)));
        names.any(|name| axiom_input::keys::is_pad_name(name))
    }

    pub fn slot(&self, key: &str) -> Option<u16> {
        self.slots
            .iter()
            .position(|slot| slot == key)
            .map(|index| index as u16)
    }
}

impl ProjectSettings {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(Error("unsupported project settings version".into()));
        }
        let name = self.product_name.trim();
        if name.is_empty()
            || name.len() > 64
            || name != self.product_name
            || self.product_name.chars().any(char::is_control)
        {
            return Err(Error(
                "product name must be 1-64 printable characters".into(),
            ));
        }
        if !(320..=7680).contains(&self.window.width) || !(240..=4320).contains(&self.window.height)
        {
            return Err(Error("window size must be 320x240 to 7680x4320".into()));
        }
        if !(64..=8192).contains(&self.script_memory_mb) {
            return Err(Error("script_memory_mb must be 64 to 8192".into()));
        }
        if !(100_000..=1_000_000_000).contains(&self.script_operations) {
            return Err(Error(format!(
                "script_operations must be 100000 to 1000000000, not {}",
                self.script_operations
            )));
        }
        if !(1..=256).contains(&self.audio_voices) {
            return Err(Error(format!(
                "audio_voices must be 1 to 256, not {}",
                self.audio_voices
            )));
        }
        let wrong = |(name, volume): &(&String, &f32)| {
            !axiom_game::app::valid_group(name) || !(0.0..=1.0).contains(*volume)
        };
        if let Some((name, volume)) = self.sound_volumes.iter().find(wrong) {
            return Err(Error(format!(
                "sound_volumes must be 0 to 1, that of \"{name}\" is {volume}"
            )));
        }
        let plain = |folder: &&String| {
            let parts = || folder.split('/');
            !folder.contains(['\\', ':', '\0'])
                && folder.len() <= 256
                && parts().all(|part| !part.is_empty() && !part.starts_with('.'))
        };
        if let Some(folder) = self.build.folders.iter().find(|folder| !plain(folder)) {
            return Err(Error(format!(
                "\"{folder}\" is not a folder of the project; write it like Weapons/Rifles"
            )));
        }
        self.compile_input().map(|_| ())
    }

    /// Tell a started game what the project allows: the network and the
    /// memory of scripts. A `check` has nobody to talk to.
    pub fn apply(&self, game: &mut axiom_game::runtime::GameRuntime, check: bool) {
        use axiom_game::NetworkAccess::{Alone, Forbidden, Open};
        let access = match (self.network.enabled, check) {
            (false, _) => Forbidden,
            (true, true) => Alone,
            (true, false) => Open,
        };
        game.allow_network(access, &self.product_name);
        game.set_script_memory_limit(self.script_memory_mb as usize * 1024 * 1024);
        game.set_script_operations(u64::from(self.script_operations));
        game.set_audio_voices(self.audio_voices as usize);
        game.set_sound_volumes(self.sound_volumes.clone());
    }

    /// Assign one control slot per distinct key and build the action map.
    pub fn compile_input(&self) -> Result<CompiledInput> {
        if self.input.len() > MAX_ACTIONS {
            return Err(Error(format!("at most {MAX_ACTIONS} input actions")));
        }
        let mut slots: Vec<String> = Vec::new();
        let mut actions = Vec::with_capacity(self.input.len());
        for action in &self.input {
            if action.negative.len() + action.positive.len() > MAX_BINDINGS {
                return Err(Error(format!(
                    "action {}: at most {MAX_BINDINGS} keys",
                    action.name
                )));
            }
            if action.negative.len() + action.positive.len() == 0 {
                return Err(Error(format!("action {} has no keys", action.name)));
            }
            let mut bindings = Vec::new();
            for (keys, scale) in [(&action.negative, -1.0), (&action.positive, 1.0)] {
                for key in keys {
                    if !is_control_name(key) {
                        return Err(Error(format!("unknown key {key}")));
                    }
                    let control = match slots.iter().position(|slot| slot == key) {
                        Some(index) => index,
                        None => {
                            slots.push(key.clone());
                            slots.len() - 1
                        }
                    } as u16;
                    if bindings
                        .iter()
                        .any(|binding: &Binding| binding.control == control)
                    {
                        return Err(Error(format!(
                            "action {}: key {key} is bound twice",
                            action.name
                        )));
                    }
                    bindings.push(Binding { control, scale });
                }
            }
            actions.push(Action {
                name: action.name.clone(),
                bindings,
            });
        }
        let map = ActionMap {
            version: 1,
            actions,
        };
        map.validate()
            .map_err(|_| Error("action names must be unique lower_case_words".into()))?;
        for name in axiom_input::keys::control_names() {
            if !slots.iter().any(|slot| slot == name) {
                slots.push(name.to_owned());
            }
        }
        Ok(CompiledInput { map, slots })
    }

    /// Defaults when the file does not exist.
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(SETTINGS_FILE);
        if !path.exists() {
            return Ok(Self::default());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_SETTINGS_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        if bytes.len() as u64 > MAX_SETTINGS_BYTES {
            return Err(Error("project settings exceed byte limit".into()));
        }
        let settings: Self = serde_json::from_slice(&bytes)
            .map_err(|error| Error(format!("{SETTINGS_FILE}: {error}")))?;
        settings.validate()?;
        Ok(settings)
    }

    /// Write atomically (temporary file, then rename).
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let text = serde_json::to_string_pretty(self).map_err(|error| Error(error.to_string()))?;
        let path = root.join(SETTINGS_FILE);
        let temporary = root.join(format!(".{SETTINGS_FILE}.tmp"));
        std::fs::write(&temporary, text + "\n").map_err(|error| Error(error.to_string()))?;
        std::fs::rename(&temporary, &path).map_err(|error| Error(error.to_string()))
    }

    /// A file-system-safe executable name derived from the product name.
    pub fn executable_name(&self) -> String {
        let name: String = self
            .product_name
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
            .collect();
        let name = name.trim();
        if name.is_empty() {
            "Game".into()
        } else {
            name.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_settings_default_to_sound_and_are_omitted_when_default() {
        let settings = ProjectSettings::default();
        assert!(settings.build.sound && !settings.build.development);
        assert!(!serde_json::to_string(&settings).unwrap().contains("build"));
        let parsed: ProjectSettings =
            serde_json::from_str(r#"{"build": {"development": true}}"#).unwrap();
        assert!(parsed.build.development && parsed.build.sound);
        assert!(serde_json::from_str::<ProjectSettings>(r#"{"build": {"shell": "x"}}"#).is_err());
    }

    #[test]
    fn the_network_is_off_unless_the_file_says_so() {
        let settings = ProjectSettings::default();
        assert!(!settings.network.enabled);
        assert!(!serde_json::to_string(&settings)
            .unwrap()
            .contains("network"));
        let parse = |text| serde_json::from_str::<ProjectSettings>(text);
        assert!(
            parse(r#"{"network": {"enabled": true}}"#)
                .unwrap()
                .network
                .enabled
        );
        assert!(parse(r#"{"network": {"enabled": 1}}"#).is_err());
    }

    #[test]
    fn the_memory_of_scripts_is_set_within_reason() {
        let parse = |text| serde_json::from_str::<ProjectSettings>(text).unwrap();
        let usual = ProjectSettings::default();
        assert_eq!(usual.script_memory_mb, 512);
        assert!(!serde_json::to_string(&usual).unwrap().contains("memory"));
        assert!(parse(r#"{"script_memory_mb": 2048}"#).validate().is_ok());
        for wrong in [0, 63, 8193] {
            let settings = ProjectSettings {
                script_memory_mb: wrong,
                ..Default::default()
            };
            assert!(settings.validate().is_err(), "{wrong}");
        }
        assert_eq!(
            (usual.script_operations, usual.audio_voices),
            (10_000_000, 32)
        );
        let text = r#"{"script_operations": 50000000, "audio_voices": 128}"#;
        let more: ProjectSettings = serde_json::from_str(text).unwrap();
        assert!(more.validate().is_ok());
        let again = serde_json::to_string(&more).unwrap();
        assert!(again.contains("50000000") && again.contains("128"));
        for (operations, voices) in [(1, 32), (2_000_000_000, 32), (100_000, 0), (100_000, 257)] {
            let wrong = ProjectSettings {
                script_operations: operations,
                audio_voices: voices,
                ..Default::default()
            };
            assert!(wrong.validate().is_err(), "{operations} {voices}");
        }
    }

    #[test]
    fn defaults_compile_and_round_trip() {
        let settings = ProjectSettings::default();
        let compiled = settings.compile_input().unwrap();
        assert_eq!(compiled.map.actions.len(), 4);
        assert_eq!(
            compiled.slots.len(),
            axiom_input::keys::control_names().count(),
            "every control, those of the actions first"
        );
        assert_eq!(compiled.slot("PadRB"), Some(13));
        assert_eq!(compiled.slot("A"), Some(0));
        assert!(compiled.uses_gamepads());
        let mut state = axiom_input::InputState::new(compiled.map.clone()).unwrap();
        state
            .set_control(compiled.slot("Left").unwrap(), 1.0)
            .unwrap();
        state
            .set_control(compiled.slot("Space").unwrap(), 1.0)
            .unwrap();
        state.sample().unwrap();
        assert_eq!(state.action("move_x").unwrap().value, -1.0);
        assert!(state.action("jump").unwrap().pressed);

        let root = std::env::temp_dir().join(format!("axiom-settings-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(ProjectSettings::load(&root).unwrap(), settings);
        let mut edited = settings.clone();
        edited.product_name = "Orb Run".into();
        edited
            .input
            .push(InputAction::new("dash", &[], &["Shift", "E"]));
        edited.save(&root).unwrap();
        assert_eq!(ProjectSettings::load(&root).unwrap(), edited);
        assert_eq!(edited.executable_name(), "Orb Run");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn rejects_bad_settings() {
        let bad = |edit: fn(&mut ProjectSettings)| {
            let mut settings = ProjectSettings::default();
            edit(&mut settings);
            settings.validate().is_err()
        };
        assert!(bad(|s| s.input[0].positive.push("Escape".into())));
        assert!(bad(|s| s.input[0].positive.push("A".into())));
        assert!(bad(|s| s.input[1].name = "move_x".into()));
        assert!(bad(|s| s.input[2].name = "Jump!".into()));
        assert!(bad(|s| s.input[3].positive.clear()));
        assert!(bad(|s| s.product_name = " ".into()));
        assert!(bad(|s| s.window.width = 10));
        assert!(bad(|s| s.version = 2));
    }
}
