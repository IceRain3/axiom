//! The application around a game: its window, how fast it draws, shadows
//! and the clock. Scripts choose (`ctx.fullscreen = true`), the host does
//! it and keeps what was chosen on disk for the next start.
use crate::script_math::{fail, number, Outcome};
use rhai::{Array, Dynamic, Map, INT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Properties of `ctx` that are here.
pub(crate) const APP_KEYS: [&str; 13] = [
    "fullscreen",
    "window_size",
    "vsync",
    "fps_limit",
    "fps",
    "shadow_quality",
    "shadow_distance",
    "texture_quality",
    "antialiasing",
    "reflections",
    "master_volume",
    "date",
    "unix_time",
];

/// What the player chose; `None` is as the project has it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppChoices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fullscreen: Option<bool>,
    /// Pixels inside the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[u32; 2]>,
    /// Frames wait for the display.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vsync: Option<bool>,
    /// Frames a second at most, 10…1000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps_limit: Option<u32>,
    /// 0 none, 1 low, 2 as usual, 3 high.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_quality: Option<u32>,
    /// Metres from the camera, 5…1000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_distance: Option<f32>,
    /// 0 none, 1 smaller copies far away, 2 as usual, 3 the finest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture_quality: Option<u32>,
    /// Samples of each pixel at the edges: 0 none, 2, 4 or 8.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antialiasing: Option<u32>,
    /// Reflections of the picture itself: 0 none, 1 low, 2 as usual, 3 high.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reflections: Option<u32>,
    /// Of all sounds, 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master_volume: Option<f32>,
    /// Of the sounds of a group.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub group_volumes: BTreeMap<String, f32>,
    /// Keys of actions where they are not those of the project.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, crate::bindings::KeyChoice>,
}

/// The group of sounds that name no other.
pub const SOUNDS: &str = "sounds";
/// What the volume of all sounds is called among those of the groups.
pub const MASTER: &str = "master";
/// A name of a group of sounds takes this many bytes at most.
const GROUP_NAME: usize = 64;
/// Groups the file of a player's choices holds.
const GROUPS: usize = 256;

/// Whether a group of sounds may be called so.
pub fn valid_group(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= GROUP_NAME && !name.chars().any(char::is_control)
}

const WINDOW: [std::ops::RangeInclusive<u32>; 2] = [320..=16_384, 200..=16_384];
const FPS: std::ops::RangeInclusive<u32> = 10..=1000;
const QUALITY: std::ops::RangeInclusive<u32> = 0..=3;
const DISTANCE: std::ops::RangeInclusive<f32> = 5.0..=1000.0;

/// Whether there are so many samples of a pixel.
pub fn smooth(samples: &u32) -> bool {
    [0, 2, 4, 8].contains(samples)
}

impl AppChoices {
    /// Without what no script could have chosen: the file may be anything.
    fn sane(mut self) -> Self {
        let fits = |size: &[u32; 2]| size.iter().zip(&WINDOW).all(|(side, ok)| ok.contains(side));
        self.window_size = self.window_size.filter(fits);
        self.fps_limit = self.fps_limit.filter(|limit| FPS.contains(limit));
        self.shadow_quality = self.shadow_quality.filter(|level| QUALITY.contains(level));
        self.shadow_distance = self.shadow_distance.filter(|far| DISTANCE.contains(far));
        self.texture_quality = self.texture_quality.filter(|level| QUALITY.contains(level));
        self.antialiasing = self.antialiasing.filter(smooth);
        self.reflections = self.reflections.filter(|level| QUALITY.contains(level));
        let loud = |volume: &f32| (0.0..=1.0).contains(volume);
        self.master_volume = self.master_volume.filter(loud);
        self.group_volumes
            .retain(|name, volume| valid_group(name) && loud(volume));
        if self.group_volumes.len() > GROUPS {
            self.group_volumes.clear();
        }
        self.bindings.retain(|_, choice| choice.check().is_ok());
        if self.bindings.len() > axiom_input::MAX_ACTIONS {
            self.bindings.clear();
        }
        self
    }

    /// The file of the choices beside that of the saved values.
    pub fn file(saves: &Path) -> PathBuf {
        saves.with_extension("settings.json")
    }

