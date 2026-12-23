//! Video Players, Playable Directors (timelines) and UI Documents while the
//! game runs: playback clocks, what timelines show, play and signal, and
//! the text and visibility scripts give UI elements. Frames are decoded
//! and drawn by the hosts (see `desktop`), which read the clocks here.
use crate::behaviors::{CallArgument, ScriptCall, SoundRequest};
use crate::effects::{DirectorSettings, DirectorWrap, EffectComponents, TrackKind, VideoSettings};
use std::collections::{BTreeMap, BTreeSet};

/// Requests of behavior scripts (`ctx.play_video = true`…).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaRequest {
    PlayVideo,
    PauseVideo,
    StopVideo,
    PlayTimeline,
    PauseTimeline,
    StopTimeline,
}

/// A clock of a Video Player or a Playable Director.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Playback {
    /// Seconds into the clip or timeline.
    pub time: f32,
    pub playing: bool,
    /// Seconds (0 when unknown).
    pub length: f32,
}

#[derive(Debug, Clone)]
struct Video {
    settings: VideoSettings,
    clock: Playback,
    /// Played and not stopped since: there is a frame to show.
    shown: bool,
}

#[derive(Debug, Clone)]
struct Director {
    settings: DirectorSettings,
    clock: Playback,
    /// Time of the previous evaluation (markers between it and now fire).
    last: f32,
    /// Audio clips sounding (track, clip).
    sounding: BTreeSet<(usize, usize)>,
}

/// Script changes to a UI Document's elements.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocumentState {
    /// Text of elements by name.
    pub texts: BTreeMap<String, String>,
    /// Shown (true) or hidden (false) elements by name.
    pub shown: BTreeMap<String, bool>,
    /// Values of Progress Bars and Toggles (1 checked, 0 not) by name.
    pub values: BTreeMap<String, f32>,
}

/// A script's changes to its object's UI Document (`ctx.ui_text`,
/// `ctx.ui_show`, `ctx.ui_value`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocumentEdit {
    pub texts: Vec<(String, String)>,
    pub shown: Vec<(String, bool)>,
    pub values: Vec<(String, f32)>,
}

/// Most UI element overrides kept per document.
pub const MAX_UI_OVERRIDES: usize = 256;

#[derive(Debug, Clone, Default)]
pub struct MediaRuntime {
    videos: BTreeMap<u32, Video>,
    directors: BTreeMap<u32, Director>,
    documents: BTreeMap<u32, DocumentState>,
    /// Objects an Activation track hides now.
    hidden: BTreeSet<u32>,
    calls: Vec<ScriptCall>,
    sounds: Vec<SoundRequest>,
    /// (object, clip name, clip time) for Animation tracks this step.
    poses: Vec<(u32, String, f32)>,
}

impl MediaRuntime {
    /// From the scene's components; `lengths` are the clips' durations
    /// (seconds) by path.
    pub fn new(components: &EffectComponents, lengths: &BTreeMap<String, f32>) -> Self {
        let mut media = Self {
            videos: components
                .video_players
                .iter()
                .map(|(&id, settings)| {
                    (
                        id,
                        Video {
                            settings: settings.clone(),
                            clock: Playback {
                                length: lengths.get(&settings.clip).copied().unwrap_or(0.0),
                                ..Playback::default()
                            },
                            shown: false,
                        },
                    )
                })
                .collect(),
            directors: components
                .directors
                .iter()
                .map(|(&id, settings)| {
                    (
                        id,
                        Director {
                            clock: Playback {
                                length: settings.duration(),
                                ..Playback::default()
                            },
                            settings: settings.clone(),
                            last: 0.0,
                            sounding: BTreeSet::new(),
                        },
                    )
                })
                .collect(),
            documents: components
                .ui_documents
                .keys()
                .map(|&id| (id, DocumentState::default()))
                .collect(),
            ..Self::default()
        };
        media.reset();
        media
    }

    pub fn is_empty(&self) -> bool {
        self.videos.is_empty() && self.directors.is_empty() && self.documents.is_empty()
    }

