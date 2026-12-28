# Physics components

Unity's **Add Component › Physics** (here **Физика**). Each component has its own WASM Inspector plugin (see [wasm-plugins.md](wasm-plugins.md)). The simulation is the engine's own native solver ([architecture](architecture.md#physics)) extended with capsules, triangle meshes, general joints, a character mover and cloth; it runs in fixed steps without JSON or model calls. It is an iterative game solver, not a production physics backend: see the limits below.

## Colliders and Rigidbody

An object may have several colliders of any of these kinds except Terrain Collider ([more than one component](#several-colliders-on-one-object)), with **Center** and sizes in metres along the axes of the object (a box and a capsule are turned as the object is) (rotating bodies turn them):

- **Box Collider**, **Sphere Collider**.
- **Capsule Collider**: radius, total height and direction (X, Y or Z). On a Rigidbody without **Вращение** it keeps the way it was turned in the scene.
- **Mesh Collider**: the triangles of the object's mesh (static; up to 262 144 triangles, indexed by a grid). With a Rigidbody it must be **Выпуклый** (convex) and then collides as the box around the mesh; a real convex hull is not computed.
- **Terrain Collider**: the heightfield of the object's Terrain ([miscellaneous.md](miscellaneous.md)), pushing shapes out along its faces.

**Rigidbody** adds **Кинематик** (Is Kinematic: a static body scripts move), **Непрерывно** (continuous collision for spheres; boxes and capsules never pass through fixed boxes), **Угл. затух.** (angular drag) and frozen position / rotation axes to mass, gravity, drag and rotation.

Mesh and Terrain colliders are static: two meshes never collide with each other. Capsule/box contacts use a closest-point search plus a separating-axis fallback; mesh contacts are resolved triangle by triangle.

## Joints

Every joint is one general joint between the object's Rigidbody and a connected object (or a point in the world): each of its three linear and three angular axes is locked, limited or free. Anchor and axes are in the object's local space; with **Авто-якорь** the connected anchor is where the anchor is at the start. Locked and limited axes are corrected at the position level inside the solver iterations; springs, dampers and motors act at the velocity level with an implicit spring-damper. **Порог, Н / Н·м** break the joint; **Касания** lets the two bodies collide (off by default, as in Unity). Adding a joint adds a Rigidbody when the object has none.

- **Fixed Joint**: everything locked.
- **Hinge Joint**: turns around its axis; optional spring toward an angle, motor (speed and force) and angle limits.
- **Spring Joint**: a spring and damper once the anchors are further apart than the maximum distance or closer than the minimum; otherwise free.
- **Character Joint**: twist range around the axis and swing limits around the swing axis and the third axis (ragdolls), with soft-limit springs.
- **Configurable Joint**: the six axes chosen freely, a linear limit radius, twist and swing limits, a position drive and a rotation drive toward targets.

## Articulation Body

Bodies linked down the hierarchy: each Articulation Body joins its nearest articulated ancestor by a fixed, prismatic (along its axis, limits in metres), revolute (around its axis, limits in degrees) or spherical joint, with a drive toward a target. The root may be immovable. An Articulation Body without a collider is a body that collides with nothing. These are maximal-coordinate joints solved like the others, not Unity's reduced-coordinate articulations, so long chains keep a little stretch.

## Constant Force

World and relative force and torque applied every step to the Rigidbody. Scripts can add a force or torque for one step with `ctx.add_force` / `ctx.add_torque` (a torque turns only bodies that rotate: **Вращение**, joints, wheels or a Constant Force torque).

## Character Controller

A capsule that only scripts move: `ctx.move = [dx, dy, dz]` (a displacement this step) or `ctx.simple_move = [x, 0, z]` (a speed with gravity). It collides and slides along everything, climbs steps up to **Ступенька**, will not walk up slopes steeper than **Наклон** and keeps **Зазор** from surfaces; `ctx.is_grounded` tells whether it stands on walkable ground. Other bodies see it as a static capsule; it does not push them. Its own capsule is the body of the object: a Rigidbody beside it moves nothing, and other colliders of the object are put on a hidden node when the game starts (`Project::for_game`), go along and are passed through by the character itself. While a game runs, `add_component` does not put the two together.

```rust
fn update(ctx) {
    ctx.simple_move = [ctx.input_x * 4.0, 0.0, ctx.input_z * 4.0];
}
```

## Wheel Collider

A ray-cast suspension and tire of the nearest Rigidbody above the wheel's object (the vehicle, which then rotates). The ray goes down from the wheel object for **Подвеска** + **Радиус**; a spring and damper hold the vehicle up, the tire drives with the motor torque, brakes and resists sideways sliding within its grip (forward and sideways friction curves with stiffness). Scripts on the vehicle set `ctx.motor_torque` (wheels marked **Ведущее**), `ctx.steer_angle` (**Рулевое**) and `ctx.brake_torque` (all wheels); a script on a wheel sets its own. The wheel object is drawn turning, steering and moving on its suspension. **Покой** (target position) is kept but not used yet; there is no anti-roll bar, differential or engine model.

```rust
fn update(ctx) {
    ctx.motor_torque = ctx.input_z * 400.0;
    ctx.steer_angle = ctx.input_x * 25.0;
}
```

## Cloth

The object's mesh (up to 4096 vertices) as fabric: welded vertices are particles joined by stretch and bend constraints (position-based dynamics, several substeps per step). The pinned side (top, a side, or the top corners) follows the object; the rest falls, blows in Wind Zones and with random gusts, and lies on sphere, capsule and box colliders with friction. It is simulated in Play and drawn with its own copy of the mesh. Cloth does not collide with itself, mesh or terrain colliders, and does not push bodies.

## Limits

- Box/box contacts use a single approximate point (no contact manifold), so stacks are less stable than in production engines.
- Joint chains, heavy mass ratios and stiff drives keep some error; joints are solved before contacts.
- Capsule inertia is approximated by its box; dynamic mesh colliders are boxes.
- Character Controllers do not push bodies or report `OnControllerColliderHit`.
- Wheels use a simplified tire model; the wheel's own mass only affects its free spin.
- Cloth is visual: no self-collision, no tearing, no skinned-mesh cloth.

## Several colliders on one object

Adding a collider to an object that has one adds another, with its own shape, center, trigger flag, material and layers. Under a Rigidbody they are parts of one body: they move and turn with it, their contacts push it at the point of contact, and they never collide with each other. `on_enter` / `on_exit` and raycasts report the object, whichever of its colliders was touched. Limits, compared with Unity:

- mass is not redistributed: the inertia and the center of mass stay those of the first collider;
- a further Mesh Collider under a Rigidbody collides as its bounds' box (like a convex one);
- **Непрерывно** (continuous collision) sweeps only the first collider;
- removing the first collider keeps the Rigidbody and moves the next collider into its place.

Joints and Constant Forces may repeat too: each acts on the object's Rigidbody.