    /// What was chosen in earlier runs; nothing when the file cannot be read.
    pub fn load(saves: &Path) -> Self {
        std::fs::read(Self::file(saves))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .unwrap_or_default()
            .sane()
    }

    /// How finely materials are sampled, 0…3.
    pub fn textures(&self) -> u32 {
        self.texture_quality.unwrap_or(2)
    }

    /// Texels on a side of a shadow map; `None`: no shadows.
    pub fn shadow_resolution(&self) -> Option<u32> {
        match self.shadow_quality.unwrap_or(2) {
            0 => None,
            1 => Some(1024),
            2 => Some(2048),
            _ => Some(4096),
        }
    }
}

#[cfg(feature = "render")]
impl AppChoices {
    /// The shadows of the scene as the player wants them.
    pub fn shadows(
        &self,
        scene: axiom_render::shadows::ShadowSettings,
    ) -> axiom_render::shadows::ShadowSettings {
        let resolution = self.shadow_resolution();
        axiom_render::shadows::ShadowSettings {
            enabled: scene.enabled && resolution.is_some(),
            distance: self.shadow_distance.unwrap_or(scene.distance),
            resolution: resolution.unwrap_or(scene.resolution),
        }
    }
}

/// The application as a running game sees it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct App {
    /// Of the scene, while nothing is chosen.
    pub antialiasing: u32,
    pub reflections: u32,
    pub chosen: AppChoices,
    /// Volumes of the project, by group and for all ([`MASTER`]).
    pub volumes: BTreeMap<String, f32>,
    /// What the window is now, told by the host.
    pub window: [u32; 2],
    pub fullscreen: bool,
    pub fps: f32,
    /// Frames and seconds counted for the next `fps`.
    counted: (u32, f64),
    /// Ticks that do not follow the clock have a date of their own, the
    /// same in every run.
    pub fixed_clock: bool,
}

impl Default for App {
    fn default() -> Self {
        Self {
            chosen: AppChoices::default(),
            volumes: BTreeMap::new(),
            window: [1280, 720],
            fullscreen: false,
            antialiasing: 4,
            reflections: 2,
            fps: 0.0,
            counted: (0, 0.0),
            fixed_clock: false,
        }
    }
}

/// Noon of the first of January 2026.
const FIXED_START: i64 = 1_767_268_800;

impl App {
    /// A frame came this long after the one before it.
    pub fn count_frame(&mut self, elapsed: f64, seen: bool) {
        if !(elapsed.is_finite() && elapsed > 0.0) {
            return;
        }
        self.counted.0 += u32::from(seen);
        self.counted.1 += elapsed;
        let (frames, seconds) = self.counted;
        if seconds >= 0.5 || (self.fps == 0.0 && seen) {
            self.fps = (f64::from(frames) / seconds) as f32;
            if seconds >= 0.5 {
                self.counted = (0, 0.0);
            }
        }
    }

    /// Seconds since 1970 and those the local time is ahead of UTC.
    fn now(&self, played: f64) -> (i64, i64) {
        if self.fixed_clock {
            return (FIXED_START + played as i64, 0);
        }
        let now = chrono::Local::now();
        (now.timestamp(), i64::from(now.offset().local_minus_utc()))
    }

    /// The volume of a group alone, without that of all sounds.
    pub fn group_volume(&self, name: &str) -> f32 {
        let chosen = self.chosen.group_volumes.get(name);
        let volume = chosen.or_else(|| self.volumes.get(name));
        volume.copied().unwrap_or(1.0)
    }

    pub fn master_volume(&self) -> f32 {
        let own = || self.volumes.get(MASTER).copied();
        self.chosen.master_volume.or_else(own).unwrap_or(1.0)
    }

    pub fn set_group_volume(&mut self, name: &str, value: &Dynamic) -> Outcome<()> {
        if !valid_group(name) || name == MASTER {
            return fail(format!(
                "a group of sounds needs a name of 1…{GROUP_NAME} letters"
            ));
        }
        let known = self.chosen.group_volumes.contains_key(name);
        if !known && self.chosen.group_volumes.len() >= GROUPS {
            return fail(format!(
                "{GROUPS} groups of sounds have volumes already; use fewer of them"
            ));
        }
        let volume = volume("the volume of a group", value)?;
        self.chosen.group_volumes.insert(name.to_owned(), volume);
        Ok(())
    }