    /// Back to the start: play-on-awake players and directors run.
    pub fn reset(&mut self) {
        self.restart_where(|_| true);
        self.hidden.clear();
        self.calls.clear();
        self.sounds.clear();
        self.poses.clear();
    }

    /// Take the players and documents of other objects in.
    pub fn absorb(&mut self, other: Self) {
        self.videos.extend(other.videos);
        self.directors.extend(other.directors);
        self.documents.extend(other.documents);
    }

    /// Take out what is on the objects `mine` accepts.
    pub fn split(&mut self, mine: impl Fn(u32) -> bool) -> Self {
        fn part<T>(map: &mut BTreeMap<u32, T>, mine: impl Fn(u32) -> bool) -> BTreeMap<u32, T> {
            let (out, kept) = std::mem::take(map)
                .into_iter()
                .partition(|(id, _)| mine(*id));
            *map = kept;
            out
        }
        self.hidden.retain(|id| !mine(*id));
        Self {
            videos: part(&mut self.videos, &mine),
            directors: part(&mut self.directors, &mine),
            documents: part(&mut self.documents, &mine),
            ..Self::default()
        }
    }

    /// Back to the start for the objects `filter` accepts.
    pub fn restart_where(&mut self, filter: impl Fn(u32) -> bool) {
        for (_, video) in self.videos.iter_mut().filter(|(id, _)| filter(**id)) {
            video.clock.time = 0.0;
            video.clock.playing = video.settings.play_on_awake && !video.settings.clip.is_empty();
            video.shown = video.clock.playing;
        }
        for (_, director) in self.directors.iter_mut().filter(|(id, _)| filter(**id)) {
            director.clock.time = director.settings.initial_time;
            director.clock.playing = false;
            director.sounding.clear();
            if director.settings.play_on_awake {
                director.play();
            }
        }
        for (_, document) in self.documents.iter_mut().filter(|(id, _)| filter(**id)) {
            *document = DocumentState::default();
        }
    }

    pub fn video(&self, id: u32) -> Option<Playback> {
        self.videos.get(&id).map(|video| video.clock)
    }

    /// Whether a video plays, is paused or at its end (not stopped).
    pub fn video_shown(&self, id: u32) -> bool {
        self.videos.get(&id).is_some_and(|video| video.shown)
    }

    pub fn director(&self, id: u32) -> Option<Playback> {
        self.directors.get(&id).map(|director| director.clock)
    }

    pub fn document(&self, id: u32) -> Option<&DocumentState> {
        self.documents.get(&id)
    }

    /// Hidden by an Activation track now.
    pub fn hidden(&self) -> &BTreeSet<u32> {
        &self.hidden
    }

    pub fn apply(&mut self, node: u32, request: MediaRequest) {
        match request {
            MediaRequest::PlayVideo | MediaRequest::PauseVideo | MediaRequest::StopVideo => {
                let Some(video) = self.videos.get_mut(&node) else {
                    return;
                };
                match request {
                    MediaRequest::PlayVideo => {
                        if video.clock.length > 0.0 && video.clock.time >= video.clock.length {
                            video.clock.time = 0.0;
                        }
                        video.clock.playing = !video.settings.clip.is_empty();
                        video.shown = video.clock.playing;
                    }
                    MediaRequest::PauseVideo => video.clock.playing = false,
                    _ => {
                        video.clock.playing = false;
                        video.clock.time = 0.0;
                        video.shown = false;
                    }
                }
            }
            _ => {
                let Some(director) = self.directors.get_mut(&node) else {
                    return;
                };
                match request {
                    MediaRequest::PlayTimeline => {
                        if !director.clock.playing {
                            director.play();
                        }
                    }
                    MediaRequest::PauseTimeline => director.clock.playing = false,
                    _ => {
                        director.stop(&mut self.sounds);
                        director.clock.time = director.settings.initial_time;
                    }
                }
            }
        }
    }

