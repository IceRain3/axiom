# Physics foundation (v0.7)

The optional axiom-physics crate implements translational 3D box physics. It is intentionally small and replaceable. It depends on the core, runtime and existing glam math stack, not graphics or an AI model.

## Run the demo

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

The original v0.7 solver supported discrete AABB physics only. v0.25 extends it with spheres (below). No angular momentum, rotated collision shapes, CCD, joints, sleeping, contact events or general-purpose stacking guarantees. Fast bodies can tunnel through thin colliders; the speed cap is not CCD. Positions are bounded at +/-1e6 and velocities at +/-200 per axis as prototype numerical guardrails. Out-of-bounds positions are clamped and their corresponding velocity is cleared. Static bodies are fixed. Trusted native mutable column access must preserve component invariants. A production backend can replace this plugin; the project previously considered Rapier, but this milestone uses a small native solver to validate the ECS/rollback boundary.

## v0.25 mixed colliders

The optional mixed demo has 54 spheres, 54 boxes and one static box floor. R restores the checkpoint; Space pauses; arrows orbit/zoom. Spheres use the bundled unit-radius mesh; boxes use the original unit-width cube. The default demo is unchanged. Shapes are stored in the native Body3d column and restored with checkpoints. Body3d::dynamic_sphere/fixed_sphere take a radius. JSON accepts optional shape: "sphere" with three equal half_extents (radius); omitted shape is "box" and legacy box serialization is unchanged. Physics stats now report boxes and spheres in addition to the prior fields.

The existing X interval broadphase and linear impulse solver are retained. The narrowphase tests exact sphere distance for sphere/sphere, and closest point on an AABB for sphere/box, with stable nearest-face separation for an embedded center. Box/box retains minimum-axis correction. Broadphase false positives do not cause contacts. Coincident centers use a deterministic axis. These are discrete translational contacts: spheres slide and bounce but have no spin, rolling friction or angular response. Fast objects can still tunnel. Native trusted mutation must preserve shape invariants. Game BodySpec accepts optional shape using the same validation; authored sphere meshes must be sized to the radius by the host. A missing mesh still displays a box proxy in Game/editor; this does not change the collider. Tests cover legacy JSON, validation, headless replay, sphere momentum, corner normals, false positives and embedded centers. GPU output and performance regression need local verification.

## v0.26 optional sphere rotation

Six checker-textured balls on a flat floor with a box barrier. Starts paused: Space runs, R resets, arrows orbit/zoom. Every ball starts with forward velocity, alternating balls also have initial spin. Texture motion reveals orientation. The existing box-only and mixed demos are unchanged.

`Body3d::rolling_sphere` enables an optional `AngularMotion` containing orientation as a unit XYZW quaternion and world-space angular velocity in radians per second. Only dynamic spheres support this state; absent/null angular preserves prior behavior and JSON serialization. `inverse_inertia` uses the solid-sphere formula 5/(2*m*r*r). `apply_angular_impulse` and `physics.angular_impulse` change angular velocity with validated bounds and no partial mutation. `world.get_component` and checkpoints include orientation and angular velocity.

Sphere contact arms are radial. Normal impulses act through the center, while Coulomb-limited tangential impulses use relative surface velocity and effective mass including rotational inertia. Friction exchanges linear and angular momentum. Orientation integrates once after the contact iterations using a normalized quaternion update; the solver clamps angular velocity components to +/-200 rad/s. Rolling without slipping can emerge on a flat surface; there is no rolling resistance, spin drag or contact manifold. Rotation is opt-in; the legacy linear impulse path is retained for pairs without angular state, although the larger Body3d layout and branches can affect cache/performance. The new demo applies the authoritative quaternion to sphere mesh rendering. Game and editor BodySpec do not yet enable angular state. No oriented boxes, general rigid-body inertia tensors, joints, CCD or off-center applied linear impulse API. Tests cover inertia, rejected mutations, quaternion integration, sliding-to-rolling, reflection and checkpoint replay. GPU visual verification is separate.

## v0.27 continuous collision detection (limited)

Starts paused. N advances one tick and prints each sphere's X position and velocity. R restores the checkpoint and pauses. Red has CCD off; green has it on. Both move from X=-1.5 at 180 units/s toward a static wall of half-width 0.04 and have radius 0.2. After one tick red should be at X=1.5 and green near X=-0.2401, stopped. Space runs normally. This is a comparison of a known tunneling case, not a general collision guarantee.