    pub fn get(&self, key: &str, played: f64) -> Dynamic {
        match key {
            "master_volume" => Dynamic::from(self.master_volume()),
            "fullscreen" => Dynamic::from(self.chosen.fullscreen.unwrap_or(self.fullscreen)),
            "window_size" => {
                Dynamic::from(self.window.map(|side| Dynamic::from(side as f32)).to_vec())
            }
            "vsync" => Dynamic::from(self.chosen.vsync.unwrap_or(true)),
            "fps_limit" => Dynamic::from(INT::from(self.chosen.fps_limit.unwrap_or(0))),
            "fps" => Dynamic::from(self.fps),
            "shadow_quality" => Dynamic::from(INT::from(self.chosen.shadow_quality.unwrap_or(2))),
            "texture_quality" => Dynamic::from(INT::from(self.chosen.texture_quality.unwrap_or(2))),
            "antialiasing" => {
                let samples = self.chosen.antialiasing.unwrap_or(self.antialiasing);
                Dynamic::from(INT::from(samples))
            }
            "reflections" => {
                let level = self.chosen.reflections.unwrap_or(self.reflections);
                Dynamic::from(INT::from(level))
            }
            "shadow_distance" => self
                .chosen
                .shadow_distance
                .map_or(Dynamic::UNIT, Dynamic::from),
            "unix_time" => Dynamic::from(self.now(played).0),
            _ => {
                let (seconds, ahead) = self.now(played);
                date(seconds + ahead)
            }
        }
    }

    pub fn set(&mut self, key: &str, value: &Dynamic) -> Outcome<()> {
        let flag = || {
            let on = value.as_bool();
            on.or_else(|_| fail(format!("{key} must be true or false")))
        };
        let whole = |what: &str, ok: &dyn Fn(u32) -> bool| {
            // Sliders and lists give 2.0 for 2.
            let found = number(value)
                .filter(|value| value.fract() == 0.0 && *value >= 0.0)
                .map(|value| value as u32);
            match found.filter(|value| ok(*value)) {
                Some(value) => Ok(value),
                None => fail(format!("{key} must be {what}")),
            }
        };
        match key {
            "fullscreen" => {
                let on = flag()?;
                self.chosen.fullscreen = Some(on);
            }
            "vsync" => self.chosen.vsync = Some(flag()?),
            "fps_limit" => {
                let limit = whole("0 (none) or a whole number of 10…1000", &|value| {
                    value == 0 || FPS.contains(&value)
                })?;
                self.chosen.fps_limit = (limit > 0).then_some(limit);
            }
            "shadow_quality" => {
                let level = whole("0 (none), 1, 2 or 3", &|value| QUALITY.contains(&value))?;
                self.chosen.shadow_quality = Some(level);
            }
            "master_volume" => self.chosen.master_volume = Some(volume(key, value)?),
            "texture_quality" => {
                let level = whole("0 (none), 1, 2 or 3", &|value| QUALITY.contains(&value))?;
                self.chosen.texture_quality = Some(level);
            }
            "antialiasing" => {
                let samples = whole("0 (none), 2, 4 or 8", &|value| smooth(&value))?;
                self.chosen.antialiasing = Some(samples);
            }
            "reflections" => {
                let level = whole("0 (none), 1, 2 or 3", &|value| QUALITY.contains(&value))?;
                self.chosen.reflections = Some(level);
            }
            "shadow_distance" => {
                self.chosen.shadow_distance = if value.is_unit() {
                    None
                } else {
                    match number(value).filter(|far| DISTANCE.contains(far)) {
                        Some(far) => Some(far),
                        None => return fail("shadow_distance must be 5…1000 metres or ()"),
                    }
                };
            }
            "window_size" => {
                let items = value.read_lock::<Array>();
                let sides: Vec<u32> = items
                    .as_deref()
                    .into_iter()
                    .flatten()
                    .filter_map(number)
                    .zip(&WINDOW)
                    .filter(|(side, ok)| ok.contains(&(side.round() as u32)))
                    .map(|(side, _)| side.round() as u32)
                    .collect();
                let &[width, height] = &sides[..] else {
                    return fail("window_size must be [width, height] in pixels, from [320, 200]");
                };
                self.chosen.window_size = Some([width, height]);
                if !self.fullscreen {
                    self.window = [width, height];
                }
            }
            _ => return fail(format!("{key} can only be read")),
        }
        Ok(())
    }
}

