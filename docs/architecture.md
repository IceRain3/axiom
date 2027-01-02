# Architecture

What the engine is made of, how a tick runs and what happens to an edit is told in the wiki, in [English](../wiki/en/How-the-Engine-Works.md) and [Russian](../wiki/ru/Как-работает-движок.md). This page has the borders that changes must keep and the contracts between the parts.

## Borders

- `axiom-core` knows only plugins, typed services and commands. It depends on nothing else here: not on the renderer, the CLI, the agent harness or a model.
- The simulation (`axiom-runtime`, `axiom-scene`, `axiom-physics`, `axiom-animation`, `axiom-audio`, `axiom-input`, `axiom-game`) runs without a window, a graphics card or a sound device. Device adapters are Cargo features: `render`, `desktop`, `device-audio`, `gamepad`.
- `axiom-project` and `axiom-player` never link the editor, plugins, the harness, import libraries or network libraries of others. CI checks the dependency tree. Their only way to other computers is `axiom-net` (sockets of the standard library, [networking.md](networking.md)), and only in a project that allows it.
- A frame calls no model, writes no JSON and reads no files, with one exception: a prefab, a component or a script that no script of the scene names, asked for in a tick, is read in it (`ctx.prepare_prefab` reads it beforehand). Commands and plugin panels run between ticks.
- Everything the editor can do is a command. The window, plugins and outside programs use the same ones, so nothing is possible by mouse only.

## Two kinds of plugins

| | Native | WASM |
| --- | --- | --- |
| Where | crates, compiled in | `plugins/`, built separately |
| Trust | full | sandbox: listed commands only, limits of time and memory, no files, network or clock |
| For | what needs the window, the graphics card or every tick | every editor tool and component section |

Native roles of the editor are `ui`, `scene_view`, `project_session` and `builder`. `Composition` picks one provider for each required role before the start and checks revisions and dependencies; `Application` then seals the engine, runs `Start`, `Input`, `Fixed`, `Frame` and stops in reverse order. A faulty start hook makes the application stop, there is no rollback of services.

WASM tools fill the roles in `contracts/`; format, rights and widgets are in [wasm-plugins.md](wasm-plugins.md).

### Game modules are something else

A game's own fast code is WebAssembly too, but not a plugin: `Modules/*.wasm` of a project, called by scripts (`axiom_game::modules`, feature `modules`, always on in `axiom-project`). Editor plugins never go into a game; modules do.

| | Editor plugin | Game module |
| --- | --- | --- |
| Runs in | `axiom-wasm`, an interpreter (wasmi) with fuel | `axiom-game`, compiled when the game starts (wasmtime) |
| Passes | JSON commands | numbers, lists and meshes, in whole pieces |
| May | the commands in its manifest, approved by the user | what it is given; objects with `"scene"` in `<name>.wasm.json` |
| Stopped by | fuel | the time a call takes, looked at every 2 ms |

Modules are read and compiled before the first tick. A call that runs too long, traps or is cancelled drops the instance; the script gets an error. Calls in the background run on the threads of `jobs`, each on an instance and copies of lists of its own, and their results are taken in at the start of a tick.

## Commands

A command has a name, a description, an input schema and is a read or a write. Read commands get `&Services` and cannot change anything through it. Handlers check their own input. A failed service registration leaves the registry as it was; a failed command may have done part of its work unless it says otherwise. [protocol.md](protocol.md) is the way in from outside.

## Projects

`.ascene` is version 1 JSON, up to 64 MiB: the scene tree, the highest id ever used, and components by kind and object id. It names files by paths relative to the asset root and never holds their bytes. Unknown newer data is refused, missing fields take their defaults, so old scenes open.

An edit makes a copy of the project, changes it, validates the whole and only then replaces the open one; a wrong edit changes nothing. Files are written to a temporary neighbour and renamed. Every path is resolved under the asset root; `..` and links leading outside are refused.

