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

Physics example is now physics_bench to avoid Cargo output-name collisions. Unrotated diagonal transforms use exact world AABB plane tests; rotated transforms retain the general local-plane algorithm. With culling off, original instance batches are uploaded directly (one upload per nonempty batch) rather than copied to the packing vector. Culling on retains a single packed upload. Initial follow-up measurements are recorded below. Stress viewer V toggles the default presentation mode and Immediate or Mailbox when supported; actual mode is reported, and compositor/driver can still cap FPS. CPU phase values are means over presented frames in each reporting interval; render_call includes the entire render function, GPU is still the latest delayed sample. Changing count, camera, culling, presentation mode or size resets the reporting interval. Compare after warm-up at fixed settings. Editor behavior and default presentation are unchanged.

## Windows follow-up (v0.12.1)

Contributor run on the same RTX 5070 system; CPU model and detailed environment remain unspecified. All 61 tests passed and the example-name collision disappeared.

| Culling-only instances | v0.12.0 mean ms | v0.12.1 mean ms |
|---:|---:|---:|
| 1,000 | 0.018754 | 0.014261 |
| 10,000 | 0.144272 | 0.129161 |
| 100,000 | 1.444089 | 1.163017 |

Physics mean tick ms (100/1,000/2,500 bodies): 0.011798 / 0.310553 / 1.090673. No solver changes in this follow-up.

100,000 cube stress viewer (12 triangles per cube, one draw): Fifo stabilized at 75 FPS with mean acquisition around 12.6 ms and render-call time around 13.27 ms, resolving the earlier discrepancy between last-frame acquisition samples and interval FPS. Immediate mode reached 813.3 FPS peak observed interval. Across eight uncapped OFF intervals median FPS 807.25, cull/pack 0.0001 ms, acquire 0.63775 ms, encode/submit 0.5688 ms, render call 1.1942 ms, delayed GPU 0.7335 ms. Across three uncapped ON intervals median FPS 645.5, cull/pack 1.2484 ms, acquire 0.0139 ms, encode/submit 0.2338 ms, render call 1.4981 ms, delayed GPU 0.211 ms. Visible instances 32,652–32,989, uploaded bytes 2,612,160–2,639,120 compared with 8,000,000 OFF. Camera changed slightly; these are indicative samples, not controlled repeat trials. Culling reduces GPU work but CPU culling can limit throughput for cheap geometry. No general engine comparison or gameplay FPS claim. Keep culling configurable and evaluate adaptive policy on varied workloads later.


## Windows physics follow-up (v0.25)

All 110 tests passed and the mixed collider viewer launched on the contributor's RTX 5070 system. The unchanged box-only physics_bench (one static floor, 120 measured ticks after warmup) reported:

| Dynamic bodies | v0.12.1 mean ms | v0.25 mean ms | Time change |
|---:|---:|---:|---:|
| 100 | 0.011798 | 0.012743 | +8.0% |
| 1,000 | 0.310553 | 0.331327 | +6.7% |
| 2,500 | 1.090673 | 1.124968 | +3.1% |

Single contributor runs; CPU and environment metadata not recorded. These measurements suggest a small time increase, not a controlled causal comparison. v0.26 preserves the old linear contact path for bodies without angular state; the larger body layout may still affect benchmark results. Re-measure rather than assuming no overhead.


## Windows physics follow-up (v0.26)

All 115 tests passed and the rolling demo launched on RTX 5070. Box-only physics_bench mean tick ms (100/1,000/2,500 bodies): 0.012589 / 0.304388 / 1.066197, compared with v0.25 0.012743 / 0.331327 / 1.124968 (-1.2%, -8.1%, -5.2%). Single runs, not evidence of causal speedup. No regression observed in this run. v0.27 CCD is opt-in; a scan for enabled bodies remains even when disabled. Re-measure box-only workload and separately evaluate CCD workloads.


## Windows physics follow-up (v0.27)

All 121 tests passed. The CCD comparison printed red X=1.5, vx=180 and green X=-0.2401, vx=0 after one tick, with green stationary through tick four. Box-only mean tick ms for 100/1,000/2,500 bodies: 0.013214 / 0.299146 / 1.062668 (v0.26: 0.012589 / 0.304388 / 1.066197). Single runs; not a controlled comparison or CCD-enabled benchmark. v0.28 queries run only when explicitly requested and add no per-tick solver work.

