<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Физика]] · **English**

Components from **Add Component › Physics**. The values in the tables are those a component has when it is added.

## Articulation Body

Root of the chain: child articulation bodies are joined to it.

A body joined to the nearest articulation body above it in the hierarchy by one joint: Fixed, Slide along the Axis (From/To in meters), Rotation around the Axis (in degrees) or Ball. The drive pulls to the Target with its Stiffness and Damper. Without a collider the body collides with nothing.

| Field | What it is | At first |
| --- | --- | --- |
| Immovable | checkbox | off |
| Mass | number | 1 |
| Gravity | checkbox | on |
| Drag | number | 0.05 |
| Angular drag | number | 0.05 |
| Joint | choice: Fixed, Slide, Rotation, Ball | Fixed |

## Box Collider

A box around the object. Center and Size are in meters along the axes of the object: the box is turned with it; “Fit to mesh” sets them from the mesh. A trigger does not push: it tells scripts about contact (on_enter / on_exit).

| Field | What it is | At first |
| --- | --- | --- |
| Trigger | checkbox | off |
| Center | vector of 3 | 0, 0, 0 |
| Size | vector of 3 | 1, 1, 1 |
| Friction | number | 0.6 |
| Friction Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Bounciness | number from 0 to 1 | 0 |
| Bounce Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Layer | number | 1 |
| Mask | number | 4294967295 |

## Capsule Collider

A capsule (a cylinder with spheres at the ends): its Radius, full Height and Direction. Good for characters and posts; it is turned with its object, and with a Rigidbody that does not rotate it does not fall over.

| Field | What it is | At first |
| --- | --- | --- |
| Trigger | checkbox | off |
| Center | vector of 3 | 0, 0, 0 |
| Radius | number | 0.5 |
| Height | number | 1 |
| Direction | choice: X axis, Y axis, Z axis | Y axis |
| Friction | number | 0.6 |
| Friction Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Bounciness | number from 0 to 1 | 0 |
| Bounce Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Layer | number | 1 |
| Mask | number | 4294967295 |

## Character Controller

A character's capsule. Only a script moves it, with ctx.simple_move = [x, 0, z] (a speed in m/s, with gravity) or ctx.move = [dx, dy, dz] (a distance for one step). It slides along walls, climbs steps up to Step and does not walk up slopes steeper than Slope; ctx.is_grounded tells whether it stands on the ground. Other bodies stop against it, but it does not push them. Its own colliders go with the character and are not in its way, and a Rigidbody beside the controller neither falls nor is thrown. Snap Distance: how far the character goes down after the ground by itself while it walks down, without leaving the slope; not in a jump, 0 for none.

| Field | What it is | At first |
| --- | --- | --- |
| Slope, ° | number from 0 to 90 | 45 |
| Step | number | 0.3 |
| Skin | number | 0.08 |
| Min. move | number | 0.001 |
| Center | vector of 3 | 0, 0, 0 |
| Radius | number | 0.5 |
| Height | number | 2 |
| Snap Distance | number | 0.3 |

## Character Joint

Without a connected object the joint holds a point in the world.

A ball joint with limits, like in a ragdoll: twist around the Axis from and to (°), swing around the Swing axis (Swing 1) and the third axis (Swing 2; 0 is locked). The limit spring makes the limits soft.

| Field | What it is | At first |
| --- | --- | --- |
| Connected to | choice from a list | — none — |
| Anchor | vector of 3 | 0, 0, 0 |
| Axis | vector of 3 | 1, 0, 0 |
| Swing axis | vector of 3 | 0, 1, 0 |
| Auto anchor | checkbox | on |
| Twist from | number | -20 |
| Twist to | number | 70 |
| Swing 1 | number | 40 |
| Swing 2 | number | 0 |
| Limit spring | number | 0 |
| Limit damper | number | 0 |
| Break force, N | checkbox | off |
| Break force, N | number | 0 |
| Break torque, N·m | checkbox | off |
| Break torque, N·m | number | 0 |
| Contacts | checkbox | off |

## Cloth

The object's mesh becomes cloth (a flag, a curtain, a cape): vertices on the Pinned side follow the object, the others hang, blow in a Wind Zone and in random Gusts, and lie on sphere, capsule and box colliders. Stretching and Bending are the stiffness of the cloth (1 does not stretch). Simulated while the game runs, up to 4096 vertices. “Both sides”: seen from behind too, whatever its material says.