    /// A script's text and visibility changes to its object's UI Document.
    pub fn edit_document(&mut self, node: u32, edit: DocumentEdit) {
        let DocumentEdit {
            texts,
            shown,
            values,
        } = edit;
        let Some(document) = self.documents.get_mut(&node) else {
            return;
        };
        for (name, value) in values {
            if document.values.len() < MAX_UI_OVERRIDES || document.values.contains_key(&name) {
                document.values.insert(name, value);
            }
        }
        for (name, text) in texts {
            if document.texts.len() < MAX_UI_OVERRIDES || document.texts.contains_key(&name) {
                document.texts.insert(name, text);
            }
        }
        for (name, on) in shown {
            if document.shown.len() < MAX_UI_OVERRIDES || document.shown.contains_key(&name) {
                document.shown.insert(name, on);
            }
        }
    }

    /// A click on a UI Document's element: `on_click(ctx, name)` for the
    /// document object's scripts. A Toggle (`toggle`: its current value)
    /// flips first.
    pub fn click(&mut self, node: u32, element: &str, toggle: Option<bool>) {
        let Some(document) = self.documents.get_mut(&node) else {
            return;
        };
        if let Some(checked) = toggle {
            if document.values.len() < MAX_UI_OVERRIDES || document.values.contains_key(element) {
                document
                    .values
                    .insert(element.to_owned(), if checked { 0.0 } else { 1.0 });
            }
        }
        if self.calls.len() < 64 {
            self.calls.push(ScriptCall {
                node,
                function: "on_click".into(),
                argument: CallArgument::Text(element.chars().take(128).collect()),
            });
        }
    }

    /// Advance the clocks by `dt` seconds and evaluate the timelines.
    /// Only objects `alive` accepts play.
    pub fn step(&mut self, dt: f32, alive: &dyn Fn(u32) -> bool) {
        for (_, video) in self.videos.iter_mut().filter(|(id, _)| alive(**id)) {
            let clock = &mut video.clock;
            if !clock.playing {
                continue;
            }
            clock.time += dt * video.settings.playback_speed;
            if clock.length > 0.0 && clock.time >= clock.length {
                if video.settings.looping {
                    clock.time %= clock.length;
                } else {
                    clock.time = clock.length;
                    clock.playing = false;
                }
            }
        }
        self.hidden.clear();
        self.poses.clear();
        for (&id, director) in &mut self.directors {
            if !director.clock.playing || !alive(id) {
                continue;
            }
            let length = director.clock.length;
            let mut time = director.clock.time + dt;
            let mut wrapped = false;
            if time >= length {
                match director.settings.wrap {
                    DirectorWrap::Loop if length > 0.0 => {
                        // Markers up to the end fire, then from the start.
                        director.evaluate(id, length + 1e-4, &mut self.calls, &mut self.sounds);
                        time %= length;
                        director.last = -1e-4;
                        wrapped = true;
                    }
                    DirectorWrap::Hold | DirectorWrap::Loop => time = length,
                    DirectorWrap::None => {
                        director.evaluate(id, length + 1e-4, &mut self.calls, &mut self.sounds);
                        director.stop(&mut self.sounds);
                        director.clock.time = 0.0;
                        continue;
                    }
                }
            }
            let _ = wrapped;
            director.evaluate(id, time, &mut self.calls, &mut self.sounds);
            director.clock.time = time;
            director.pose(&mut self.hidden, &mut self.poses);
        }
    }

    /// Script calls (timeline signals, UI clicks) since the last call.
    pub fn take_calls(&mut self) -> Vec<ScriptCall> {
        std::mem::take(&mut self.calls)
    }

    /// Audio Source requests of Audio tracks since the last call.
    pub fn take_sounds(&mut self) -> Vec<SoundRequest> {
        std::mem::take(&mut self.sounds)
    }

    /// Animation track poses of this step: (object, clip name, time).
    pub fn poses(&self) -> &[(u32, String, f32)] {
        &self.poses
    }
}

impl Director {
    fn play(&mut self) {
        // Even an empty or markers-only timeline runs once (its markers
        // at 0 fire).
        self.clock.playing = true;
        self.last = self.clock.time - 1e-4;
    }

    fn stop(&mut self, sounds: &mut Vec<SoundRequest>) {
        self.clock.playing = false;
        for (track, _) in std::mem::take(&mut self.sounding) {
            if let Some(node) = self.settings.tracks[track].target {
                sounds.push(SoundRequest { node, play: false });
            }
        }
    }

