# wgpu-hal 24.0.4 with one addition

This is the crate as it is on crates.io, without its examples. What was added, each place marked "for Axiom":

- `src/shader_store.rs`: compiled shaders in files, by what they are compiled from;
- `src/dx12/device.rs`, `load_shader`: looks there before it compiles;
- `src/dx12/mod.rs`, `CompiledShader::Kept`: code that came from there.

Why: Direct3D's compiler takes seconds for the shaders of a game at every start, and neither it nor wgpu keeps anything. wgpu has a cache of pipelines for Vulkan only.

With a newer wgpu take its `wgpu-hal`, make these changes again, or drop the crate if it can do this by then. The licences are those of wgpu (`LICENSE.MIT`, `LICENSE.APACHE`).
