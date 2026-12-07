# Performance foundation (v0.12)

This milestone adds instrumentation and a first measured-workload methodology. No FPS or speedup claims are made without hardware results.

## Reproduce

Run in release mode:

```sh
cargo run -p axiom-runtime --release --example benchmark
cargo run -p axiom-render --release --example visibility_bench
cargo run -p axiom-physics --release --example physics_bench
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

## Initial Windows baseline (v0.12)

Single contributor-provided release-mode run, GPU NVIDIA GeForce RTX 5070; CPU model and detailed driver/environment metadata not recorded. Not a comparative engine benchmark.

| Workload | Count | Mean ms |
|---|---:|---:|
| Movement tick | 1,000 | 0.000999 |
| Movement tick | 10,000 | 0.009209 |
| Movement tick | 100,000 | 0.237648 |
| Culling only | 1,000 | 0.018754 |
| Culling only | 10,000 | 0.144272 |
| Culling only | 100,000 | 1.444089 |
| Physics tick | 100 | 0.013285 |
| Physics tick | 1,000 | 0.304102 |
| Physics tick | 2,500 | 1.099657 |

100k stress grid: median of 10 ON samples with 33,288 visible and 11 OFF samples: opaque GPU pass 0.2325 vs 0.620 ms, cull/pack 1.2762 vs 0.5435 ms, encode/submit 0.3098 vs 0.8141 ms. Instance bytes 2,663,040 vs 8,000,000. Both medians 75 FPS. GPU samples are delayed, camera movement can affect OFF samples, and CPU/GPU timings cannot be added to predict FPS. The reported acquisition medians (~38 ms) are inconsistent with the reported frame rate if representative of every frame; no conclusion about maximum FPS or precise cause is warranted.

## v0.12.1 follow-up

Physics example is now physics_bench to avoid Cargo output-name collisions. Unrotated diagonal transforms use exact world AABB plane tests; rotated transforms retain the general local-plane algorithm. With culling off, original instance batches are uploaded directly (one upload per nonempty batch) rather than copied to the packing vector. Culling on retains a single packed upload. These changes are not yet benchmarked. Stress viewer V toggles the default presentation mode and Immediate or Mailbox when supported; actual mode is reported, and compositor/driver can still cap FPS. CPU phase values are means over presented frames in each reporting interval; render_call includes the entire render function, GPU is still the latest delayed sample. Changing count, camera, culling, presentation mode or size resets the reporting interval. Compare after warm-up at fixed settings. Editor behavior and default presentation are unchanged.
