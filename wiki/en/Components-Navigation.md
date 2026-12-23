<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Навигация]] · **English**

Components from **Add Component › Navigation**. The values in the tables are those a component has when it is added.

## NavMesh Agent

There is no floor to walk on: the agent needs still geometry under it (a collider or a mesh) wider than its radius.

The agent is not on the grid (more than 2 m from the floor): it will not move in the game. Put it on the floor or correct the Offset.

Leads the object along the walkable grid. The grid is baked when the game starts from the scene's still colliders and meshes for the largest agent (Radius, Height, Slope, Step); its edge is outlined in blue in the Scene window. Target: follow an object without a script. The agent's script: ctx.destination = [x, y, z] or an object's id, () to stop; it reads ctx.remaining_distance, ctx.has_path, ctx.on_link, ctx.agent_speed. Offset: the height of the object's point above the floor. Priority: a smaller number is more important and the others give way. Links: use Off Mesh Links.

| Field | What it is | At first |
| --- | --- | --- |
| Target | choice from a list | — none — |
| Speed | number | 3.5 |
| Rotation | number | 120 |
| Acceleration | number | 8 |
| Stopping distance | number | 0 |
| Auto braking | checkbox | on |
| Radius | number | 0.5 |
| Height | number | 2 |
| Offset | number | 0.5 |
| Avoidance | checkbox | on |
| Priority | number | 50 |
| Links | checkbox | on |
| Slope, ° | number | 45 |
| Step | number | 0.4 |

## NavMesh Obstacle

An obstacle for agents, in the object's space (it moves with it). Without “Carve” agents walk around it as they go. With “Carve” it cuts a hole in the grid and paths go around (doors, crates). “When still”: carve only after the object stood still for “Still for” seconds; Threshold: the move after which it carves again. The object itself is not part of the baked floor.

| Field | What it is | At first |
| --- | --- | --- |
| Shape | choice: Box, Capsule | Box |
| Center | vector of 3 | 0, 0, 0 |
| Size | vector of 3 | 1, 1, 1 |
| Carve | checkbox | off |

## Off Mesh Link

Choose objects at both ends of the link.

Joins two places of the grid with no way to walk between them (a jump, a ladder, a gap). Its ends are scene objects near the floor (up to 1.5 m from the grid): the link begins at the nearest place where an agent can stand; the link is a green arc in the Scene window. The agent crosses it in a straight line at its speed, and its script sees ctx.on_link. Cost: the price of the way over the link (below zero: its length). Both ways: it can be crossed from the end to the start. Follow: the ends move with their objects. While an end or the object of the link itself is switched off, the link is closed.

| Field | What it is | At first |
| --- | --- | --- |
| Start | choice from a list | — none — |
| At the end | choice from a list | — none — |
| Cost | number | -1 |
| Both ways | checkbox | on |
| Enabled | checkbox | on |
| Follow | checkbox | off |
