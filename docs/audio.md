# Audio foundation (v0.22)

Axiom audio is a separate Rust crate with no rendering or model dependency. The default headless mixer requires no audio hardware. The optional output feature uses CPAL 0.15.3; Linux builds of that feature need the ALSA development package (Ubuntu: libasound2-dev). WAV decoding uses hound 3.5.1. No external sound files are needed for the example.

## Audible comparison

```sh
cargo run -p axiom-audio --features output --release --example spatial_audio
```

Use a normal, comfortable listening volume; headphones or stereo speakers are recommended. The example creates a short faded tone and resolves four emitter positions from assets/scenes/audio.json. It plays left, center, right, and far/quiet, then exits. Mono output cannot demonstrate panning. This is a standalone output demo, not an editor viewport feature.

## Native mixer

Mixer owns a bounded clip cache (32 clips and 4 million total mono samples) and 32 reusable voice slots. Host-loaded clips use zero-based stable indices; playing an occupied slot replaces that voice. Clip::from_wav/load_wav decode bounded 16 MiB WAV data, PCM integer or float, mono or stereo (downmixed), 8–192 kHz and up to 30 seconds. Clip::tone generates short faded sine waves. No streaming or compressed codecs yet. Mixer::next_frame/render produce stereo floats with linear interpolation across sample rates and a clamped master output. Default master gain is 0.3.

Source has optional world position, gain 0..1, range 0.1..1000 and looping. Listener has world position and a right-ear axis. Positional sound uses equal-power stereo pan and a linear distance fade to zero at range; nonspatial sound is centered. Source::at_node resolves a scene node's current world position, including parent transforms; call again and submit a Source update after motion. No automatic ECS schedule or persistent audio component yet. This is simple stereo spatialization, not HRTF, surround, occlusion, Doppler, or reverberation.

Command changes play/stop/source/listener/master; validation precedes mutation. Output::open takes ownership of a prepared mixer and runs it in the device callback. It accepts the default device's F32/I16/U16 format, 1..8 channels (mono downmix, first two channels for stereo, remaining silent), and 8–192 kHz. Hosts submit fixed-size commands using a bounded nonblocking queue (64 messages). Enqueue success is not playback confirmation; inspect failed() and rejected_commands(). No decoding or file reads in the callback; the sample loop has no allocations or locks. The standard library queue and invalid-command error creation are not guaranteed hard real-time. No automatic device reconnection, smoothing of live gain changes, voice stealing, streaming or limiter beyond hard clipping. All device output is opt-in.

## Model-independent reflection

The AudioPlugin exposes audio.status, master, listener, play, source, stop and advance using the same headless Mixer service. A trusted host registers clips; external commands cannot read files or open a device. audio.advance accepts 1..4096 frames, advances the mixer and reports stereo peak values and active voice count, not raw audio. The optional CLI audio feature registers a single generated clip (index 0):

```sh
cargo run -p axiom-cli --features audio -- inspect
cargo run -p axiom-cli --features audio -- serve
```

Example persistent JSONL requests:

```json
{"id":1,"method":"call","command":"audio.play","input":{"slot":0,"clip":0}}
{"id":2,"method":"call","command":"audio.advance","input":4096}
{"id":3,"method":"call","command":"audio.status","input":{}}
```

Headless service and real device adapter are separate mixer owners in this milestone; CLI commands do not control the demo's device stream. No LLM is required. Tests cover WAV conversion, generated tone bounds, interpolation, looping, spatial pan, scene transform resolution and reflected control. Hardware output must be verified manually.


## v0.37 native game audio