Body3d accepts optional ccd (boolean, default false, omitted when false). Only dynamic spheres may enable it. The solver snapshots static AABBs once per tick if any body enables CCD, sweeps sphere centers along the integrated displacement, rejects broadphase misses, and computes exact rounded-box entry by splitting the segment at box-face crossings and solving piecewise quadratic squared distance in f64. The earliest entering contact wins, with stable input order for ties. Existing normal/friction impulse response is applied at impact, including optional sphere spin, then remaining time is swept again, at most four impacts per tick. The last safe position is retained when the budget is exhausted. A small outward separation offset reduces repeated zero-time contacts. Initially penetrating pairs are left to the discrete solver, so pre-existing overlaps, discrete corrections, large world coordinates and moving-body collisions are not covered by this guarantee. Static spheres and moving boxes/spheres are not swept. Worst-case search is linear in static boxes per enabled body per impact; no acceleration structure yet. Non-CCD bodies retain discrete integration. Game BodySpec does not yet expose CCD. Tests cover legacy serialization, validation, exact corner geometry, tangent/separation handling, tunneling, sliding and checkpoint replay. No new dependencies.

## v0.28 physics queries

Native queries are exposed in axiom_physics::queries. The same implementations back physics.raycast, physics.overlap_sphere and physics.sphere_cast in the command registry. Queries inspect the current Body3d column without stepping or mutating the world. Initialize physics before calling. They do not inspect render meshes. Filters select all/static/dynamic and optionally exclude one entity. Ray and sphere cast take origin, direction (normalized internally), distance 0.001..10000, and sphere cast radius 0.005..500. Returns closest hit or null, with entity ID, distance in world units, moving query center position, outward normal and initial_overlap. Initial touching/intersection returns distance zero and zero normal. Equal computed hit distances are resolved by lowest entity ID. Sphere casts against boxes reuse the CCD rounded-box entering-contact sweep; grazing without entry may be missed, and that path uses f32 segment inputs/fraction. Ray-box uses slabs; ray/sphere and sphere/sphere casts use quadratic intersection. Dynamic targets are frozen at current positions (not a moving-body simulation). Overlap sphere includes touching, reports total and up to 64 lowest IDs in sorted order, with optional limit 1..64. Queries are linear scans of the body column, not BVH-accelerated; bounded result memory, no new per-tick work. This is not a general shape-cast API: only spherical sweeps/overlaps and box/sphere targets. No collision layers or editor picking integration yet.

Example reflected inputs: `physics.raycast {"origin":[0,0,0],"direction":[1,0,0],"distance":10}`, `physics.overlap_sphere {"center":[3,0,0],"radius":1}`, `physics.sphere_cast {"origin":[0,0,0],"direction":[1,0,0],"distance":10,"radius":0.5}`. Tests cover geometry, filters, initial overlap, ordering, limits, invalid input and reflected calls. No LLM required.

## Collision layers (v0.50)

Each Body3d has a CollisionFilter with a nonzero 32-bit membership field (layers) and a 32-bit response mask. A pair receives discrete or CCD contact response only if each body's mask intersects the other's membership. Defaults are layers=1 and mask=4294967295, preserving prior JSON and behavior. Multiple membership bits are permitted; a zero mask opts out of all physical response. Static query-only volumes may use a zero mask and still be found by spatial queries. This is not a contact-event or trigger callback API.

Ray, sphere cast and overlap filters accept an independent layers mask; queries consider membership regardless of the collider's response mask. Default is all layers; zero matches nothing. Existing kind and exclude filters still apply. The game BodySpec accepts optional collision settings, validated by the same Body3d API and included in reset state. For Rust struct literals, supply the new collision/filter fields or use constructors/default update syntax.

Tests cover symmetric response, CCD through a masked wall, query-only colliders, query masks, backward-compatible defaults and game-rule validation. No new dependencies or broadphase algorithm changes.

## Native sampled contact transitions (v0.55)

ContactTracker observes the current native body column after simulation. A deterministic X-axis sweep selects candidates, exact box/sphere distance checks include resting touch with a configurable tolerance, and pairs are sorted by entity IDs. Static/static pairs are excluded. Both bodies must intersect the selected layer mask; by default their collision response masks must allow contact. Set include_nonresponding to observe query-only overlaps. Begin, Stay and End describe transitions between successful samples, including despawn. The bounded pair/event buffers are allocated at creation; the candidate body-order vector grows only as needed. Capacity failure leaves the previously published pairs, events and tick intact. Clear at rollback or world replacement. Sampled contacts are not solver impulses or continuous collision events; transient contacts between samples may be missed.