Hosts play `Project::for_play(root)`, which adds the prefab instances scripts may create; more objects, components and scenes join the running game as parts built by `axiom_project::supply` ([scripting.md](scripting.md)). `axiom-game` knows only the trait `growth::Supplier`, not the project.

## Simulation

- 60 fixed ticks a second. A host may advance up to 6 in a frame. In a window (`set_real_time`) a frame stops catching up once its ticks took longer than the time they simulate, and drops the rest: a scene too heavy for the computer runs slower instead of dragging the frame rate down with it.
- Between two ticks the world matrices of all objects are worked out once (`Stage::hold`); what may move an object outside a tick has to hold again. Debug builds check that.
- A tick does not go over what did not change (`places.rs`). The lists that decide where objects are (`Tracked`) and the column of bodies (`Column::take_watched`) note who was touched; the world matrices, the bodies objects carry and the smooth way between two ticks follow these notes and what hangs below. Whatever changes a place past them must make them say "all", as any other access to a whole list does. Debug builds work everything out as well and compare. Legacy clips and constraints still go over all objects.
- `cargo test --release -p axiom-game --test tick_cost -- --ignored --nocapture` measures a tick of a big scene. The sums it prints change only when the simulation does.
- `World` keeps entities densely and each component type in its own column. Ids are never reused. Systems run one after another in a compiled order; there is no parallel scheduler.
- Saved values (`saves.rs`) leave the tick as changes, big lists by reference; a thread writes them, each list a binary file with a sum over it, by a temporary neighbour and a rename. The JSON file names the files of the lists and is replaced last; the one before it is kept with its lists. A file is removed only when the JSON file was read and does not name it.
- A checkpoint copies the world. Reset restores the one taken at the start. A session can be written to a file and read back into the same scene, except for games with scripts.

## Physics

The engine's own solver: boxes, spheres, capsules and convex hulls (`hull.rs`, `convex.rs`), static triangle meshes and terrains, joints with limits, drives and break forces, and a capsule character. A tree of boxes over all bodies (`axiom-physics/src/index.rs`), kept beside the component and corrected for the bodies that changed, finds what is near: pairs are looked for from the moving bodies only, and the solver, contact events, rays, sphere queries and characters share it, so thousands of fixed colliders cost next to nothing. The triangles of a mesh have a tree of their own (`TriMesh`), so a tall wall costs no more than a wide floor; a box that only touches the rim of a triangle is not held by it, and edges between two faces that hold it already are left out. A few iterations then solve contacts and joints from left to right along X. Two bodies collide when each one's mask has the other's layer; queries have a mask of their own.

It is meant for a thousand moving bodies. Boxes and hulls touch at up to eight points, where the face of one is cut by the face of the other or by the triangles of one plane of a mesh; the speeds at all these points are solved together before the bodies move, joints of touching bodies among them, beginning with the pushes of the last step. After that positions are corrected by the points already found, not by looking for them again.

A heap (bodies that touch each other) in which nobody is faster than 0.1 m/s for half a second falls asleep and is not solved. `memory.rs` compares it with what it was every step: any other value of a body in it, or of what touches it, wakes it, so nobody has to tell the solver about anything. This memory is a part of the column (`Column::step_mut`) and is copied with a checkpoint, unlike derived data such as the index: that is why a rollback repeats exactly. A world loaded from JSON begins without it.

A collider without a Rigidbody of its own is a part (`parts.rs`) of the nearest Rigidbody above it; `Stage::carry_static_children` looks this up before every step. A body of several colliders has a `Weight` (centre of mass and inertia), worked out in the solver. Take `Body3d::centre_of_mass`, not `position`, for levers.

What joints hold rigidly is solved for a whole chain at once (`chains.rs`): the pushes of all its joints are the unknowns of one system, a narrow band in the order of the chain. It is solved before the bodies move, for where they will be after it, and the speeds are made to agree at the end. One joint after the other would not hold a light body far from its anchor, would take energy from a pendulum and need many passes for a chain. A chain whose bodies turn fast goes through the step in several parts, or its end would win speed from nothing. Limits are no part of the system; they and the contacts of joined bodies, round ones too, are solved in turns with it, beginning with the pushes of the last step. Solved apart, contacts and joints undo each other's work, and a ragdoll never lies still.