    /// Fire markers and start or stop sounds between `last` and `time`.
    fn evaluate(
        &mut self,
        id: u32,
        time: f32,
        calls: &mut Vec<ScriptCall>,
        sounds: &mut Vec<SoundRequest>,
    ) {
        let last = self.last;
        let crossed = |at: f32| last < at && at <= time;
        for (index, track) in self.settings.tracks.iter().enumerate() {
            if track.muted {
                continue;
            }
            for (slot, clip) in track.clips.iter().enumerate() {
                match track.kind {
                    TrackKind::Signal if crossed(clip.start) && calls.len() < 64 => {
                        calls.push(ScriptCall {
                            node: id,
                            function: "on_signal".into(),
                            argument: CallArgument::Text(clip.name.clone()),
                        });
                    }
                    TrackKind::Audio => {
                        let Some(node) = track.target else {
                            continue;
                        };
                        let end = clip.start + clip.duration;
                        let inside = clip.start <= time && time < end;
                        if inside && !self.sounding.contains(&(index, slot)) {
                            self.sounding.insert((index, slot));
                            sounds.push(SoundRequest { node, play: true });
                        } else if !inside && self.sounding.remove(&(index, slot)) {
                            sounds.push(SoundRequest { node, play: false });
                        }
                    }
                    _ => {}
                }
            }
        }
        self.last = time;
    }

