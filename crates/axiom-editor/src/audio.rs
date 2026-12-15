//! Editor sound: Play-mode Audio Sources and Inspector clip previews.
//!
//! The device stream and clip decoding live on one audio thread, so the UI
//! never blocks on decoding and the session stays `Send + Sync`. The UI
//! keeps the scene bindings (`SceneAudio`) and sends bounded command
//! batches each frame. Without an output device everything stays silent
//! and the reason is reported once.
use axiom_audio::output::Output;
use axiom_audio::{Clip, Command, CommandBatch, Listener, Source};
use axiom_core::{Error, Result};
use axiom_game::audio::{SceneAudio, SceneListener, SceneSource};
use axiom_game::Game;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

enum Request {
    /// Decode the clips and open a stream for a Play session.
    Play {
        session: u64,
        root: PathBuf,
        clips: Vec<String>,
    },
    Batch {
        session: u64,
        batch: Box<CommandBatch>,
    },
    /// Close the Play stream.
    Stop,
    /// Play one clip (non-spatial) for the Inspector.
    Preview {
        node: u32,
        root: PathBuf,
        clip: String,
        source: Source,
    },
    StopPreview,
}

#[derive(Default)]
struct Shared {
    /// A Play stream is open: its session and clip lengths in seconds.
    ready: Option<(u64, Vec<f64>)>,
    /// Problems to report (no device, a clip that fails to decode).
    errors: Vec<String>,
    /// The previewed object and when its clip ends.
    preview: Option<(u32, Option<Instant>)>,
}

#[derive(Default)]
pub struct EditorAudio {
    requests: OnceLock<Sender<Request>>,
    shared: Arc<Mutex<Shared>>,
    /// Bindings of the running game, once its clips are decoded.
    scene: Option<SceneAudio>,
    /// Sources of the running game until the stream is ready.
    pending: Option<(Vec<SceneSource>, SceneListener)>,
    session: u64,
    clock: Option<Instant>,
}

impl EditorAudio {
    fn send(&self, request: Request) {
        let sender = self.requests.get_or_init(|| {
            let (sender, receiver) = channel();
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("axiom-audio".into())
                .spawn(move || run(receiver, shared));
            if let Err(error) = spawned {
                self.report(format!("audio thread: {error}"));
            }
            sender
        });
        let _ = sender.send(request);
    }

    fn report(&self, text: String) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.errors.push(text);
        }
    }

    /// Problems since the last call (for the Console).
    pub fn take_errors(&self) -> Vec<String> {
        self.shared
            .lock()
            .map(|mut shared| std::mem::take(&mut shared.errors))
            .unwrap_or_default()
    }

    /// Start the scene's sources for a Play session (decoding runs on the
    /// audio thread; sources start when it is done).
    pub fn start(
        &mut self,
        root: PathBuf,
        clips: Vec<String>,
        sources: Vec<SceneSource>,
        listener: SceneListener,
    ) {
        self.stop();
        self.stop_preview();
        if sources.is_empty() {
            return;
        }
        self.session += 1;
        self.pending = Some((sources, listener));
        self.clock = Some(Instant::now());
        self.send(Request::Play {
            session: self.session,
            root,
            clips,
        });
    }

    /// Once per frame while playing: script requests, 3D positions and the
    /// listener (the game camera).
    pub fn update(&mut self, game: &Game, listener: Listener, paused: bool) {
        let requests = game.drain_sound_requests();
        if self.scene.is_none() {
            let ready = self
                .shared
                .lock()
                .ok()
                .and_then(|shared| shared.ready.clone())
                .filter(|(session, _)| *session == self.session);
            if let (Some((_, lengths)), Some((sources, listener))) = (ready, self.pending.take()) {
                match SceneAudio::new(lengths, sources).and_then(|mut scene| {
                    scene.set_listener(listener)?;
                    Ok(scene)
                }) {
                    Ok(scene) => self.scene = Some(scene),
                    Err(error) => self.report(error.0),
                }
            }
        }
        let (Some(scene), Some(clock)) = (&mut self.scene, self.clock) else {
            return;
        };
        scene.set_paused(paused);
        let now = clock.elapsed().as_secs_f64();
        match scene.update(game, listener, &requests, now) {
            Ok(batch) => {
                let session = self.session;
                self.send(Request::Batch {
                    session,
                    batch: Box::new(batch),
                });
            }
            Err(error) => self.report(error.0),
        }
    }

    /// End the Play session's sound.
    pub fn stop(&mut self) {
        if self.scene.take().is_some() || self.pending.take().is_some() {
            self.send(Request::Stop);
        }
        if let Ok(mut shared) = self.shared.lock() {
            shared.ready = None;
        }
    }

    pub fn playing(&self) -> bool {
        self.scene.is_some() || self.pending.is_some()
    }

    /// Play an object's clip once in the editor (Inspector ▶).
    pub fn preview(&mut self, node: u32, root: PathBuf, clip: String, source: Source) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.preview = Some((node, None));
        }
        self.send(Request::Preview {
            node,
            root,
            clip,
            source,
        });
    }

    pub fn stop_preview(&mut self) {
        let previewing = self
            .shared
            .lock()
            .map(|mut shared| shared.preview.take().is_some())
            .unwrap_or(false);
        if previewing {
            self.send(Request::StopPreview);
        }
    }

    /// The object whose clip is being previewed now.
    pub fn previewing(&self) -> Option<u32> {
        let shared = self.shared.lock().ok()?;
        let (node, end) = shared.preview?;
        end.is_none_or(|end| Instant::now() < end).then_some(node)
    }
}