fn volume(key: &str, value: &Dynamic) -> Outcome<f32> {
    match number(value).filter(|volume| (0.0..=1.0).contains(volume)) {
        Some(volume) => Ok(volume),
        None => fail(format!("{key} must be 0…1")),
    }
}

/// The parts of a moment given in local seconds since 1970.
/// The local time as it goes into the name of a file: `28.12.2026-14-35`.
pub fn time_for_name() -> String {
    chrono::Local::now().format("%d.%m.%Y-%H-%M").to_string()
}

fn date(seconds: i64) -> Dynamic {
    use chrono::{Datelike, Timelike};
    let Some(moment) = chrono::DateTime::from_timestamp(seconds, 0) else {
        return Dynamic::UNIT;
    };
    let mut map = Map::new();
    for (name, value) in [
        ("year", INT::from(moment.year())),
        ("month", INT::from(moment.month())),
        ("day", INT::from(moment.day())),
        ("hour", INT::from(moment.hour())),
        ("minute", INT::from(moment.minute())),
        ("second", INT::from(moment.second())),
        ("weekday", INT::from(moment.weekday().number_from_monday())),
    ] {
        map.insert(name.into(), Dynamic::from(value));
    }
    Dynamic::from(map)
}

/// Keeps frames apart for `fps_limit`.
#[derive(Debug, Default)]
pub struct Pace {
    next: Option<std::time::Instant>,
}

impl Pace {
    /// How long to wait at `now` before the next frame. A late frame does
    /// not make the ones after it come faster.
    pub fn wait(&mut self, now: std::time::Instant, limit: Option<u32>) -> Duration {
        self.wait_at(now, limit.map(f64::from))
    }