| Field | What it is | At first |
| --- | --- | --- |
| Pinned | choice: Nowhere, Up, Bottom, Left, Right, Front, Back, Top corners | Up |
| Stretching | number from 0 to 1 | 1 |
| Bending | number from 0 to 1 | 0.5 |
| Gravity | checkbox | on |
| Drag | number from 0 to 1 | 0.05 |
| Acceleration | vector of 3 | 0, 0, 0 |
| Gusts | vector of 3 | 0, 0, 0 |
| Friction | number from 0 to 1 | 0.5 |
| Frequency | number | 120 |
| Contacts | checkbox | on |
| Wind | checkbox | on |
| Both sides | checkbox | on |

## Configurable Joint

Without a connected object the joint holds a point in the world.

Each of the six axes (slide and rotation along the joint's X, Y, Z) is locked, limited or free. Limited slides stay within the radius; rotations within Twist from/to and Swing. The drives pull to the targets (slide in m, rotation in °) with their Stiffness and Damper.

| Field | What it is | At first |
| --- | --- | --- |
| Connected to | choice from a list | — none — |
| Slide X | choice: Locked, Limited, Free | Free |
| Slide Y | choice: Locked, Limited, Free | Free |
| Slide Z | choice: Locked, Limited, Free | Free |
| Rotation X | choice: Locked, Limited, Free | Free |
| Rotation Y | choice: Locked, Limited, Free | Free |
| Rotation Z | choice: Locked, Limited, Free | Free |
| Anchor | vector of 3 | 0, 0, 0 |
| Axis | vector of 3 | 1, 0, 0 |
| Axis 2 | vector of 3 | 0, 1, 0 |
| Auto anchor | checkbox | on |
| Limit spring | number | 0 |
| Limit damper | number | 0 |
| Slide target | vector of 3 | 0, 0, 0 |
| Slide speed | vector of 3 | 0, 0, 0 |
| Stiffness | number | 0 |
| Damper | number | 0 |
| Max. force | number | 1000000 |
| Rotation target | vector of 3 | 0, 0, 0 |
| Rotation speed | vector of 3 | 0, 0, 0 |
| Rotation stiffness | number | 0 |
| Rotation damper | number | 0 |
| Max. torque | number | 1000000 |
| Break force, N | checkbox | off |
| Break force, N | number | 0 |
| Break torque, N·m | checkbox | off |
| Break torque, N·m | number | 0 |
| Contacts | checkbox | off |

## Constant Force

Pushes the Rigidbody every physics step: Force along the world's axes (in newtons), Own force along the object's axes (a rocket flies nose first). Torque turns the body. Scripts can add a force for one step: ctx.add_force = [x, y, z], ctx.add_torque = [x, y, z].

| Field | What it is | At first |
| --- | --- | --- |
| Force, N | vector of 3 | 0, 0, 0 |
| Own force | vector of 3 | 0, 0, 0 |
| Torque | vector of 3 | 0, 0, 0 |
| Own torque | vector of 3 | 0, 0, 0 |

## Fixed Joint

Without a connected object the joint holds a point in the world.

Holds the object firmly to the connected object (or to a place in the world) until the force is above the break force. Contacts: let the two collide.

| Field | What it is | At first |
| --- | --- | --- |
| Connected to | choice from a list | — none — |
| Break force, N | checkbox | off |
| Break force, N | number | 0 |
| Break torque, N·m | checkbox | off |
| Break torque, N·m | number | 0 |
| Contacts | checkbox | off |

## Hinge Joint

Without a connected object the joint holds a point in the world.

The object turns around the Axis through the Anchor (a door, a pendulum, a wheel). The Spring pulls to the Target angle, the Motor turns at its Speed (°/s) with no more than its Force, the Limits bound the angle. Anchor and Axis are in the object's space.

| Field | What it is | At first |
| --- | --- | --- |
| Connected to | choice from a list | — none — |
| Anchor | vector of 3 | 0, 0, 0 |
| Axis | vector of 3 | 1, 0, 0 |
| Auto anchor | checkbox | on |
| Spring | checkbox | off |
| Motor | checkbox | off |
| Limits | checkbox | off |
| Break force, N | checkbox | off |
| Break force, N | number | 0 |
| Break torque, N·m | checkbox | off |
| Break torque, N·m | number | 0 |
| Contacts | checkbox | off |

## Mesh Collider

Collides with the triangles of the object's mesh (for still levels and complex shapes). With a Rigidbody on the object, or on one above it, the collider is the convex hull of the mesh: pits and holes in it are closed, and it has at most 255 faces. For a detailed mesh give it a simple one of its own, or put the shape together of several colliders.

| Field | What it is | At first |
| --- | --- | --- |
| Trigger | checkbox | off |
| Convex | checkbox | off |
| Friction | number | 0.6 |
| Friction Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Bounciness | number from 0 to 1 | 0 |
| Bounce Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Layer | number | 1 |
| Mask | number | 4294967295 |

## Rigidbody

| Field | What it is | At first |
| --- | --- | --- |
| Mass (kg) | number | 1 |
| Gravity | number from -2 to 4 | 1 |
| Drag | number from 0 to 10 | 0 |
| Angular drag | number from 0 to 10 | 0.05 |
| Rotation: rolls and tumbles | checkbox | on |
| Kinematic: moved by scripts only | checkbox | off |
| Continuous: do not fly through | checkbox | off |
| Freeze position: X | checkbox | off |
| Freeze position: Y | checkbox | off |
| Freeze position: Z | checkbox | off |
| Freeze rotation: X | checkbox | off |
| Freeze rotation: Y | checkbox | off |
| Freeze rotation: Z | checkbox | off |

## Sphere Collider

A sphere around the object: Center and Radius in world meters. Spheres with a Rigidbody and “Rotation” roll.

| Field | What it is | At first |
| --- | --- | --- |
| Trigger | checkbox | off |
| Center | vector of 3 | 0, 0, 0 |
| Radius | number | 0.866 |
| Friction | number | 0.6 |
| Friction Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Bounciness | number from 0 to 1 | 0 |
| Bounce Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Layer | number | 1 |
| Mask | number | 4294967295 |

## Spring Joint

Without a connected object the joint holds a point in the world.

A spring between the object's Anchor and the connected object: between Min. and Max. distance it does nothing, farther apart it pulls with its Stiffness, and the Damper calms the swinging. Turns freely.

| Field | What it is | At first |
| --- | --- | --- |
| Connected to | choice from a list | — none — |
| Anchor | vector of 3 | 0, 0, 0 |
| Auto anchor | checkbox | on |
| Stiffness | number | 10 |
| Damper | number | 0.2 |
| Min., m | number | 0 |
| Max., m | number | 0 |
| Break force, N | checkbox | off |
| Break force, N | number | 0 |
| Break torque, N·m | checkbox | off |
| Break torque, N·m | number | 0 |
| Contacts | checkbox | off |

## Terrain Collider

Collides with the relief of this object (a grid of heights that pushes up along the slope). Changes together with the Terrain.

*Goes on an object with a Terrain.*

| Field | What it is | At first |
| --- | --- | --- |
| Trigger | checkbox | off |
| Friction | number | 0.6 |
| Friction Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Bounciness | number from 0 to 1 | 0 |
| Bounce Combine | choice: As Before, Average, Minimum, Multiply, Maximum | Average |
| Layer | number | 1 |
| Mask | number | 4294967295 |

## Wheel Collider

The wheel needs a Rigidbody on an object above it in the hierarchy (the vehicle's body).

A vehicle's wheel: a ray goes down from the object for Suspension + Radius, a spring holds the body, the tire pulls forward and resists sliding sideways. The vehicle's script: ctx.motor_torque = 300.0 (driven wheels), ctx.steer_angle = 20.0 (steered ones), ctx.brake_torque = 1000.0; on a wheel ctx.rpm and ctx.wheel_grounded. The wheel's object turns, steers and moves on its suspension by itself.

| Field | What it is | At first |
| --- | --- | --- |
| Mass | number | 20 |
| Radius | number | 0.5 |
| Drag | number | 0.25 |
| Suspension | number | 0.3 |
| Force point | number | 0 |
| Center | vector of 3 | 0, 0, 0 |
| Spring | number | 35000 |
| Damper | number | 4500 |
| Rest position | number from 0 to 1 | 0.5 |
| Driven | checkbox | off |
| Steered | checkbox | off |
| Forward grip | number | 1 |
| Sideways grip | number | 1 |
