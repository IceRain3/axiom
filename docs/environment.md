# Studio environment lighting (v0.17)

Run the controlled comparison:

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/studio.json assets/lighting/studio.json --ibl
```

Left to right: polished metal (roughness 0.08), satin metal (0.38), rough metal (0.85), dielectric reference (0.38). The camera starts paused, HDR on and bloom off. A weak directional light remains so E can isolate the difference between the environment and previous constant ambient model. N/M rotate the environment by 15 degrees; highlights should move without moving the objects or directional light. Rough metal should show broader, less distinct reflections than polished metal. Home resets. This is a controlled comparison, not a photograph or a screenshot of the expected result.

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/studio.json --lights assets/lighting/studio.json --ibl
```

The toolbar provides IBL enable, intensity and rotation controls. Existing calls keep IBL disabled unless enabled by the host. --ibl initially enables HDR and disables bloom in both tools. These settings are host-owned and not persisted in the scene.

## Native implementation

The Rust baker samples a procedural studio with three colored rectangular light panels and a floor/sky radiance gradient. It generates a 64x64 six-face radiance cubemap with seven roughness levels (direct base level, GGX half-vector importance sampling at remaining levels) and a 16x16 six-face cosine-convolved diffuse map (irradiance divided by pi). Convolution uses 128 deterministic samples per texel. The maps are uploaded once per renderer at construction; no per-frame baking. Linear RGBA8 encodes radiance 0..8, decoded in the shader. This avoids extra dependencies at the cost of precision and a bounded dynamic range. No external files are read.

PBR ambient combines the diffuse map with a roughness-prefiltered reflection and a roughness-aware Schlick Fresnel approximation. It is an initial IBL implementation, not a full split-sum BRDF integration. With IBL disabled the original constant ambient remains; with IBL enabled only PBR ambient changes, while direct lights, directional shadows and emission retain their existing paths. Legacy materials are unchanged. The two additional texture samples per PBR fragment are skipped when disabled. Cubemap storage is about 134 KiB; the construction-time CPU bake occurs even when disabled. No added draw calls.

EnvironmentSettings validates enabled/intensity (0..4)/rotation_degrees (-360..360); Renderer3d::set_environment rejects invalid updates. Tests check bounded settings, constant-radiance convolution, face ordering, deterministic baking and WGSL validation.

## Limits

One built-in studio, no visible skybox, external HDR image import, full BRDF integration LUT, reflection probes, scene-object reflections, parallax correction or ambient occlusion. Low-resolution prefiltering and 8-bit radiance quantization may cause artifacts. CPU tests do not establish actual GPU output; visual verification remains required. No model or new dependency is required.
