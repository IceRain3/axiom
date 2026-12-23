[[Русский|Примеры-мешей]] · **English**

Four different tasks with the same means: [[meshes from code|Meshes-from-Code]], colliders of them, messages and prefabs. The engine has nothing special for any of them. Each script goes on an empty object.

## Terrain that is dug

Any other script digs a hole, on a mouse click for example: `ground.send("on_dig", #{ point: hit.point, radius: 3.0, depth: 1.0 })`.

```rust
// Digging.rhai
// Ground of size by size cells. The message on_dig with #{ point, radius, depth } digs a hole.
fn size() { 32 }

fn start(ctx) {
    let n = size() + 1;
    let vertices = floats(n * n * 3);
    let indices = ints(size() * size() * 6);
    let at = 0;
    for z in 0..n {
        for x in 0..n {
            vertices[at] = x;
            vertices[at + 2] = z;
            at += 3;
        }
    }
    at = 0;
    for z in 0..size() {
        for x in 0..size() {
            let a = z * n + x;
            indices.write(at, ints([a, a + n, a + 1, a + 1, a + n, a + n + 1]));
            at += 6;
        }
    }
    ctx.state.vertices = vertices;
    ctx.state.indices = indices;
    rebuild(ctx);
}

// The engine works the normals out itself.
fn rebuild(ctx) {
    let all = #{ vertices: ctx.state.vertices, indices: ctx.state.indices };
    if ctx.mesh == () {
        ctx.mesh = ctx.create_mesh(all);
        ctx.collider_mesh = ctx.mesh;
    } else {
        ctx.mesh.set(all);
    }
}

fn on_dig(ctx, hole) {
    if type_of(hole) != "map" { return; }
    let n = size() + 1;
    let centre = ctx.to_local(hole.point);
    let radius = hole.radius;
    let from_x = clamp(floor(centre.x - radius), 0, n - 1).to_int();
    let to_x = clamp(ceiling(centre.x + radius), 0, n - 1).to_int();
    let from_z = clamp(floor(centre.z - radius), 0, n - 1).to_int();
    let to_z = clamp(ceiling(centre.z + radius), 0, n - 1).to_int();
    for z in from_z..=to_z {
        for x in from_x..=to_x {
            let far = vec3(x - centre.x, 0, z - centre.z).length;
            if far < radius {
                let at = (z * n + x) * 3 + 1;
                let depth = hole.depth * (1.0 - far / radius);
                ctx.state.vertices[at] = ctx.state.vertices[at] - depth;
            }
        }
    }
    rebuild(ctx);
    // Navigation agents go around a hole with steep sides.
    let wide = radius * 2.0 + 2.0;
    ctx.build_nav_mesh(hole.point, vec3(wide, wide, wide));
}
```

## A road along a curve

The points may be taken from objects of the scene. The materials are `.amat` files.

```rust
// Road.rhai
// A road through points: the surface and the curbs, each with its material.
fn fields() {
    #{ width: 4.0, step: 0.1 }
}

// A place on a smooth curve through four points (Catmull-Rom).
fn curve(a, b, c, d, t) {
    (b * 2.0 + (c - a) * t + (a * 2.0 - b * 5.0 + c * 4.0 - d) * (t * t)
        + (b * 3.0 - a - c * 3.0 + d) * (t * t * t)) * 0.5
}

fn start(ctx) {
    let points = [vec3(0, 0, 0), vec3(0, 0, 10), vec3(6, 1, 20), vec3(16, 2, 24), vec3(28, 2, 24)];
    let half = ctx.fields.width / 2.0;
    // Across: the left curb, the surface, the right curb. To the side and up.
    let across = [
        [-half - 0.3, 0.15], [-half, 0.15], [-half, 0.0],
        [half, 0.0], [half, 0.15], [half + 0.3, 0.15],
    ];
    let vertices = floats(0);
    let uvs = floats(0);
    let rows = 0;
    let last = points.len() - 1;
    for i in 0..last {
        let a = points[max(i - 1, 0)];
        let d = points[min(i + 2, last)];
        let t = 0.0;
        while t < 1.0 {
            let here = curve(a, points[i], points[i + 1], d, t);
            let ahead = curve(a, points[i], points[i + 1], d, t + 0.01);
            let side = vec3(0, 1, 0).cross(ahead - here).normalize();
            for corner in across {
                vertices.push(here + side * corner[0] + vec3(0, corner[1], 0));
                uvs.push(corner[0] / ctx.fields.width);
                uvs.push(rows * ctx.fields.step);
            }
            rows += 1;
            t += ctx.fields.step;
        }
    }
    // First the triangles of the surface, then of the curbs: two parts.
    let indices = ints(0);
    let surface = [2];
    let curbs = [0, 1, 3, 4];
    for strips in [surface, curbs] {
        for row in 0..rows - 1 {
            for strip in strips {
                let a = row * 6 + strip;
                indices.append([a, a + 6, a + 1, a + 1, a + 6, a + 7]);
            }
        }
    }
    let road = (rows - 1) * 6;
    let mesh = ctx.create_mesh(#{
        vertices: vertices, uvs: uvs, indices: indices,
        parts: [
            #{ start: 0, count: road, material: "Materials/Asphalt.amat" },
            #{ start: road, count: indices.len() - road, material: "Materials/Curb.amat" },
        ],
    });
    ctx.mesh = mesh;
    ctx.collider_mesh = mesh;
}
```

## A random dungeon

The same `seed` gives the same dungeon. The middles of the rooms stay in `ctx.state.rooms`, a good place for enemies.

