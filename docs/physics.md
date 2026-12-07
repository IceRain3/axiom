# Physics foundation (v0.7)

The optional axiom-physics crate implements translational 3D box physics. It is intentionally small and replaceable. It depends on the core, runtime and existing glam math stack, not graphics or an AI model.

## Run the demo

```sh
cargo run -p axiom-render --features gpu,physics --release --example physics3d
```

108 dynamic boxes and a static floor; arrows orbit/zoom, +/- zoom, Space pauses, R restores the initial world checkpoint, Home resets camera and Esc exits.

## Headless protocol

```sh
cargo run -p axiom-cli --features physics -- serve
```

One JSON request per line in a fresh session:

```json
{"id":1,"method":"call","command":"physics.initialize","input":{}}
{"id":2,"method":"call","command":"world.spawn","input":{"name":"box"}}
{"id":3,"method":"call","command":"world.set_component","input":{"id":1,"component":"body3d","value":{"position":[0,10,0],"velocity":[0,0,0],"half_extents":[0.5,0.5,0.5],"inverse_mass":1,"restitution":0.2,"friction":0.6}}}
{"id":4,"method":"call","command":"world.checkpoint","input":{}}
{"id":5,"method":"call","command":"world.step","input":{"steps":60}}
{"id":6,"method":"call","command":"world.get_component","input":{"id":1,"component":"body3d"}}
{"id":7,"method":"call","command":"world.rollback","input":{"id":1}}
```

After one simulated second the body is at approximately Y=5.01, with velocity Y=-9.81. Rollback restores the original position, velocity and tick. A static body has inverse_mass zero and zero velocity. Use physics.impulse with id and impulse (XYZ) for an instantaneous linear velocity change. physics.stats reports static and dynamic counts and gravity. Components can be removed or entities despawned through the existing world commands.

The physics position is separate from the legacy 2D position and mesh3d.translation. The demo resolves the authoritative physics position through Frame3d::extract_with. Mesh scales must match twice the body half_extents; no automatic general transform binding yet.

## Solver

Semi-implicit Euler at 60 Hz with fixed gravity -9.81 Y, a sorted X interval sweep, four sequential contact iterations, minimum-penetration axis correction, inverse-mass weighting, restitution and approximate Coulomb friction. No JSON or model work happens in the solver. Body state is stored in a dense native column and participates in checkpoints. One scratch vector is allocated per tick and reused across the four sweeps. The broadphase can degrade to quadratic work for densely overlapping X intervals; performance has not yet been benchmarked. Floating-point results are not promised bit-identical across architectures.

This is discrete AABB physics only. No angular momentum, rotated collision shapes, spheres, CCD, joints, sleeping, contact events or general-purpose stacking guarantees. Fast bodies can tunnel through thin colliders; the speed cap is not CCD. Positions are bounded at +/-1e6 and velocities at +/-200 per axis as prototype numerical guardrails. Out-of-bounds positions are clamped and their corresponding velocity is cleared. Static bodies are fixed. Trusted native mutable column access must preserve component invariants. A production backend can replace this plugin; the project previously considered Rapier, but this milestone uses a small native solver to validate the ECS/rollback boundary.