GameSetup::enable_contacts opts the actual playable world into sampling after each fixed step and game rule execution. Game::contacts exposes the last successful tracker sample; reset clears it. Custom lifecycle plugins can observe the typed Game service after its Fixed hook. Use the reported world tick to consume a sample once: after victory or pause no new world tick is produced. A multi-tick host advance exposes only the last sample, not a queued history; consume inside per-tick native hooks if all transitions matter. Tracking errors propagate from the game tick after the world may already have advanced. Default games pay no tracking cost.

## Native distance joints (v0.61)

The optional joints module registers a typed distance_joint component after physics initialization. Each owner entity may hold a center-distance constraint between two distinct live body entities, with rest length, stiffness and radial damping. attach validates live endpoints, a dynamic endpoint, duplicate unordered pairs and the 1024-joint budget. The native solver compiles dense body indices from IDs at tick start, then solves constraints before contacts in each existing iteration. Positional corrections are mass-weighted and bounded to one world unit per iteration; relative radial velocity is damped. Static endpoints remain fixed. Degenerate coincident centers use a stable X-axis fallback. Contacts are solved last, so conflicting constraints can retain error; this is a bounded iterative solver, not exact constraint satisfaction.

GameSetup::add_distance_joint maps authored owner and endpoint IDs to native entities and installs the joint before reset checkpoint capture. The component is included in world/session data. Dangling endpoints after despawn make the joint inactive, not a stale-index access. Raw low-level storage is trusted; the solver consumes at most the first 1024 entries and skips invalid/dangling records. The public attach API enforces the supported budget. Joint correction is not swept by CCD; no angular anchor offsets, hinge, limits or break forces. Tests cover suspended bodies, mass weighting, invalid pairs, checkpoint replay, removal and session integration.

## Oriented box physics (v0.62)

Body3d::rotating_box enables dynamic orientation and box inertia; fixed_oriented_box supplies a validated quaternion for a static box. Existing boxes with no angular state retain the AABB solver path. Oriented boxes use conservative rotated broadphase extents and SAT across the six face axes and nine nondegenerate cross axes; sphere/box contacts transform to local box space. Dynamic box orientation advances before contact iterations. World inverse inertia applies the solid-box diagonal tensor rotated by the body quaternion. Angular impulses use one approximate contact point and normal/tangent effective mass; the existing sphere-only impulse path is retained. Static boxes do not rotate or receive angular impulses. CCD remains a moving-sphere sweep against static boxes but now evaluates the rounded local box and rotates the normal back. Ray, sphere-cast, sphere-overlap and sampled contact queries use the same orientation.

GameSetup::enable_body_rotation initializes orientation from the authored world transform and supplied angular velocity. Render transforms follow authoritative body rotation; authored visual scale is retained for asset meshes. Reset and session state use the existing typed body component. This is not a production rigid-body backend: box/box contacts use a single approximate support-center point, no clipped contact manifold or warm starting, no gyroscopic torque, no angular joint anchors, no continuous dynamic box collisions or sleep. Tests cover SAT rejection, local-space casts, static oriented CCD, inertia, deterministic rotation/reset and rendered rotation.

## Capsules, meshes, general joints and character movement

Body3d also takes `shape: "capsule"` (radius in X and Z, half height in Y, along the local Y axis), and static `"mesh"` / `"terrain"` shapes whose triangles live in a `collider_mesh` component (`axiom_physics::shapes`, a grid-indexed triangle mesh) named by `mesh`. `locks` freezes position and rotation axes, `angular_damping` slows rotation. Pairs with a capsule or a mesh go through one narrowphase (closest points of segments, triangles and boxes, with a separating-axis fallback); queries and sampled contacts include them. `axiom_physics::joint3d` is a general joint (each of six axes locked, limited or free, with drives, a distance range, break limits and optional collisions between its bodies): positional corrections inside the solver iterations, springs and motors as implicit impulses before integration. `axiom_physics::character::move_capsule` moves a capsule with collide-and-slide, step climbing and a slope limit. The authoring components built on these are in [physics-components.md](physics-components.md).
