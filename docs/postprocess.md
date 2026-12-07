# HDR and bloom (v0.16)

Axiom now has an optional scene-linear HDR path using Rgba16Float. Existing callers retain direct surface rendering by default. Enable PostSettings.enabled to render into the HDR texture. The mesh shaders share explicit GPU bind group layouts; the HDR entry point avoids per-material tone mapping. Fog is applied before the composite. Exposure is a multiplier of 2^EV, followed by Reinhard tone mapping at the end. On a non-sRGB surface the composite applies sRGB encoding manually. This is HDR internal rendering on a normal SDR display, not HDR monitor output.

Bloom extracts pixels above a scene-linear peak RGB threshold (default 1), downsamples to quarter width and height, applies separable nine-tap Gaussian filtering, and adds the result before exposure and tone mapping. Bright extraction uses four samples. It is a single-scale screen-space glow, not a physical light source or a multiscale bloom pyramid. Bloom off skips the three bloom passes. HDR off skips all four post passes. HDR textures are allocated lazily and recreated on size changes when needed; cached resources persist until renderer destruction. Full-size HDR color uses 8 bytes/pixel, two quarter-size buffers use 8 bytes/pixel each. The editor overlay is rendered after composition, so UI is not tone-mapped.

## Clear visual comparison

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/bloom.json --hdr
```

The camera begins paused facing a row of three emissive spheres (blue, orange, green) and an ordinary matte reference. Directional shadows begin disabled for this demo. B switches the halo on/off (HDR must be ON). H switches HDR on/off; U increases exposure, Y decreases it in half-stop steps. Home resets the initial settings, Space toggles orbit. The title displays HDR, bloom, exposure and local light status. Emissive objects should remain bright even with bloom off, but the halo should disappear. The ordinary sphere should not produce a strong halo at default exposure. Emissive materials do not illuminate other objects.

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/bloom.json --hdr
```

The editor has HDR and Bloom toggles and EV control when HDR is enabled. These are host rendering settings, not scene document properties. Save As does not serialize them.

## Isolating local lights

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/shadows.json assets/lighting/gallery.json
```

Pause with Space and use 1 (blue point), 2 (red point), 3 (green spot), 0 (all), L (off/on). The title reports the selected local lights. The directional light remains active; O reduces its intensity. These controls are only in the scene viewer.

## API and limitations

PostSettings is validated without GPU access. EV range -4..4, threshold 0.1..16, strength 0..2. Renderer3d::set_post_settings rejects invalid values before replacement. RenderStats.post_draw_calls counts fullscreen passes; opaque GPU timestamps still exclude post-processing and UI. No automatic exposure, HDR display signaling, filmic tone curve, multiscale bloom, render graph or GPU post timing yet. No new dependencies. GPU visual output needs manual confirmation; the headless shader validator is not a GPU execution test.
