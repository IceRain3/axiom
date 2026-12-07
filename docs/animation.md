# Transform animation (v0.23)

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/animation.json --animation assets/animations/demo.json --ibl
```

The Animation window opens automatically. Play clip starts a four-second loop with an orbiting sphere, bouncing/rotating pyramid and changing sphere scale. Pause freezes the pose; Time scrubs the clip and pauses it; Speed supports reverse and zero; Loop controls wrapping. Stop preview restores the authored scene. Closing the window also stops preview. Game Play and scene mutation controls are disabled during preview; orbit and zoom remain available. No source scene changes, history entries or save operations are created by sampling. The clip is a separate host-selected JSON file.

## Native API

axiom-animation is independent of graphics and device access. Clip has version 1, name, duration (0.01..600 seconds), tracks (up to 256 unique scene node IDs), and up to 16384 total strictly ordered keyframes. Each key stores a full native local Transform and time. Step holds the preceding key; Linear interpolates translation and uniform scale linearly and rotation with shortest-arc quaternion SLERP converted back to XYZ Euler. Before/after key endpoints hold the nearest key. Full revolutions need intermediate keys (e.g. quarter turns). Clip files are bounded to 2 MiB. Player validates the clip and target IDs, tracks time, looping, speed (-4..4), play/pause/stop, seek and explicit advance. Looping wraps time; nonlooping stops at endpoints. Player::pose produces a separately validated Scene from the authored base and applies parent-child propagation. Invalid composed world transforms or missing nodes return errors, not partial mutations. Validation of the initial pose does not guarantee all intermediate poses; each sample is validated.

## Limits

This milestone supports one clip at a time, object transforms only. No glTF animation import, bones, skinning, morph targets, blending, animation state machines, runtime game scheduling, reflected animation commands or keyframe editing UI yet. The preview clones and validates a scene when time changes, intended for small authoring scenes rather than large-scale runtime animation. No additional external dependencies. Tests verify interpolation, hierarchy, playback and the bundled clip; visual behavior requires desktop testing.
