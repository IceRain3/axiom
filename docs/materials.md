# PBR foundation (v0.13)

The existing opaque forward renderer now supports opt-in metallic/roughness materials. The asset manifest retains mesh, texture and tint and accepts an optional PBR block:

```json
{
  "mesh": "models/sphere.obj",
  "texture": "textures/white.ppm",
  "tint": [0.75, 0.32, 0.09, 1.0],
  "pbr": {
    "metallic": 0.5,
    "roughness": 0.4,
    "emissive": [0, 0, 0]
  }
}
```

Metallic is 0..1, roughness 0.045..1, emissive linear RGB 0..16 (defaults to zero). The low roughness bound avoids a singular BRDF. Invalid values are rejected before cache insertion or GPU material creation. Legacy manifests without pbr select the previous lighting model. The tint remains a per-instance linear multiplier supplied by the host. The texture is sampled as sRGB. Alpha is ignored, as before.

The shader uses Cook-Torrance direct lighting with GGX distribution, Schlick-GGX visibility approximation and Schlick Fresnel, diffuse energy partition and a constant ambient approximation. A per-material uniform is uploaded once per GPU bundle. Renderer3d::set_lighting validates a world-space directional light (direction toward light, linear RGB and relative intensity 0..32). A camera/light uniform is updated each frame. PBR output uses per-fragment Reinhard tone mapping into the existing LDR render target. The legacy branch retains its original default intensity and colors. This is not a full HDR/IBL pipeline.

## Gallery

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/materials.json
```

Nine original smooth UV spheres compare metallic 0/0.5/1 across columns and roughness 0.1/0.4/0.85 across rows. The camera orbits; Space pauses, arrows orbit/zoom, J/K rotates the light direction, I/O increases/decreases intensity, Home resets and Esc exits. Open the same scene in the editor to inspect nodes and their asset references. Material edits currently require editing the JSON manifest and restarting; no live material editing.

Unit tests validate parameters and import one gallery bundle. A CPU-only Naga test parses and validates the actual WGSL module; actual GPU pipeline creation and visual output still require hardware testing.

## Remaining work

Single directional light, opaque surfaces only. Directional shadows added in [v0.14](shadows.md). Point and spot lights added in [v0.15](lighting.md). No normal maps, metallic/roughness texture channels, environment reflection, IBL, HDR render target, bloom, or glTF. Metals may look dark away from the highlight because there is no reflected environment. No live model integration or new runtime dependency families.

## v0.16 update

The optional HDR path sums scene-linear contributions and applies exposure and tone mapping in a separate composite pass. Direct LDR rendering remains the default. See [postprocess.md](postprocess.md).

## v0.17 update

Optional studio environment lighting replaces the constant ambient approximation for PBR materials with diffuse irradiance and roughness-dependent specular cubemap sampling. See [environment.md](environment.md).

## v0.18 update

The optional `normal_map` manifest block adds tangent-space detail to legacy and PBR materials. See [normal-maps.md](normal-maps.md).