The step uses the threads of rayon, and its result must not depend on how many there are (`tests/threads.rs` compares every bit): work is cut by what the bodies are, never by threads, and parts that run at once share nothing they write. Three parts are cut: finding contacts (chunks of pairs in their order), the passes over pushes (`passes.rs`: heaps beside each other, a large heap as strips and then what lies between strips), and joints alone (`party.rs`: bodies joined to each other, on copies).

Joined bodies fall asleep as one heap, by their energy (`Body3d::motion`), unless a motor runs. The heap remembers its joints, and any change of them wakes it.

A box or a capsule faster than its own size in a step stops at the first fixed box in its way. Bodies with `ccd` stop at anything.

## Rendering

wgpu, forward shading: metallic/roughness, legacy and unlit materials or a WGSL extension of up to 64 KiB, one directional light with shadows around the camera (four maps of 2048 texels, 1024 or 4096 when the player chose so, for four slices of the view up to the light's `shadow_distance`; they move in whole texels), point and spot lights without shadows, up to 4096 of them at once: the view is cut into 16×9×24 cells, the processor lists the lamps that reach each (`gpu3d/lamps.rs`), and a pixel asks those of its cell; the camera uniform keeps the first eight for custom shaders, HDR with bloom, a sky and image-based lighting: how much of it a surface reflects is in a table of the GGX integral, and surfaces write beside their colour which way they look and how rough they are (`gpu3d/samples.rs`). After the picture is drawn, a pass over a quarter of its pixels looks for what shiny places reflect of it (`reflect.wgsl`, `gpu3d/history.rs`: one way for each pixel and picture, gathered over the last ones by where the surface was); the next picture only reads that. A mesh dressed in another material (`create_dressed_mesh`) follows the vertices of the mesh it shows, also when that gets bones later. The frame graph orders the passes and is rebuilt only when switches change. The renderer reads the simulation and never writes to it. Surfaces with `blend: alpha` and objects that fade (`ctx.alpha`, packed into the alpha of an instance by `scene3d::faded`) are drawn after the opaque ones, the sky and the decals, one instance at a time from far to near, testing depth and writing none; sprites and particles come after them. Back faces are not drawn unless the material shows both sides (`sides: both`), and a Cloth does by default; the back is lit by its own normal (`surface_normal` in a WGSL extension). Invalid meshes, textures and shaders are refused before anything reaches the graphics card. A picture file of models and materials is one `axiom_assets::Picture` for all who ask, and one texture on the card; its pixels leave the memory once the card has them and are read again when a new renderer wants them.

The window of a game waits for the screen on a thread of its own (`gpu/frames.rs`): the frame is asked for, the event loop goes on, and once the frame is there the input that has come is read, the ticks due are run and the picture is drawn, so one frame at most waits to be shown. While a frame is waited for longer than 50 ms the ticks, the network and the sound go on without one (`DesktopGame::go_on`); nothing may submit work to the graphics card then, since wgpu holds the device's fence while it waits. A screen that keeps taking no frames is opened anew and then left for another graphics API, and vertical sync that does not hold frames back is made up for by the clock (`desktop/screen.rs`). The editor draws its windows one after another in one beat with one advance of the game (`Desktop::beat`). `AXIOM_FRAME_LOG=<file>` writes what the parts of each frame took.

Windows present with vertical sync (`Fifo`). On Windows the graphics API is Direct3D 12, with Vulkan and OpenGL as the reserve: frames of Vulkan windows appear there in bursts (three at once, then 40 ms of nothing). `WGPU_BACKEND` (`dx12`, `vulkan`, `gl`, `metal`) chooses one for a trial.

Pictures of materials are in memory only until the card has them (`axiom_assets::Picture`), and no more than 64 MiB of them wait in copies for the card (`PictureWay::wait`). A build packs them beside the files (`axiom_assets::packed`): BC7 for colours and numbers, BC5 for normals, whose third part `mesh.wgsl` works out, with all smaller copies. What a picture is follows from where a material or a manifest names it; normals of a material with a shader of the game stay BC7, as that shader may read all of them. The editor and cards without BC use the files themselves.

What is behind something is not drawn (`gpu3d/hidden.rs`): the depth of a picture comes back small a few pictures later, and boxes that lie behind all of it are left out, with room for how far the camera went since. Single pictures (`patient`), cameras without perspective and pictures of few objects are drawn whole. Dense meshes are put in an order that shares their corners when they go to the card (`gpu3d/order.rs`).

Pipelines are built by threads (`gpu3d/building.rs`): a shader of a given text once in a renderer, and each of its ten variants when something is about to be drawn with it. A host that calls `compile_apart` never waits for a custom shader: a mesh has the look it had, or the engine's own shader, until it is there. Errors of the graphics card found on such a thread belong to the shader and are told by `take_shader_errors`. A built game opens its window first (`desktop::open`) and shows a colour as soon as there is a graphics card, while another thread reads and starts the scene; it begins when the shaders of its first picture are there (`Renderer3d::warm`), reflections begin when theirs are there, and the others are compiled after that picture (`compile_rest`) by one thread of low priority that rests as long as it works (`Building::begin_later`); another scene keeps the renderer and its shaders. Direct3D's compiler takes seconds for all of them, so what it makes is kept on the disk (`axiom_render::gpu::keep_shaders`; the addition to wgpu is in `third_party/wgpu-hal`, see its `AXIOM.md`): a build runs the game with `--prepare-shaders`, which fills the folder `shaders` beside it, and what is missing goes into the cache of the user. The code does not depend on the graphics card. Pipelines themselves are not kept, since wgpu offers that for Vulkan only and through unsafe calls; compiled modules are, in the user's cache folder.

### Meshes made while the game runs

`axiom_game::dynamic_mesh` holds and checks the numbers, so scripts and tests need no graphics card. A `MeshRef` tells what changed since a stamp; `mesh_painter` (the window and the editor's Game view share it) copies just that into one pair of buffers a mesh, and draws its parts with the material of an uploaded mesh, so many meshes share the textures of few materials. Material files are read on a background thread (`jobs`), never in a frame. `mesh_collider` prepares triangles on the same threads and swaps them in between two ticks: the tick a new collider appears in depends on the computer.

Limits: 250,000 vertices and 750,000 indices in a mesh, 16,384 pixels on a texture side (less where the graphics card takes less: the picture is made smaller and the console told), 512 MiB (`script_memory_mb` of the project) for all lists and meshes scripts make; a mesh that finds no room is left out, the script goes on.

### Limits

A limit is there for one of two reasons: it keeps a broken file or an endless loop from taking all time or memory, or it comes from the device. How many things a game has is the game's business: memory and measured time bound that, not a round number. A limit that may be a matter of taste is a project setting. The error names the limit, how much there is now and what to do about it.

## Sound

A software mixer with 32 voices (`audio_voices` of the project, up to 256). The device callback owns it and gets commands through a bounded queue; it neither allocates nor locks nor reads files, and used command batches go back to be freed. Clips are WAV, Ogg, MP3 and FLAC. Recordings over ten seconds are streams (`axiom-audio/src/stream.rs`): a thread for each one that plays reads ahead and hands blocks to the callback, which gives them back. Short clips are decoded in the background once the game has started, two at a time and first those a sound waits for; a mixer without a device reads in place, so tests hear the same.

`axiom_audio::Effects` holds the filters of a source or of the listener, run in this order: distortion, low pass, high pass, chorus, echo, reverb. Eight sources at once can have filters, the rest play without them.