/// Decoded clips by path, refreshed when the file changes.
#[derive(Default)]
struct Cache {
    clips: HashMap<PathBuf, (Option<SystemTime>, u64, Clip)>,
}

impl Cache {
    fn load(&mut self, root: &std::path::Path, clip: &str) -> Result<Clip> {
        let path = axiom_project::Project::audio_asset_path(root, clip)?;
        let metadata = std::fs::metadata(&path).map_err(|error| Error(error.to_string()))?;
        let stamp = (metadata.modified().ok(), metadata.len());
        if let Some((modified, len, clip)) = self.clips.get(&path) {
            if (*modified, *len) == stamp {
                return Ok(clip.clone());
            }
        }
        let decoded = Clip::load(&path).map_err(|error| Error(format!("{clip}: {}", error.0)))?;
        // Keep the cache bounded: a fresh start when it grows large.
        if self.clips.len() >= 64 {
            self.clips.clear();
        }
        self.clips.insert(path, (stamp.0, stamp.1, decoded.clone()));
        Ok(decoded)
    }
}

fn run(requests: Receiver<Request>, shared: Arc<Mutex<Shared>>) {
    let mut cache = Cache::default();
    let mut play: Option<(u64, Output)> = None;
    let mut preview: Option<Output> = None;
    let report = |text: String| {
        if let Ok(mut shared) = shared.lock() {
            shared.errors.push(text);
        }
    };
    while let Ok(request) = requests.recv() {
        match request {
            Request::Play {
                session,
                root,
                clips,
            } => {
                play = None;
                let opened = clips
                    .iter()
                    .map(|clip| cache.load(&root, clip))
                    .collect::<Result<Vec<_>>>()
                    .and_then(|clips| {
                        let lengths = clips.iter().map(|clip| f64::from(clip.seconds())).collect();
                        Ok((lengths, Output::open(SceneAudio::mixer(clips)?)?))
                    });
                match opened {
                    Ok((lengths, output)) => {
                        play = Some((session, output));
                        if let Ok(mut shared) = shared.lock() {
                            shared.ready = Some((session, lengths));
                        }
                    }
                    Err(error) => report(format!("Звук недоступен: {}", error.0)),
                }
            }
            Request::Batch { session, batch } => {
                if let Some((current, output)) = &play {
                    if *current == session {
                        // A full queue drops one frame of updates.
                        let _ = output.try_send_batch(&batch);
                    }
                }
            }
            Request::Stop => play = None,
            Request::Preview {
                node,
                root,
                clip,
                source,
            } => {
                preview = None;
                let opened = cache.load(&root, &clip).and_then(|clip| {
                    let seconds = f64::from(clip.seconds()) / f64::from(source.pitch);
                    let output = Output::open(SceneAudio::mixer(vec![clip])?)?;
                    output.send(Command::Play {
                        slot: 0,
                        clip: 0,
                        source,
                    })?;
                    Ok((seconds, output))
                });
                match opened {
                    Ok((seconds, output)) => {
                        preview = Some(output);
                        let end = (!source.looping)
                            .then(|| Instant::now() + std::time::Duration::from_secs_f64(seconds));
                        if let Ok(mut shared) = shared.lock() {
                            shared.preview = Some((node, end));
                        }
                    }
                    Err(error) => {
                        if let Ok(mut shared) = shared.lock() {
                            shared.preview = None;
                        }
                        report(format!("Звук недоступен: {}", error.0));
                    }
                }
            }
            Request::StopPreview => preview = None,
        }
    }
    drop(preview);
}
