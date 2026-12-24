[[Русский|Меши-из-кода]] · **English**

A script can make a mesh itself, change it while the game runs and collide with it. That is how terrain that is dug, roads along a curve, dungeons and walls that break are made.

## Lists of numbers

An ordinary Rhai list keeps anything and is slow for that. For large sets of numbers there are three lists of their own:

| Function | What is inside |
| --- | --- |
| `floats(n)` | numbers with a fraction |
| `ints(n)` | whole numbers |
| `bytes(n)` | whole numbers from 0 to 255 |

In the brackets: how many zeros to begin with, or a list there is: `ints([0, 1, 2])`. `floats` takes vectors too: `floats([vec3(0, 0, 0), vec3(1, 0, 0)])` is six numbers.

```rust
fn start(ctx) {
    let heights = floats(100);
    heights[5] = 2.5;
    heights.fill(1.0, 10, 20);        // twenty values from the tenth on
    heights.push(3.0);
    print(`${heights.len()} numbers, the last is ${heights[100]}`);
    ctx.state.heights = heights;      // it may be kept between ticks
}
```

| What | For |
| --- | --- |
| `list[i]`, `list[i] = v`, `list.len()` | read, write, how many |
| `fill(v)`, `fill(v, from, count)` | one value for all or a part |
| `push(v)`, `append(other)` | add at the end |
| `resize(n)`, `clear()` | another length |
| `copy()`, `slice(from, count)` | a copy of all or a part |
| `write(at, other)` | put another list over this one from a place on |
| `to_array()` | an ordinary list, up to 16,384 values |
| `kind` | `"floats"`, `"ints"` or `"bytes"` |

`let b = a;` does not copy: both variables are the same list. `a.copy()` makes a copy.

## Making a mesh

```rust
fn start(ctx) {
    let mesh = ctx.create_mesh(#{
        vertices: [vec3(0, 0, 0), vec3(0, 0, 1), vec3(1, 0, 1), vec3(1, 0, 0)],
        uvs: [0, 0,  0, 1,  1, 1,  1, 0],
        colors: [1, 1, 1, 1,  1, 0, 0, 1,  0, 1, 0, 1,  0, 0, 1, 1],
        indices: [0, 1, 2,  0, 2, 3],
    });
    ctx.mesh = mesh;            // draw it
    ctx.collider_mesh = mesh;   // and collide with it
}
```

| Field | Numbers a vertex | |
| --- | --- | --- |
| `vertices` | 3 | the place from the object, in metres |
| `normals` | 3 | without them the engine works them out: smooth where triangles share vertices |
| `uvs` | 2 | the place on the picture |
| `colors` | 4 | 0…1 in `floats` or 0…255 in `bytes`; they multiply the material's colour. The fourth number does nothing yet |
| `indices` | none | three numbers of vertices a triangle, counter-clockwise seen from outside |
| `parts` | none | pieces with materials of their own |

Each field is such a list of numbers or an ordinary one. A mesh without vertices is a mesh too, an empty one.

For a flat face, not a smoothed one, give each triangle vertices of its own.

## Several materials

```rust
fn start(ctx) {
    ctx.mesh = ctx.create_mesh(#{
        vertices: [vec3(0, 0, 0), vec3(0, 0, 1), vec3(1, 0, 1), vec3(1, 0, 0)],
        indices: [0, 1, 2,  0, 2, 3],
        parts: [
            #{ start: 0, count: 3, material: "Materials/Grass.amat" },
            #{ start: 3, count: 3 },          // the object's own material
        ],
    });
}
```

`start` and `count` count the numbers in `indices`, not triangles. A material is an `.amat` file or the name of a material of the scene. The file is read in the background; for the first frames the piece has the object's material. Write the file's whole name in the script: by it the build puts the material into the game.

## Changing it

| What | For |
| --- | --- |
| `mesh.set(#{ … })` | replace everything, of any length |
| `mesh.update(first, #{ vertices, normals, uvs, colors })` | some vertices from number `first` on; as many as before |
| `mesh.update_indices(first, list)` | some of the indices |
| `mesh.vertex_count`, `mesh.index_count` | how many |
| `mesh.bounds_min`, `mesh.bounds_max` | the corners of the box around the mesh |
| `mesh.free()`, `mesh.freed` | give the memory back at once |

One mesh may be given to many objects: `other.mesh = mesh`. When it changes, they all do. `ctx.mesh = ()` brings back the mesh the object had in the scene.

It need not be freed by hand: a mesh goes by itself when neither objects nor scripts have it.

After `update` with new `vertices` the normals stay as they were. Give new ones, or replace the mesh with `set`.

## The collider

`ctx.collider_mesh = mesh` builds a collider from the same triangles. The work is done in the background, so no frame waits for it. Until the new collider is ready the old one holds; `ctx.collider_ready` tells whether it is. Change the mesh and the collider follows by itself.

Such a collider does not move: give an object with a Rigidbody a box, a sphere or a capsule. `ctx.collider_mesh = ()` takes it away.

## Limits

| What | How many |
| --- | --- |
| Vertices / indices in a mesh | 250,000 / 750,000 |
| Triangles in a collider | 262,144 |
| Pieces with materials | 32 |
| Values in one list | 16,777,216 |
| Memory of all lists and meshes together | 512 MiB, set in the settings |

### When memory runs out

**File › Build Settings › Script memory** sets the limit, from 64 to 8192 MiB. The console warns when four fifths are taken. A script sees the same by itself: `ctx.memory_used` and `ctx.memory_limit`, in bytes.

A mesh there is no room for does not stop the game:

- `ctx.create_mesh` gives an empty mesh, its `vertex_count` is 0;
- `mesh.set` leaves the mesh as it was and returns `false`;
- the console shows an error with the size of the mesh.

For a list without room `floats(…)` gives an error, which `try` catches.

```rust
fn update(ctx) {
    // Far pieces go before memory runs out.
    if ctx.memory_used > ctx.memory_limit / 4 * 3 { ctx.send("free_far"); }
}

fn free_far(ctx) { print("freeing the far pieces"); }
```

A Rhai script fills about 500 numbers in a millisecond. Work large meshes out piece by piece, some rows a tick, or in a [[module|Fast-Code]], which is a hundred times faster.
