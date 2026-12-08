# Custom mesh shading (v0.39)

Axiom supports a trusted host-supplied WGSL extension (up to 64 KiB, UTF-8). It defines `fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32>` and optional helper functions. The engine concatenates the built-in mesh module, extension and fixed fragment wrappers. The built-in vertex entry point, camera and material declarations, texture bindings and shadow geometry remain fixed. The built-in shade(in,hdr) and other shading helpers are accessible. No additional resource bindings or entry points. Custom shading may ignore built-in lights, shadow sampling or material channels; it is responsible for its own visual output. HDR wrapper clamps RGB to [0,65000] and sets alpha to one. The mesh remains opaque.

CustomShader::new/load validates parsing, the extension contract and the module with Naga on CPU. Naga 24 is now a normal dependency (previously a test dependency). Renderer3d::set_custom_shader is an explicit async GPU compilation call; it builds both the surface and HDR pipelines using the original explicit pipeline layout and publishes both only after the wgpu validation error scope succeeds. Validation failures retain the previous pair. Out-of-memory, driver/device failures and shader execution costs are not made recoverable or bounded by source validation. Only trusted shaders should be executed; no runtime shader sandbox or remote source compilation command is introduced. Renderer3d::reset_custom_shader drops the custom pair without recompiling the resident built-in pair. Asset uploads continue using the same built-in bind group layout. No extra per-frame shader compilation or serialization.

## GPU verification

```powershell
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/materials.json --shader assets/shaders/toon.wgsl
```

The example displays the bundled material spheres with stylized cool/warm banded lighting. F6 restores the built-in shader; F5 reloads the supplied shader path and activates the new pair on success. H toggles HDR. A rejected file or shader leaves the previous pair active and prints a diagnostic. To test rejection without modifying the repository's asset, make a local copy of toon.wgsl and launch with that path, then edit the copy to invalid WGSL, save and press F5. Compilation happens synchronously from the example's explicit key handler and may stall the window. No automatic watcher, per-material shader selection, custom vertex deformation, custom resource layouts, render graph or editor UI yet.

CPU tests check the bundled extension and reject missing functions, type errors, extra entry points, resource bindings and oversized source. GPU rendering and pipeline swaps require hardware verification.
