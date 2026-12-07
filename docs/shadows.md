# Directional shadow mapping (v0.14)

Run the receiver scene:

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/shadows.json
```

The scene contains a floor, four PBR spheres and a legacy pyramid. T toggles shadows; J/K rotates the light, I/O changes intensity, Space pauses camera motion, arrows orbit/zoom and Home resets camera and light. The scene viewer enables shadows by default. To inspect the same scene in the editor:

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/shadows.json
```

Enable the Shadows checkbox. Stats reports shadow draw calls and shadow instance payload bytes separately from opaque-pass counts.

## Rendering

ShadowSettings defaults to disabled, center [0,0,0], half_extent 12. Renderer3d::set_shadows validates settings. A fixed world-space orthographic light volume uses the current Lighting direction. The 2048x2048 Depth32Float map is rendered before the opaque pass, with depth bias and a separate camera uniform. All submitted instances enter the caster stream, even if camera culling removes them from the opaque pass. GPU clipping removes geometry outside the light volume. This first implementation does not perform light-frustum CPU culling.

The opaque shader projects world position into the light map and uses a 3x3 percentage-closer filter with a comparison sampler and receiver bias. Only direct diffuse/specular illumination is attenuated; ambient and emissive remain. Samples outside the shadow volume are lit. Both legacy and PBR materials receive and cast shadows, with opaque surfaces only. The original renderer API and scene format remain valid.

The depth texture (16 MiB nominal) and pipeline are created with the renderer; the extra 8 MB maximum caster buffer is allocated on first use and reused. Disabled shadows skip caster uploads and the depth pass. GPU opaque time includes shadow sampling but does not measure the depth pass. Encode/submit wall time includes its CPU work. No new dependencies.

## Limitations

Single fixed-volume directional shadow map, no cascades, point/spot shadows, per-object shadow flags, alpha-tested casters, contact-hardening, baked lightmaps, shadow cache or automatic volume fitting. Bias and resolution may produce acne, detached edges and aliasing in some scenes; filtering is an approximation, not physical soft shadows. All shadow casters are uploaded each enabled frame, so large scenes may incur substantial extra CPU/GPU cost. The headless tests validate projection and WGSL, not actual GPU output. Manual hardware verification is required.