    /// What Activation and Animation tracks show at the current time.
    fn pose(&self, hidden: &mut BTreeSet<u32>, poses: &mut Vec<(u32, String, f32)>) {
        let time = self.clock.time;
        for track in self.settings.tracks.iter().filter(|track| !track.muted) {
            let Some(target) = track.target else {
                continue;
            };
            let current = track
                .clips
                .iter()
                .find(|clip| clip.start <= time && time < clip.start + clip.duration.max(1e-4));
            match track.kind {
                TrackKind::Activation => {
                    // At the very end of a held timeline the last clip stays.
                    let held = self.settings.wrap == DirectorWrap::Hold
                        && time >= self.clock.length
                        && track
                            .clips
                            .iter()
                            .any(|clip| clip.start + clip.duration >= self.clock.length);
                    if current.is_none() && !held {
                        hidden.insert(target);
                    }
                }
                TrackKind::Animation => {
                    if let Some(clip) = current {
                        poses.push((target, clip.name.clone(), time - clip.start));
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{TimelineClip, TimelineTrack};

    fn clip(start: f32, duration: f32, name: &str) -> TimelineClip {
        TimelineClip {
            start,
            duration,
            name: name.into(),
        }
    }

    fn components() -> EffectComponents {
        let mut components = EffectComponents::default();
        components.directors.insert(
            1,
            DirectorSettings {
                tracks: vec![
                    TimelineTrack {
                        kind: TrackKind::Activation,
                        target: Some(5),
                        clips: vec![clip(1.0, 1.0, "")],
                        ..Default::default()
                    },
                    TimelineTrack {
                        kind: TrackKind::Signal,
                        clips: vec![clip(0.0, 0.0, "begin"), clip(1.5, 0.0, "boom")],
                        ..Default::default()
                    },
                    TimelineTrack {
                        kind: TrackKind::Audio,
                        target: Some(6),
                        clips: vec![clip(0.5, 0.5, "")],
                        ..Default::default()
                    },
                    TimelineTrack {
                        kind: TrackKind::Animation,
                        target: Some(7),
                        clips: vec![clip(2.0, 1.0, "Wave")],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        );
        components.video_players.insert(
            2,
            VideoSettings {
                clip: "Video/intro.avi".into(),
                looping: false,
                ..Default::default()
            },
        );
        components
            .ui_documents
            .insert(3, crate::effects::UiDocumentSettings::default());
        components
    }

    fn names(calls: &[ScriptCall]) -> Vec<String> {
        calls
            .iter()
            .map(|call| match &call.argument {
                CallArgument::Text(text) => format!("{}:{text}", call.function),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn timelines_show_play_sound_and_signal_over_time() {
        let lengths = BTreeMap::from([("Video/intro.avi".to_owned(), 1.0)]);
        let mut media = MediaRuntime::new(&components(), &lengths);
        assert_eq!(media.director(1).unwrap().length, 3.0);
        let dt = 0.25;
        media.step(dt, &|_| true);
        assert!(media.hidden().contains(&5));
        assert_eq!(names(&media.take_calls()), ["on_signal:begin"]);
        let mut sounds = Vec::new();
        let mut signals = Vec::new();
        let mut shown_at = None;
        let mut posed = None;
        for step in 2..=12 {
            media.step(dt, &|_| true);
            sounds.extend(media.take_sounds());
            signals.extend(names(&media.take_calls()));
            if shown_at.is_none() && !media.hidden().contains(&5) {
                shown_at = Some(step as f32 * dt);
            }
            if let Some((node, clip, time)) = media.poses().first() {
                posed.get_or_insert((*node, clip.clone(), *time));
            }
        }
        assert_eq!(shown_at, Some(1.0));
        assert_eq!(signals, ["on_signal:boom"]);
        assert_eq!(
            sounds,
            [
                SoundRequest {
                    node: 6,
                    play: true
                },
                SoundRequest {
                    node: 6,
                    play: false
                }
            ]
        );
        assert_eq!(posed, Some((7, "Wave".to_owned(), 0.0)));
        // Wrap None: the timeline stops and lets go at its end.
        assert!(!media.director(1).unwrap().playing);
        assert!(media.hidden().is_empty());
        media.apply(1, MediaRequest::PlayTimeline);
        media.step(dt, &|_| true);
        assert!(media.director(1).unwrap().playing);
        media.apply(1, MediaRequest::StopTimeline);
        assert_eq!(media.director(1).unwrap().time, 0.0);
    }

    #[test]
    fn videos_advance_stop_at_the_end_and_obey_scripts() {
        let lengths = BTreeMap::from([("Video/intro.avi".to_owned(), 1.0)]);
        let mut media = MediaRuntime::new(&components(), &lengths);
        assert!(media.video(2).unwrap().playing);
        for _ in 0..3 {
            media.step(0.25, &|_| true);
        }
        assert_eq!(media.video(2).unwrap().time, 0.75);
        media.apply(2, MediaRequest::PauseVideo);
        media.step(0.25, &|_| true);
        assert_eq!(media.video(2).unwrap().time, 0.75);
        media.apply(2, MediaRequest::PlayVideo);
        media.step(0.5, &|_| true);
        let clock = media.video(2).unwrap();
        assert!(!clock.playing && clock.time == 1.0);
        media.apply(2, MediaRequest::PlayVideo);
        assert_eq!(media.video(2).unwrap().time, 0.0);
        media.apply(2, MediaRequest::StopVideo);
        assert!(!media.video(2).unwrap().playing);
        // Unknown objects are ignored.
        media.apply(9, MediaRequest::PlayVideo);
    }

    #[test]
    fn documents_keep_script_changes_and_queue_clicks() {
        let mut media = MediaRuntime::new(&components(), &BTreeMap::new());
        media.edit_document(
            3,
            DocumentEdit {
                texts: vec![("score".into(), "10".into())],
                shown: vec![("menu".into(), false)],
                values: vec![("hp".into(), 0.5)],
            },
        );
        media.edit_document(
            4,
            DocumentEdit {
                texts: vec![("x".into(), "y".into())],
                ..Default::default()
            },
        );
        let document = media.document(3).unwrap();
        assert_eq!(document.texts["score"], "10");
        assert!(!document.shown["menu"]);
        assert_eq!(document.values["hp"], 0.5);
        media.click(3, "start", None);
        media.click(3, "music", Some(true));
        media.click(4, "nope", None);
        assert_eq!(
            names(&media.take_calls()),
            ["on_click:start", "on_click:music"]
        );
        assert_eq!(media.document(3).unwrap().values["music"], 0.0);
        media.reset();
        assert!(media.document(3).unwrap().texts.is_empty());
    }
}
