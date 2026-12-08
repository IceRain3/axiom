# Native input (v0.36)

axiom-input is independent of windowing, GPU and LLMs. A host maps its own device controls to 256 numbered slots (0..255). Values are finite in [-1,1], buttons are 0/1. An ActionMap version 1 defines up to 64 unique lowercase ASCII names (1..64 characters, digits and underscore allowed), each with 1..8 unique control bindings and nonzero signed scales in [-1,1]. A single control may feed multiple actions. The sum of scaled values clamps to [-1,1]. Active means abs(value) >= 0.5. Pressed and released indicate transitions at the sampling boundary, not raw event history; a press and release between samples can be missed, and a sign change while active does not generate an edge. Analog values below the threshold are retained.

InputState::set_controls validates a complete batch before staging any value. InputState::sample advances a separate monotonic input tick and recomputes sampled action values without allocation. Map replacement validates first, then clears controls and actions and resets the tick to zero. clear_controls stages all zeros for focus loss or disconnect; release edges appear on the next sample. Native callers explicitly choose sampling cadence; no coupling to World.step, no rollback integration or persistent device identities. No device discovery, gamepad backend, mouse delta, text/IME, event queue or rebinding UI yet.

InputPlugin (available in the default CLI and public facade) reflects input.map, input.set_map, input.set_controls, input.clear_controls, input.sample and input.status. Observations do not sample or mutate. The status exposes sampled actions and currently nonzero staged controls; the two can differ until sample. This is application-local input, not synthetic OS events.

Game::step_axes consumes normalized signed X/Z axes, preserving analog magnitude below unit length and normalizing diagonals above it. Legacy Game::step(Input) is unchanged. The desktop collect example uses the new API for WASD and samples once per simulated tick. Space/R/Escape remain host shortcuts. The editor preview is not migrated in this milestone; it is a verification host, not the final input integration. No new external dependencies.

```powershell
cargo run -p axiom-input --release --example action_input
cargo run -p axiom-game --features desktop --release --example collect
```

The first command prints three observations: move_x=0.5, jump=1, pressed on tick 1; held without pressed on tick 2; both released with zero values on tick 3. The second runs the existing collection game with the new native action map. No JSON shell escaping required. Tests cover sampling, analog axes, atomic validation, rebinding, reflection and analog game movement.

## Latched action edges and desktop bindings (v0.52)

InputState stages normalized controls and recomputes action aggregates after each validated atomic set_controls batch. It latches threshold crossings until the next sample. A press and release between two fixed ticks now yields pressed=true and released=true with the final inactive value. Repeated samples consume these flags once; multiple crossings coalesce rather than exposing an ordered event queue. A sign reversal that stays above the activation threshold is not a new activation. Opposing controls changed in a single batch are evaluated together, not as intermediate events. The bounded action arrays are allocated only at map creation. Focus loss uses clear_controls (latches releases); GameRuntime reset uses reset_controls to clear both pending and sampled values without advancing the tick or delivering old edges.

DesktopControls maps winit physical keyboard codes and mouse buttons to unique normalized slots. WASD is the default movement map. Escape, Space and R are reserved for the host's quit/pause/reset shortcuts. Duplicate physical bindings or shared slots are rejected; combine distinct slots through ActionMap instead. DesktopSettings owns the mapping and validates it before opening a window. This supports button inputs, not pointer motion, gamepad enumeration, text input or persistent per-project device profiles. The standalone player uses default desktop bindings.

## Optional physical gamepad adapter (v0.59)

Enable axiom-game/gamepad or axiom-project/desktop-gamepad for a gilrs 0.11 desktop adapter. The core input crate has no device dependency. GamepadControls maps signed axes and digital buttons to unique normalized slots, independently of keyboard and mouse. The default movement map adds left-stick X (4) and inverted Y (5); South/East buttons use slots 6/7 for custom actions. Axis dead zone is configurable and rescaled to full range. The host drains up to 256 events per frame, stages selected controller button edges, and samples current cached controls together before Application advancement. Analog motion between polls is not an ordered history. Focus loss and disconnect clear controller slots, preserving keyboard/mouse isolation; reconnection selects one connected controller. No force feedback, player assignment, device profile persistence or gamepad UI.

```powershell
cargo run -p axiom-project --features desktop-gamepad --release --example play_project -- --gamepad
```

Linux all-feature builds require libudev development headers. Windows/macOS use native gilrs backends. Headless tests verify normalized mapping, conflicts and action behavior without opening a device. Physical hotplug, mappings and latency remain hardware acceptance tests. See https://docs.rs/gilrs/0.11.2/gilrs/ for backend constraints.