```rust
// Dungeon.rhai
// Random rooms joined by corridors on a grid.
fn fields() {
    #{ rooms: 6, seed: 7 }
}

fn size() { 32 }

fn carve(cells, from_x, from_z, to_x, to_z) {
    for z in min(from_z, to_z)..=max(from_z, to_z) {
        let left = min(from_x, to_x);
        cells.fill(1, z * size() + left, max(from_x, to_x) - left + 1);
    }
}

fn is_open(cells, x, z) {
    x >= 0 && z >= 0 && x < size() && z < size() && cells[z * size() + x] == 1
}

fn face(mesh, corners, normal) {
    let first = mesh.vertices.len() / 3;
    for corner in corners {
        mesh.vertices.push(corner);
        mesh.normals.push(normal);
    }
    mesh.indices.append([first, first + 1, first + 2, first, first + 2, first + 3]);
}

fn start(ctx) {
    random_seed(ctx.fields.seed);
    let cells = bytes(size() * size());
    let rooms = [];
    for i in 0..ctx.fields.rooms {
        let w = random_int(3, 6);
        let d = random_int(3, 6);
        let x = random_int(1, size() - w - 2);
        let z = random_int(1, size() - d - 2);
        carve(cells, x, z, x + w, z + d);
        let middle = [x + w / 2, z + d / 2];
        if i > 0 {
            // A corridor with a corner from the room before.
            let before = rooms[i - 1];
            carve(cells, before[0], before[1], middle[0], before[1]);
            carve(cells, middle[0], before[1], middle[0], middle[1]);
        }
        rooms.push(middle);
    }
    let mesh = #{ vertices: floats(0), normals: floats(0), indices: ints(0) };
    let up = vec3(0, 3, 0);
    for z in 0..size() {
        for x in 0..size() {
            if cells[z * size() + x] == 0 { continue; }
            let a = vec3(x, 0, z);
            let b = vec3(x, 0, z + 1);
            let c = vec3(x + 1, 0, z + 1);
            let d = vec3(x + 1, 0, z);
            face(mesh, [a, b, c, d], vec3(0, 1, 0));
            if !is_open(cells, x - 1, z) { face(mesh, [b, a, a + up, b + up], vec3(1, 0, 0)); }
            if !is_open(cells, x + 1, z) { face(mesh, [d, c, c + up, d + up], vec3(-1, 0, 0)); }
            if !is_open(cells, x, z - 1) { face(mesh, [a, d, d + up, a + up], vec3(0, 0, 1)); }
            if !is_open(cells, x, z + 1) { face(mesh, [c, b, b + up, c + up], vec3(0, 0, -1)); }
        }
    }
    ctx.mesh = ctx.create_mesh(mesh);
    ctx.collider_mesh = ctx.mesh;
    ctx.state.rooms = rooms;
    // So that enemies with a NavMesh Agent walk the rooms.
    ctx.build_nav_mesh();
}
```

## A wall that breaks

The field `brick` is a prefab of a brick with a Rigidbody. What hits the wall has to be a body: a ball, a shell. The `strength` field is the hit that breaks the wall: the mass of the body times its speed. A ball of 5 kg at 15 m/s hits with 75, a fallen brick of 1 kg with less than 10.

```rust
// Wall.rhai
// A wall of bricks in one mesh. A hit knocks out the bricks near it, and they fall.
fn fields() {
    #{ radius: 0.8, strength: 30.0, brick: asset("prefab") }
}

fn columns() { 10 }
fn rows() { 8 }

fn start(ctx) {
    ctx.state.bricks = bytes(columns() * rows());
    ctx.state.bricks.fill(1);
    build(ctx);
}

fn build(ctx) {
    let vertices = floats(0);
    let indices = ints(0);
    let w = 0.5;
    let h = 0.25;
    for row in 0..rows() {
        for column in 0..columns() {
            if ctx.state.bricks[row * columns() + column] == 0 { continue; }
            let first = vertices.len() / 3;
            let at = vec3(column * w, row * h, 0);
            for corner in [vec3(0, 0, 0), vec3(w, 0, 0), vec3(w, h, 0), vec3(0, h, 0),
                           vec3(0, 0, w), vec3(w, 0, w), vec3(w, h, w), vec3(0, h, w)] {
                vertices.push(at + corner);
            }
            for i in [0, 2, 1, 0, 3, 2,  4, 5, 6, 4, 6, 7,  0, 1, 5, 0, 5, 4,
                      3, 7, 6, 3, 6, 2,  0, 4, 7, 0, 7, 3,  1, 2, 6, 1, 6, 5] {
                indices.push(first + i);
            }
        }
    }
    let all = #{ vertices: vertices, indices: indices };
    if ctx.mesh == () {
        ctx.mesh = ctx.create_mesh(all);
        ctx.collider_mesh = ctx.mesh;
    } else {
        ctx.mesh.set(all);
    }
}

fn on_collision_enter(ctx, other) {
    let hit = ctx.contact_with(other);
    if hit == () { return; }
    // How hard it hits: mass times speed. A falling brick is too weak for the wall.
    if other.mass * hit.velocity.length < ctx.fields.strength { return; }
    let place = ctx.to_local(hit.point);
    let broken = false;
    for row in 0..rows() {
        for column in 0..columns() {
            let at = row * columns() + column;
            let middle = vec3(column * 0.5 + 0.25, row * 0.25 + 0.125, 0.25);
            if ctx.state.bricks[at] == 1 && distance(middle, place) < ctx.fields.radius {
                ctx.state.bricks[at] = 0;
                broken = true;
                ctx.instantiate(ctx.fields.brick, ctx.to_world(middle));
            }
        }
    }
    if broken { build(ctx); }
}
```

## When it becomes slow

These scripts build up to a thousand cells a call. For larger maps the vertices are worked out in a [[module|Fast-Code]], and all the rest stays the same.
