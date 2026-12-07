# Advanced lighting (v0.15)

Axiom supports a single directional light and up to eight local point or spot lights in its opaque forward shader. Both PBR and legacy materials receive local lighting. PBR sums linear direct contributions before tone mapping; ambient and emission are added once. The existing directional shadow map affects only directional light. Local lights do not cast shadows yet.

## Gallery

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/shadows.json assets/lighting/gallery.json
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/shadows.json --lights assets/lighting/gallery.json
```

The supplied rig contains blue and red point lights and a downward green spotlight with low directional intensity. L toggles local lights in the viewer, T toggles directional shadows, J/K rotates the directional light, I/O changes directional intensity, Space pauses the camera. The editor offers a Local lights checkbox for a loaded rig; use Shadows for directional shadows. The rig is loaded independently of the scene and is not changed by saving a scene. Existing invocation syntax without a rig is unchanged.

## Native API

LightRig holds directional settings and a local list. LocalLight uses world-space position, linear RGB color (0..1), relative intensity (0..128), range (0.1..1000), and optional cone. SpotCone.direction points from the source toward the illuminated area; inner and outer degrees are half-angles with at least one degree separation. Renderer3d::set_light_rig and set_local_lights validate the entire candidate before replacing live settings. No model or file access is needed for runtime light changes. The host can load a bounded JSON rig (64 KiB); this is not an agent file command.

Point attenuation uses a smooth squared range cutoff divided by squared distance with a 0.25 floor; spots multiply by smoothstep between outer and inner cosine. Intensity is relative, not calibrated photometric units. The fixed-size 512-byte light array and count are included in the camera uniform; no per-light draw calls or extra texture uploads. Zero local lights skip the local loop. CPU-side validation and WGSL tests cover input and shader structure.

## Limits

Eight local lights total, evaluated per fragment in the opaque forward pass. No tiled/clustered culling, physically calibrated exposure, local shadows, light-node attachment, light gizmos or per-light editor editing. Local lights can illuminate through walls until local shadowing is added. No new dependencies. Actual GPU output and performance require hardware testing.
