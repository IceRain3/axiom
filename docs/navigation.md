# Navigation

`axiom_game::navigation` gives scene objects Unity's **NavMesh Agent**, **NavMesh Obstacle** and **Off Mesh Link**. It is plain arithmetic on the fixed step, without JSON or model calls.

## Baking

When a game starts with navigation components, the static scene is baked into floors: static colliders (not triggers) and the boxes of mesh objects without a collider, except agents, obstacles, dynamic bodies, objects whose renderer was removed and objects under canvases. The scene is cut into a grid of cells (half the agent radius, at most 400 per side); every cell keeps up to four floors where an agent stands upright (the agent height is free above), on slopes up to the agent's limit, and steps between neighbouring cells no higher than its step height. Floors closer than the radius to an edge or a wall are removed. One bake serves every agent, sized for the largest radius, height, slope and step among them (Unity's Humanoid agent type by default: 0.5 m, 2 m, 45°, 0.4 m). The editor bakes the same way for the Scene view outline and the Inspector's notes, again whenever the project changes.

## Agents

An agent starts on the floor nearest its object (within 2 m, after subtracting the base offset); farther away it does not move. A destination comes from `ctx.destination` in the object's script (`[x, y, z]`, an object id, `()` to stop) or from the **Цель** (target) object, followed again when it moves more than 0.5 m. Paths are A* over the floors and active links, ending at the floor nearest the destination (or as near as the floors allow), and straightened where a direct walk stays on connected floors. The searches of one step stop after 10,000 visited floor nodes; the agents left get their paths in the next steps, in turn, and keep walking the old path until then. `has_path` is already true for them and `remaining_distance` is the straight way. Agents accelerate and brake with their acceleration, slow down before the end with auto braking, stop at the stopping distance, turn at their angular speed, and slide along edges. With obstacle avoidance they steer around other agents (giving way to more important ones — a lower priority number) and around obstacles that do not carve. An agent places its object (position and heading; its scale is kept) and moves its body if it has one; scripts on it read the agent's position in `ctx.x`, `ctx.y`, `ctx.z`, `ctx.yaw`, but their position changes are ignored.

## Obstacles and links

A NavMesh Obstacle is a box or capsule in its object's space. Without carving, agents avoid it while walking. With carving it blocks the floors it covers (grown by the agent radius) and agents plan around it; with **carve only stationary** it carves after standing still for the stationary time, and carves again after moving past the threshold.

An Off Mesh Link joins the floors nearest its start and end objects (within 1.5 m): a jump, a ladder or a gap. Paths may cross it (both ways when bidirectional) at its cost (negative: its length); agents with **Переходы** (auto traverse) cross it in a straight line at their speed, `ctx.on_link` being true meanwhile. With auto update positions the link follows its ends.

## Not yet

- No multi-agent types: one bake for the largest agent.
- No NavMesh areas, area costs or NavMeshSurface components; the whole static scene is baked.
- Floors are a grid of cells, not a polygon mesh: paths are straightened but edges are stepped at the cell size.
- Agents without auto traverse ignore links instead of stopping at them; there is no `CompleteOffMeshLink` or jump curve.
- Avoidance is a simple steering rule, not Unity's RVO.