The optional axiom-game audio feature adds GameAudio, a headless bridge from one Game instance to its own prepared Mixer. The host supplies clips and typed Emitter (slot, clip, node, gain, range) and Cue (slot, clip, rule, gain) bindings. Slots are exclusive, clips must exist, total bindings <=32. Looping spatial emitters follow Game::node_position, including live physics; removed nodes stop their voices. The listener follows the player using the existing default world +X right axis. Newly observed named script events trigger nonspatial one-shot cues; repeated sync does not replay them. Construction skips historical events; cues with unknown rule names are inert. Legacy pickup games have no script events. Game::reset increments a reset epoch, and sync stops old voices, restarts surviving emitters and processes new events since the reset. A GameAudio instance must be used with the same Game throughout its lifetime; reconstruct it for another Game. Multiple events matching one cue in a single sync coalesce. No gain smoothing, spatial cue position, persistent audio authoring format or per-frame device synchronization yet.

Call sync at a simulation boundary; valid sync uses a fixed command array with no allocations, then render into caller-owned PCM frames at the mixer's rate. It does not change the Game, and source position validation precedes mixer updates. It is not a device callback and performs no I/O. The existing CPAL output adapter still owns a separate mixer; hardware integration of this bridge is future work. The core game without feature audio requires no audio crate. No new external dependencies. The axiom-input dependency is now dev-only for the collect example.

```powershell
cargo run -p axiom-game --features audio --release --example game_audio
````
The headless example uses bundled gate rules, generated tones, and 800 stereo frames per tick at 48 kHz. At tick 0 the key emitter starts, tick 13 stops the removed key and plays its cue, tick 83 plays the exit cue, then reset restarts the emitter. Peaks are calculated from actual mixed samples; no sound is sent to speakers by this example.

## Live device game audio (v0.46)

`axiom-game/device-audio` enables the optional CPAL adapter. `DeviceGameAudio::new` takes the prepared Mixer, original Game and emitter/cue definitions. Its bindings use the same validated packet preparation as headless GameAudio. The CPAL callback owns the only mixer. Call sync after native simulation updates; no game or rendering service is accessed by the callback.

A fixed-capacity CommandBatch holds up to 65 commands (stop-all, listener and up to 32 slot updates). Output::send remains compatible; send_batch enqueues an entire ordered packet or none. The queue holds 64 packets. The callback drains at most 64 commands plus the remainder of one packet before rendering; no packet is split across PCM rendering. Individual command failures are counted and are not transactional rollback. A successful enqueue is not proof of playback. On queue failure the game adapter does not commit its event cursor, active slots or reset epoch, allowing a later sync to retry. If the device reports failure or rejects a command, recreate the adapter with a newly prepared mixer. No automatic reconnect or hard real-time guarantee.

```powershell
cargo test -p axiom-game --features device-audio
cargo run -p axiom-game --features device-audio --release --example game_audio_device
```

The example advances the real Gate game at 60 Hz with staged input and plays a spatial tone near the key, a collection cue and an exit cue using the default output device. Use comfortable volume. The headless tests exercise the same binding logic, including a rejected-packet retry, and fixed-size batch capacity. Device output and audible behavior require physical hardware verification. No new third-party dependencies beyond the already optional CPAL.

## Standalone game audio (v0.53)

AudioDefinition is a bounded version-1 JSON sidecar: master, ordered clips (WAV paths relative to the supplied asset root or generated tones), emitter bindings and cue bindings. File paths are canonicalized and confined to the root; the existing WAV and mixer budgets apply. Both headless PCM and real device adapters use the same preparation and binding validation. The project format is unchanged; the sidecar is selected explicitly by the host. A silent player does not open a device even if compiled with audio support.

```powershell
cargo run -p axiom-project --features desktop-audio --release --example play_project -- --audio
cargo run -p axiom-project --features desktop-audio --release --example play_project -- assets edited.axiom.json assets/audio/gate.json
```

DesktopGame::with_audio owns one optional device adapter, synchronizing against the authoritative game after fixed ticks and reset. Duplicate frame stamps do not enqueue redundant commands. A full command queue is retryable without consuming event state; a disconnected or failing device returns an error instead of silently reporting success. Pause freezes game state, not the device clock; existing voices continue playing until removed or reset. No editor, model or network dependency. Tests verify the sidecar's headless PCM path; actual output and latency remain hardware checks.
