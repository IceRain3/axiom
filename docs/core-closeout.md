# Core closeout: v0.65–v0.70

Agreed after v0.64. Finish a usable native game engine foundation, then build the authoring host as replaceable system plugins. Do not chase complete feature parity or use version counts as readiness evidence. Keep only main and the existing shared development branch. Merge only verified commits.

| Target | Scope | Exit evidence |
| --- | --- | --- |
| v0.65 Native Plugin Contracts | Stable role namespace, explicit provider identity and exact contract revision, required/optional selection, deterministic dependency order, lifecycle compatibility | Tests for replacement, missing/incompatible roles, cycles, optional disable and shared service use |
| v0.66 Runtime Hardening | Validate game/session invariants, lifecycle errors, native object/resource budgets and fixed-step behavior; fix reproducible physics/animation defects | Regression tests on existing Gate and Native Arena plus targeted invalid-input and lifecycle cases |
| v0.67 Rendering & Resources | Audit upload/resource lifetimes, renderer settings and native extension contracts; fix measured or reproducible defects | CPU resource/error tests, all-feature desktop builds, documented GPU acceptance commands |
| v0.68 Performance | Release workloads for ECS joins, physics, runtime objects and integrated games; record timing distributions, allocations/memory where measurable | Reproducible benchmark reports, workload definitions and hardware-specific baselines; no fabricated GPU metrics |
| v0.69 Standalone Game | Standalone shipping-style native player, asset root, custom plugin and release build with no editor/harness/model dependencies | Dependency audit, headless execution and desktop release packaging check |
| v0.70 Core Ready | Consolidated API/docs audit, CI and physical acceptance | All automated gates green on Windows/Linux/macOS; maintainer hardware acceptance on available equipment; unresolved limits explicitly recorded |

Core Ready means ready to develop authoring plugins, not production maturity or a stable dynamic ABI. A failed gate blocks readiness regardless of version. Physical GPU/audio/controller checks cannot be replaced by CI compilation. Record any unavailable hardware/platform as unverified, not passed.

Deferred unless a concrete acceptance blocker demands otherwise: arbitrary dynamic native loading/hot reload, arbitrary plugin state serialization, advanced rendering pipelines, full glTF feature coverage, GPU palette skinning, general joint constraints, contact manifolds, parallel ECS, streaming worlds and multi-controller profiles. These can evolve in response to real games and tools. Do not implement editor tools or require AI during the closeout.

After acceptance, agree the authoring host details: default viewport, inspector, hierarchy, explorer, animator and other tools implement published role contracts; compatible user providers replace defaults at host composition. All share native engine services. Optional extensions are independently selectable. Shipping/headless builds exclude the tools.

## Implementation notes

v0.66 addresses concrete boundary defects: project animation validation previously differed from runtime restrictions; extra native spawn assets were not decoded before a headless game started; session export could accept data that session restore refused; stopped hosts accepted staged input. Regression tests exercise each case. This is targeted hardening, not a rewrite or exhaustive proof of all native plugin behavior.

v0.67 consolidates bundle validation for file/native/imported resources before GPU allocation and adds explicit logical payload counters for cache and live mesh handles. Actual driver memory and GPU execution remain hardware checks, not inferred from byte counts.

v0.68 adds core_bench with distribution and logical payload reporting for bounded CPU workloads, plus optional Linux process memory telemetry. It runs in release in CI. The integrated Gate and independent Native Arena acceptance executables also remain in CI. Hardware GPU/driver memory and allocation measurement are not certified by these workloads; record physical observations separately.

v0.69 adds a shipping-style package with the same native arena logic, real asset data and additional score observation plugin. CI audits the resolved package dependency trees, runs a headless release executable outside the checkout, then builds and exercises a desktop-enabled release executable without opening hardware. The resulting CI artifact is a smoke-test package, not a signed installer or proof of physical desktop operation.

The final [acceptance checklist](core-acceptance.md) is staged. Cargo.lock is captured from an actual Cargo-generated workspace resolution; Rust 1.100.1 is pinned to the resolver runner's reported compiler and CI uses --locked. The workspace remains v0.69 until the final gate is met. Pinning the compiler and dependencies improves reproducibility but does not guarantee bit-identical binaries across platforms or OS toolchain revisions.

## Maintainer decision after v0.69

The maintainer explicitly requested starting the first UI system plugin before the physical acceptance results were supplied. This authoring preview is v0.71; do not infer v0.70 Core Ready certification. The earlier locked CI Windows job completed its actual checks and standalone smoke but GitHub artifact creation timed out. The next locked run repeats the complete checks. Hardware acceptance remains tracked separately.