    /// [`Self::wait`] with a rate that need not be whole.
    pub fn wait_at(&mut self, now: std::time::Instant, limit: Option<f64>) -> Duration {
        let Some(limit) = limit.filter(|limit| *limit > 0.0) else {
            self.next = None;
            return Duration::ZERO;
        };
        let step = Duration::from_secs_f64(1.0 / limit);
        let due = self.next.filter(|due| *due + step > now).unwrap_or(now);
        self.next = Some(due + step);
        due.saturating_duration_since(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_tests::{game_with, scene, script, steps, text};

    #[test]
    fn scripts_choose_and_the_choice_outlives_a_restart() {
        let source = r#"fn update(ctx) {
            if ctx.frame == 1 {
                ctx.state.was = [ctx.fullscreen, ctx.vsync, ctx.fps_limit, ctx.shadow_quality, ctx.shadow_distance];
                ctx.fullscreen = true; ctx.vsync = false; ctx.fps_limit = 144;
                ctx.shadow_quality = 3.0; ctx.shadow_distance = 200; ctx.window_size = [1600, 900];
                ctx.state.now = [ctx.fullscreen, ctx.vsync, ctx.fps_limit, ctx.shadow_quality, ctx.shadow_distance, ctx.window_size];
                ctx.state.was.push(ctx.texture_quality); ctx.texture_quality = 0;
                ctx.state.now.push(ctx.texture_quality);
                ctx.state.was.push(ctx.antialiasing); ctx.antialiasing = 8;
                ctx.state.now.push(ctx.antialiasing);
                ctx.state.was.push(ctx.reflections); ctx.reflections = 1; ctx.state.now.push(ctx.reflections);
                ctx.state.why = "";
                ctx.state.loud = [ctx.master_volume, ctx.group_volume("music")];
                ctx.master_volume = 0.5; ctx.set_group_volume("music", 0.25);
                ctx.state.loud += [ctx.master_volume, ctx.group_volume("music"), ctx.group_volume("voice")];
                for change in [|c| c.master_volume = 2, |c| c.set_group_volume("music", -1), |c| c.set_group_volume(" ", 1)] {
                    try { change.call(ctx); } catch (error) { ctx.state.why += error + "; "; }
                }
                for change in [|c| c.fps_limit = 5, |c| c.texture_quality = 4, |c| c.antialiasing = 3, |c| c.reflections = 5, |c| c.shadow_quality = 1.5, |c| c.shadow_distance = 2,
                    |c| c.window_size = [10, 10], |c| c.window_size = [800], |c| c.vsync = 1, |c| c.fps = 60] {
                    try { change.call(ctx); } catch (error) { ctx.state.why += error + "; "; }
                }
            }
            ctx.state.date = ctx.date; ctx.state.unix = ctx.unix_time;
        }"#;
        let places = [(1, "Main", None, [0.0; 3])];
        let mut game = game_with(
            &scene(&places),
            vec![],
            &[script(1, "Main", source)],
            |_| Ok(()),
        );
        game.set_wait_for_background(true);
        steps(&mut game, 2);
        assert_eq!(text(&game, 1, "was"), "[false, true, 0, 2, (), 2, 4, 2]");
        assert_eq!(
            text(&game, 1, "now"),
            "[true, false, 144, 3, 200.0, [1600.0, 900.0], 0, 8, 1]"
        );
        let why = text(&game, 1, "why");
        assert_eq!(text(&game, 1, "loud"), "[1.0, 1.0, 0.5, 0.25, 1.0]");
        for (group, volume) in [("music", 0.125), ("sounds", 0.5)] {
            assert_eq!(game.sound_volume(group), volume);
        }
        for key in [
            "master_volume",
            "the volume of a group",
            "fps_limit",
            "shadow_quality",
            "shadow_distance",
            "texture_quality",
            "antialiasing",
            "reflections",
            "window_size",
            "vsync",
        ] {
            assert!(why.contains(&format!("{key} must be")), "{key}: {why}");
        }
        assert!(why.contains("fps"), "{why}");
        assert_eq!(text(&game, 1, "unix"), FIXED_START.to_string());
        assert!(text(&game, 1, "date").contains("\"year\": 2026"));
        let chosen = game.app_choices().clone();
        game.reset().unwrap();
        assert_eq!(game.app_choices(), &chosen);
        assert_eq!(
            (chosen.fps_limit, chosen.window_size),
            (Some(144), Some([1600, 900]))
        );
    }

    #[test]
    fn choices_are_kept_and_a_strange_file_does_no_harm() {
        let saves =
            std::env::temp_dir().join(format!("axiom-app-{}/saves.json", std::process::id()));
        assert_eq!(AppChoices::load(&saves), AppChoices::default());
        let chosen = AppChoices {
            vsync: Some(false),
            window_size: Some([1600, 900]),
            ..Default::default()
        };
        crate::save_file(&AppChoices::file(&saves), &chosen).unwrap();
        assert_eq!(AppChoices::load(&saves), chosen);
        let file = AppChoices::file(&saves);
        std::fs::write(
            &file,
            r#"{"vsync": false, "fps_limit": 1, "window_size": [1, 99999], "new": 1}"#,
        )
        .unwrap();
        let kept = AppChoices {
            vsync: Some(false),
            ..Default::default()
        };
        assert_eq!(AppChoices::load(&saves), kept);
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(AppChoices::load(&saves), AppChoices::default());
        std::fs::remove_dir_all(saves.parent().unwrap()).unwrap();
    }

    #[test]
    fn frames_are_counted_and_kept_apart() {
        let mut app = App::default();
        for _ in 0..120 {
            app.count_frame(0.01, true);
        }
        assert!((app.fps - 100.0).abs() < 1.0, "{}", app.fps);
        let start = std::time::Instant::now();
        let mut pace = Pace::default();
        assert_eq!(pace.wait(start, None), Duration::ZERO);
        // Frames that take no time wait for a hundredth each.
        let mut now = start;
        for _ in 0..50 {
            now += pace.wait(now, Some(100));
        }
        let took = now.duration_since(start).as_secs_f64();
        assert!((took - 0.49).abs() < 0.001, "{took}");
        // After a long one the next do not hurry.
        now += Duration::from_secs(1);
        assert_eq!(pace.wait(now, Some(100)), Duration::ZERO);
        assert!(pace.wait(now, Some(100)) > Duration::from_millis(9));
    }
}
