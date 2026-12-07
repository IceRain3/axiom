# Performance foundation (v0.12)

This milestone adds instrumentation and a first measured-workload methodology. No FPS or speedup claims are made without hardware results.

## Reproduce

Run in release mode:

```sh
cargo run -p axiom-runtime --release --example benchmark
cargo run -p axiom-render --release --example visibility_bench
cargo run -p axiom-physics --release --example benchmark
cargo run -p axiom-render --features gpu --release --example stress3d
```

The runtime benchmark measures 1k/10k/100k moving entities, the culling benchmark tests 1k/10k/100k affine bounds (half visible), and the physics benchmark measures 100/1000/2500 dynamic boxes resting on a static floor after warm-up. These are isolated synthetic workloads, not engine comparisons. The stress viewer renders a static cube grid: 1/2/3 chooses 1k/10k/100k instances, C toggles culling, arrows change camera, Home resets and Esc exits. Compare ON/OFF at identical camera, resolution and instance count. The window uses the surface's default present mode (typically vsync); FPS alone may hide performance gains. The console logs once per second; FPS is an interval average, other fields are last-frame samples. GPU samples can lag by multiple frames.

## Renderer

Each uploaded mesh caches a local bounding box. The CPU transforms the six clip planes into mesh-local coordinates, rejecting only boxes entirely outside a plane. This conservative test handles offsets, rotations and nonuniform scale, not occlusion. The renderer reuses a packed visible-instance vector and draw-range vector, uploads visible instances once per frame, and retains one indexed draw per nonempty batch. RenderStats reports submitted and visible instances, draw calls, instance payload bytes, wall time for surface acquisition, culling/packing and encoding/submission/present. Upload bytes exclude uniforms, UI, textures and backend overhead.

If the adapter supports TIMESTAMP_QUERY, the renderer requests it at device creation. Pass timestamps measure only the opaque 3D pass. A single asynchronous readback slot is polled with no blocking wait; frames skip a sample while the slot is busy. Unsupported or failed timestamps show n/a. Results do not include UI, CPU work or the entire GPU frame.

## Editor

Toggle Stats to show frame interval, UI/tessellation including simulation, simulation subset, extraction, acquisition, cull/pack, encode/submit/present, delayed GPU opaque pass time, visible/submitted instances, draws and instance upload bytes. Values are last-frame samples, not rolling averages. Toggle frustum culling for comparison. CPU timings are wall clock and may include driver or vsync stalls; phases should not be added indiscriminately. No new dependencies, no model calls.

## Next

Collect measured results before changing the ECS or physics solver. The current broadphase still allocates a scratch vector per tick and can degrade to quadratic work; dense collision scenes, dynamic scene hierarchies, memory profiling, GPU overdraw, occlusion, parallel scheduling and trace export remain future work.