## Native query benchmark (v0.43)

```powershell
cargo run -p axiom-runtime --release --example query_bench
```

Compares a full health-column scan against a typed intersection at 1k, 10k and 100k entities with 100%, 10% and 1% damage-component coverage. Setup is outside timing, both paths compute the same sum, and results are consumed. Reports mean microseconds per traversal after warmup. This is a microbenchmark, not a game-frame or scheduler benchmark; record hardware/toolchain and repeat runs. No measured speedup is claimed before execution.

## Integrated core acceptance timing (v0.56)

```powershell
cargo run -p axiom-project --features verification --release --example verify_core
```

This executable measures each fixed tick of the bundled Gate project across two deterministic replay rounds. CPU samples include Application advancement, input, physics, native systems, sampled contacts, game rules, object animation, game audio sync plus 800 stereo PCM frames, CPU mesh skinning and render extraction. Project/asset loading, file I/O, GPU uploads, actual GPU rendering, audio output, and post-sample hash verification are outside the timed interval. Reports p50/p95/p99/max in microseconds. The example is also a Cargo test with the verification feature. CI executes the release variant on its three platforms; runner timings are not local hardware budgets or general performance guarantees.

## Core workload suite (v0.68)

```powershell
cargo run -p axiom-project --release --example core_bench
```

CSV output: workload, count, logical_payload_bytes, samples, p50_us, p95_us, p99_us, max_us. Each case warms up for 10 operations then measures 80 samples, without a timing threshold. Nearest lower rank is used for percentiles. ECS join uses 10% coverage at 1k/10k/100k entities. Physics covers 100/256/1000 resting spheres on one static floor, including sampled contact tracking; the larger workload is a raw World, not the 256-body Game cap. Native visual extraction advances a playerless GameRuntime, updates typed rotations and extracts all 100/1000/4096 spawned meshes without GPU. Asset case repeatedly decodes and unloads one bundled manifest, with OS file cache effects. Each workload checks actual result counts or cache ownership and fails on mismatch. Setup is outside the timing; asset I/O is intentionally included only in asset decode. The logical byte column estimates dense value and ID storage or decoded payload, excluding strings, maps, spare capacity, checkpoints, scratch, allocator/driver overhead and GPU resources. Linux additionally prints process VmRSS and VmHWM from procfs when available, after all workloads; not a per-case allocation trace. No allocation counts or physical GPU times are inferred. CI runner timing is diagnostic only; compare repeat runs on the same local build, CPU, GPU and settings before establishing regression budgets.

### Recorded Linux CI baseline (v0.68)

[Run 48075095653, Ubuntu job 147507859642](https://github.com/IceRain3/axiom/actions/runs/48075095653/job/147507859642) completed successfully at commit 7f4ad44b03e36896babf936a47dffe1fbacc75bb. 209 default and 247 all-feature tests passed. Gate: 83 ticks, two cues, deterministic reset; two runs, 166 timed ticks, p50 15.129 us, p95 20.087 us, p99 34.043 us, max 39.484 us. Native Arena: first hit tick 23, replay and reset passed.

| Workload | Count | p50 us | p95 us | p99 us | Max us |
| --- | ---: | ---: | ---: | ---: | ---: |
| ECS 10% join | 1000 | 1.263 | 1.282 | 1.353 | 1.443 |
| ECS 10% join | 10000 | 14.236 | 14.568 | 15.319 | 26.589 |
| ECS 10% join | 100000 | 218.337 | 230.861 | 242.853 | 244.916 |
| Physics + contacts | 100 | 26.259 | 26.399 | 34.985 | 46.517 |
| Physics + contacts | 256 | 97.611 | 106.659 | 121.778 | 122.509 |
| Physics + contacts | 1000 | 953.489 | 968.677 | 1010.274 | 1010.475 |
| Native visual extraction | 100 | 5.350 | 8.516 | 11.621 | 26.960 |
| Native visual extraction | 1000 | 51.617 | 52.848 | 59.520 | 61.184 |
| Native visual extraction | 4096 | 212.426 | 225.872 | 235.479 | 287.226 |
| Asset decode/unload | 1 | 72.104 | 82.704 | 84.086 | 85.760 |

Linux process VmHWM 18324 kB, VmRSS 8532 kB after suite. This is one hosted runner baseline, not a local machine result or GPU frame performance. No causal speedup or universal timing budget is inferred.
