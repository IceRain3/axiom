[[Русский|Справочник-ctx]] · **English**

Everything a script can read (**R**) and change (**W**). If the object lacks the component, the property is `()`.

Properties and functions of the **«Any object»** sections belong both to `ctx` and to another object's id: `ctx.position`, `enemy.position`. The rest are on `ctx` only.

## Any object: place

| Property | | What it is |
| --- | --- | --- |
| `ctx.x`, `ctx.y`, `ctx.z`, `ctx.position` | RW | the place in the world, up to 100,000 each way |
| `ctx.yaw` | RW | the turn about Y in degrees from how it stands in the scene |
| `ctx.rotation`, `ctx.orientation` | RW | angles in degrees; a quaternion |
| `ctx.scale` | RW | the size, a `vec3` or a number; the collider grows with the object |
| `ctx.local_position`, `ctx.local_rotation`, `ctx.local_scale` | RW | the same relative to the parent |
| `ctx.forward` | RW | where it looks |
| `ctx.right`, `ctx.up` | R | to its right and up |

| Function | What it does |
| --- | --- |
| `translate(v)`, `translate_local(v)` | move along the world's axes; along its own |
| `rotate(angles)`, `rotate_around(point, axis, degrees)` | turn |
| `teleport(point)` | be somewhere else at once, without the way being smoothed |
| `look_at(who or point)` | turn toward |
| `distance_to(who or point)`, `direction_to(…)` | distance and direction |
| `to_world(point)`, `to_local(point)`, `direction_to_world(v)`, `direction_to_local(v)` | change of coordinates |

Many objects at once: `ctx.get_positions(ids, places)` and `ctx.set_positions(ids, places)`, where `places` is a `floats` with three numbers for each object. One object costs about a fifth of what the `position` property does.

## Any object: who it is

| Property | | What it is |
| --- | --- | --- |
| `ctx.id` | R | the id |
| `ctx.name`, `ctx.tag` | RW | name and tag |
| `ctx.smooth` | RW | whether the object is shown on its way between ticks; `true` at first |
| `ctx.active` | RW | whether its own switch is on |
| `ctx.in_game` | R | whether it is in the game now: it and all its parents are on |
| `ctx.parent` | RW | the parent's id or `-1` |
| `ctx.root`, `ctx.children` | R | the topmost parent; a list of children |

| Function | What it does |
| --- | --- |
| `child("Name")`, `is_child_of(id)` | a child at any depth or `-1`; whether it is inside |
| `set_active(true)` | switch on or off right now |
| `destroy()`, `destroy(seconds)` | destroy |
| `component("Script")`, `has_script("Script")` | the script's data or `()`; whether it is there |
| `invoke("function", value)` | call it now and get the answer |
| `send("function", value)` | send a message |

## Any object: looks, sound, particles

| Property | | What it is |
| --- | --- | --- |
| `ctx.visible` | RW | whether the object itself is drawn: mesh, sprite, tiles, text in the world, particles, lines and other effects. Not its children, collider or light; `active` switches all off. |
| `ctx.in_front` | RW | draw the object and all under it over the world: hands and weapons do not go into walls |
| `ctx.color` | RW | a colour over the material |
| `ctx.emission` | RW | the glow instead of that of the material, `color(r, g, b)`, parts up to 16; `()` is the way of the material |
| `ctx.mesh` | RW | a mesh of `ctx.create_mesh`; `()`: the object's mesh in the scene |
| `ctx.collider_mesh` | RW | the mesh the object collides with; `()`: none |
| `ctx.collider_ready` | R | the collider is already as the mesh is now |
| `ctx.light_on`, `ctx.light_color`, `ctx.light_intensity`, `ctx.light_range`, `ctx.light_angle` | RW | a light |
| `ctx.fov`, `ctx.background` | RW | a camera: field of view, 1…179 degrees (what is beyond becomes the nearest of these); background colour, `()` for the sky |
| `ctx.front_fov` | RW | a camera: field of view of what is drawn over the world; `()` for the same as the world |
| `ctx.near`, `ctx.far` | RW | a camera: metres between which it sees (0.1 and 2000) |
| `ctx.ortho_size` | RW | a camera: metres from the middle of the picture to its upper edge, everything in its size; `()` for ordinary perspective |
| `ctx.model`, `ctx.material` | RW | a model and a material in place of its own; `()`: its own |
| `ctx.clip` | RW | the sound file of the source in place of its own |
| `ctx.volume`, `ctx.pitch` | RW | an Audio Source: volume 0…1, pitch 0.1…3 |
| `ctx.sound_group` | RW | the group of an Audio Source: `"sounds"`, `"music"`, `"voice"` or your own |

A request can be a function, `other.play_sound()`, or a property, `ctx.play_sound = true`:

| Request | What it does |
| --- | --- |
| `ctx.play_sound`, `ctx.stop_sound` | the Audio Source |
| `play_one_shot()`, `play_one_shot(volume)` | the same sound once more, over the one playing |
| `ctx.play_particles`, `ctx.stop_particles`, `ctx.emit_particles` | particles; the last takes how many, up to 2000 |
| `ctx.play_animation`, `ctx.stop_animation` | an Animator's clip: `play_animation("Run")`; smoothly, within 0.2 seconds: `play_animation("Run", 0.2)` |
| `play_animation("Reload", 0.1, #{ layer: "Upper" })` | a clip with settings: `layer`, `speed`, `looping`, `time`, `restart`, `hold`. `true` when the clip plays; `false` when there is none or it is still being read. More: [[Animation in Scripts|Animation-in-Scripts]] |
| `stop_animation("Upper")`, `stop_animation("Upper", 0.2)` | stop a layer, smoothly within 0.2 seconds |
| `set_animation_layer("Upper", #{ bones: ["Spine"] })` | make a layer or change it: `bones`, `weight`, `additive`, `looping` |
| `animation_layer("Upper")` | what a layer plays: `clip`, `state`, `time`, `duration`, `playing`, `weight`, `share`; `()` for no such layer |
| `add_animation("Weapons/Reload.aanim")` | give the Animator a clip from a file. It is read in the background; `true` when the clip is there |
| `set_animation("speed", 2.0)`, `animation_value("speed")` | set and read a parameter of the [[graph of states\|State-Graph]] |
| `ctx.animation` | what the Animator plays: `clip`, `state` (of the graph, or `()`), `time`, `duration`, `playing`, `fading` (going over from another); `()` for no Animator |
| `set_ik("left_hand", #{ target: grip })` | hold a hand or a foot at a place, or a head looking at it: `position` or `target`, `rotation`, `weight` 0…1; `()` lets go. Parts: `left_hand`, `right_hand`, `left_foot`, `right_foot`, `head` |
| `set_shape("Smile", 0.8)`, `shape("Smile")` | set and read a shape of the mesh (a face): 1 is the whole shape, −10…10 is allowed; `()` when there is no such shape |
| `on_animation_event(ctx, event)` | a function of the script: the clip came to an event. `event`: `name`, `value`, `clip`, `time`, `layer`, `object` |
| `ctx.animation_speed` | speed of the Animator with all its layers, −10…10; read and written |
| `ctx.play_video`, `ctx.pause_video`, `ctx.stop_video` | the Video Player. A video on a camera plane shows from the start until `stop_video`; on pause and at the end its last frame stays; with its object switched off it is gone |
| `ctx.play_timeline`, `ctx.pause_timeline`, `ctx.stop_timeline` | the timeline |

Read only: `ctx.video_time`, `ctx.video_length`, `ctx.video_playing`, `ctx.timeline_time`, `ctx.timeline_length`, `ctx.timeline_playing`. A mark on a Signal track calls `on_signal(ctx, name)`.

## Any object: physics

| Property | | What it is |
| --- | --- | --- |
| `ctx.has_body`, `ctx.dynamic` | R | whether it has a collider; a Rigidbody |
| `ctx.vx`, `ctx.vy`, `ctx.vz`, `ctx.velocity` | RW | velocity, m/s. It does not move a kinematic body: the Console says so once |
| `ctx.angular_velocity` | RW | spin, degrees a second |
| `ctx.kinematic`, `ctx.trigger`, `ctx.freeze_rotation` | RW | moved by the script, not by physics (“Kinematic”); a trigger; does not turn |
| `ctx.mass`, `ctx.gravity_scale`, `ctx.damping`, `ctx.angular_damping` | RW | mass, gravity, drag |
| `ctx.friction`, `ctx.bounciness` | RW | friction and bounce, 0…1 |
| `ctx.layers` | RW | the collider's layers, a mask number |
| `ctx.is_grounded`, `ctx.controller_velocity` | R | the Character Controller |
| `ctx.controller_height`, `ctx.controller_center` | RW | height and centre of the Character Controller; with another height the feet stay where they are |
| `ctx.controller_snap` | RW | snap distance of a Character Controller: how many metres it goes down after the ground by itself while it walks down; 0 for not at all |
| `ctx.controller_fits(height)` | | whether there is room to stand up to that height |
| `ctx.motor_torque`, `ctx.brake_torque`, `ctx.steer_angle` | RW | a car: motor, brake, steering |
| `ctx.rpm`, `ctx.wheel_grounded` | R | a wheel |

Functions: `add_force(v)`, `add_force(v, mode)`, `add_impulse(v)`, `add_impulse_at(v, point)`, `add_torque(v)`, `add_explosion(force, center, radius)`, `move_by(v)` to move a Character Controller. More: [[Physics in Scripts|Physics-in-Scripts]].

## Any object: path finding

| Property | | What it is |
| --- | --- | --- |
| `ctx.destination` | RW | where to go: a point, an object's id or `()` |
| `ctx.remaining_distance`, `ctx.has_path` | R | how far is left; whether it is going (while the path is searched: the straight way, and yes). If the goal cannot be reached, the agent goes as near as it can, and there `has_path` becomes `false` |
| `ctx.on_navmesh`, `ctx.on_link`, `ctx.agent_speed` | R | on the floor; on a link; its speed |

Functions: `go_to(where)`, `stop()`.

## Any object: interface

| Property | | What it is |
| --- | --- | --- |
| `ctx.text` | RW | the text of a Text or Text Mesh component |
| `ctx.value` | RW | the value of a toggle, slider, scrollbar, dropdown or input field |
| `ctx.alpha`, `ctx.shader_values` | RW | of a mesh: how opaque it is, 0…1; up to four numbers for [[a shader of your own|Materials-and-Shaders]] |
| `ctx.typing` | RW | an input field: whether it is typed into now; `true` starts typing without a click, `false` ends it |
| `ctx.color`, `ctx.alpha` | RW | the colour of an image or a text; how opaque it is, 0…1: itself, or with a Canvas Group all that is inside |
| `ctx.picture`, `ctx.fill` | RW | the file of the image; what part of it shows, 0…1 (the Filled type) |
| `ctx.interactable` | RW | whether the element can be pressed; with a Canvas Group all that is inside |
| `ctx.font`, `ctx.font_size` | RW | a `.ttf` or `.otf` font file, `""` is the built-in one; the size |
| `ctx.ui_position`, `ctx.ui_size`, `ctx.ui_scale`, `ctx.ui_rotation` | RW | the place from the anchors, the size, the scale (`[x, y]`), the turn in degrees |
| `ctx.ui_anchors` | RW | the anchors `[left, bottom, right, top]`, 0…1 |
| `ctx.ui_text`, `ctx.ui_show`, `ctx.ui_value` | W | a UI Document: `#{score: "10"}`, `#{menu: false}`, `#{health: 50}` |

## Script and time

| Property | | What it is |
| --- | --- | --- |
| `ctx.fields` | RW | [[Inspector fields|Inspector-Fields]] |
| `ctx.state` | RW | the memory of this component |
| `ctx.globals` | RW | the common memory of all scripts; `ctx.globals.status` shows in the window's title |
| `ctx.enabled`, `ctx.slot` | RW, R | whether the script is on; its place on the object |
| `ctx.dt`, `ctx.time` | R | seconds in a tick and since the game began |
| `ctx.time_scale` | RW | the speed of the game: 0.5 is half, 0 is a pause |
| `ctx.fog` | RW | the fog: `ctx.fog = #{ density: 0.02, color: color(0.6, 0.7, 0.8) }`, `ctx.fog.enabled = false`; also `kind`, `start`, `end`: [[Materials and Shaders\|Materials-and-Shaders]] |
| `ctx.game_values` | RW | 16 numbers for all shaders of your own at once: [[Materials and Shaders|Materials-and-Shaders]] |
| `ctx.real_time`, `ctx.frame` | R | seconds and ticks that go on through a pause |

| Function | What it does |
| --- | --- |
| `ctx.after(seconds, "function")`, `ctx.every(seconds, "function")` | call later; again and again. A value may come third |
| `ctx.run("function")` | run step by step |
| `ctx.cancel("function")`, `ctx.cancel_all()`, `ctx.is_waiting("function")` | cancel; whether it waits |
| `print(x)`, `warn(x)`, `error(x)`, `debug(x)` | write to the Console |
| `ctx.draw_line(a, b)`, `ctx.draw_ray(a, v)` | a line for checking; a colour and seconds may follow. Seen in the editor only, walls hide it |

## The application

| Property | | What it is |
| --- | --- | --- |
| `ctx.fullscreen` | RW | the game fills the screen |
| `ctx.window_size` | RW | the size of the window `[width, height]` in pixels, from 320×200 |
| `ctx.vsync` | RW | frames wait for the display, `true` at first |
| `ctx.master_volume` | RW | volume of all sounds, 0…1 |
| `ctx.group_volume("music")`, `ctx.set_group_volume("music", 0.5)` | RW | volume of a group of sounds, 0…1. A sound is as loud as its own volume times those of its group and of all |
| `ctx.fps_limit` | RW | frames a second at most, 10…1000; `0` is no limit |
| `ctx.fps` | R | the frames a second there really are, the average of half a second |
| `ctx.shadow_quality` | RW | shadows of the sun: `0` none, `1` low, `2` as usual, `3` high |
| `ctx.antialiasing` | RW | smooth edges (MSAA): `0` none, `2`, `4`, `8` samples for each pixel. Until the player chooses it is as in the scene: the **Lighting** window, **Quality**, 4 at first. What the graphics card cannot do is replaced by less |
| `ctx.texture_quality` | RW | pictures of materials far away and at an angle: `0` as they are, they shimmer; `1` smaller copies; `2` as usual, sharp at an angle too; `3` the best. When `2` and `3` look like `1`, anisotropic filtering is probably switched off in the settings of the graphics driver |
| `ctx.reflections` | RW | objects, the floor and lamps in shiny surfaces: `0` none, only the sky; `1` low; `2` as usual; `3` high. Until the player chooses it is as in the scene: the **Lighting** window |
| `ctx.shadow_distance` | RW | how far shadows reach, 5…1000 m; `()` is as the light of the scene has it |
| `ctx.date` | R | the local date and time: `#{year, month, day, hour, minute, second, weekday}`, Monday is 1 |
| `ctx.unix_time` | R | seconds since 1970, a whole number |

What is chosen is kept by itself and holds at the next start. The window changes only in a built game. More: [[A settings screen|Recipes]].

The network: `ctx.net`, `ctx.net_host(…)`, `ctx.net_connect(…)`, `ctx.net_disconnect(…)`, `ctx.net_send(…)`, `ctx.net_send_fast(…)`, `ctx.net_send_all(…)`, `ctx.net_send_all_fast(…)`, `ctx.net_ping(…)`; lists: `to_bytes()`, `to_ints()`, `to_floats()`, `to_text()`. More: [[Networking]].

## Other objects

| Function | Answer |
| --- | --- |
| `ctx.find("Name")`, `ctx.find_all("Name")` | an id or `-1`; a list |
| `ctx.find_tag("tag")`, `ctx.find_all_tag("tag")` | by tag |
| `ctx.find_script("Script")`, `ctx.find_all_scripts("Script")` | who has the script |
| `ctx.exists(id)` | whether it was not destroyed |
| `ctx.instantiate(prefab or id, point, rotation, parent)` | the new object's id or `-1` |
| `ctx.create_object("Name", point, parent)` | an empty object |
| `ctx.prepare_prefab(prefab, count)` | prepare instances in the background |
| `id.add_component(name, fields)`, `id.set_component(name, fields)`, `id.remove_component(name)` | add, change, remove a component |
| `id.component_settings(name)`, `id.has_component(name)` | the fields of a component; whether it is there |
| `id.enable_component(name, yes/no)`, `id.component_enabled(name)` | switch it on and off; whether it is on |
| `ctx.prefabs_left(prefab)` | how many more can be created |
| `ctx.broadcast("function", value)` | call it on everyone |

More: [[Objects from Scripts|Objects-from-Scripts]], [[Scripts Together|Scripts-Together]]. The old way, `ctx.nodes` and `position_of(ctx.nodes, id)`, works too.

## Contacts and rays

| Property | | What it is |
| --- | --- | --- |
| `ctx.touching`, `ctx.entered`, `ctx.exited` | R | who it touches; began and stopped touching |
| `ctx.contact` | R | inside `on_…enter`: `#{id, point, normal, depth, velocity}` or `()` |
| `ctx.move`, `ctx.simple_move` | W | the Character Controller: a move for this tick; a speed |
| `ctx.add_force`, `ctx.add_torque` | W | a force for this tick, like the functions above |

Functions: `ctx.contact_with(id)`, `ctx.raycast(…)`, `ctx.raycast_many(…)`, `ctx.raycast_all(…)`, `ctx.sphere_cast(…)`, `ctx.overlap_sphere(…)`, `ctx.can_see(id)`.

## Input

| Property | | What it is |
| --- | --- | --- |
| `ctx.input_x`, `ctx.input_z` | R | movement, from −1 to 1 |
| `ctx.input`, `ctx.pressed`, `ctx.released` | R | actions: `ctx.pressed.fire` |
| `ctx.actions`, `ctx.listening` | R | the names of the actions; whether the game waits for a key |
| `ctx.typed` | R | letters typed since the last tick, in the layout of the player; empty while an input field is typed into |
| `ctx.mouse`, `ctx.mouse_x`, `ctx.mouse_y` | R | the mouse in pixels from the top left corner |
| `ctx.mouse_dx`, `ctx.mouse_dy`, `ctx.scroll` | R | mouse movement and wheel in this tick |
| `ctx.cursor_visible`, `ctx.cursor_locked` | RW | whether the cursor shows; is held in the window |
| `ctx.player`, `ctx.joined`, `ctx.device` | R | this object's player and its device |
| `ctx.join_player` | W | add a player: 0 the keyboard, 1–4 gamepads |
| `ctx.hovered`, `ctx.selected` | R | the object under the cursor; the selected one |
| `ctx.select` | W | select an object; `-1` deselects |
| `ctx.screen`, `ctx.rect` | R | the size of the screen; an element's place `[x, y, width, height]` |

Functions: `ctx.key(name)`, `ctx.key_down(name)`, `ctx.key_up(name)`, `ctx.mouse_button(n)`, `ctx.mouse_down(n)`, `ctx.mouse_up(n)`, `ctx.mouse_hit()`, `ctx.mouse_ray()`, `ctx.screen_ray(x, y)`, `ctx.to_screen(point)`. More: [[Events and Input|Events-and-Input]].

Keys of actions: `ctx.bindings(action)`, `ctx.set_bindings(action, keys)`, `ctx.reset_bindings(action)`, `ctx.key_actions(key)`, `ctx.key_title(key, "en")`, `ctx.listen_key(seconds)`, `ctx.stop_listening()`. More: [[Key Bindings|Key-Bindings]].

`ctx.mouse_ray()` and `ctx.screen_ray(x, y)` give `()` while the game has no picture: in the first tick, in `start`, and in a scene that runs without a window and a camera. `ctx.mouse_hit()` also gives `()` when nothing is under the mouse. Check for it: `let ray = ctx.mouse_ray(); if ray != () { … }`. `project check` puts the mouse in the middle of the main camera's view, and there is a ray from the second tick on.

## The whole game

| | What it does |
| --- | --- |
| `ctx.get_module("Modules/a.wasm")` | a fast module: `run`, `start`, `restart`, `stopped`: [[Fast Code|Fast-Code]] |
| `ctx.shift_world(vector)` | move the whole world at once, without a jump: [[Script Basics|Script-Basics]] |
| `ctx.prepare_material("Materials/Water.amat")` | load a material and compile its shader ahead of time, in the background; `true` when it is ready: [[Materials and Shaders|Materials-and-Shaders]] |
| `ctx.memory_used`, `ctx.memory_limit` | bytes that lists and meshes take; how many they may: [[Meshes from Code|Meshes-from-Code]] |
| `ctx.in_background(fast, "function", [values], "ready")` | work in the background; work of `start` has `done`, `result`, `error`, `cancel` |
| `ctx.create_mesh(#{ vertices, indices, … })` | make a mesh: [[Meshes from Code|Meshes-from-Code]] |
| `ctx.build_nav_mesh()`, `ctx.build_nav_mesh(centre, size)` | build the navigation mesh again in the background; a function to call may come last; the work has `done`: [[Physics in Scripts|Physics-in-Scripts]] |
| `ctx.add_scene("Scenes/Cave", point, "function")` | load a scene on top of this one; it has `progress`, `ready`, `root`, `error`, `unload` |
| `ctx.load_scene("Scenes/Level2")` | go to another scene of the project; it is got ready in the background, and this one goes on until then |
| `ctx.loading_scene` | name of the scene being got ready, or `()` |
| `ctx.save("name", value)`, `ctx.load("name", default)` | write to the disk and read; lists of `bytes`, `ints`, `floats` of any size, in the background |
| `ctx.has_save("name")`, `ctx.delete_save("name")`, `ctx.delete_all_saves()` | whether it is there; delete |
| `ctx.quit()` | end the game |
| `ctx.destroy` | W: `true` destroys the script's object |

## Without ctx

`vec3`, `color`, `hsv`, `euler`, `angle_axis`, `look_rotation`, `lerp`, `slerp`, `inverse_lerp`, `remap`, `clamp`, `clamp01`, `move_towards`, `smooth_damp`, `smoothstep`, `delta_angle`, `lerp_angle`, `move_towards_angle`, `repeat`, `ping_pong`, `noise`, `distance`, `dot`, `cross`, `normalize`, `angle`, `reflect`, `project`, `project_on_plane`, `clamp_length`, `random`, `random_int`, `random_of`, `random_direction`, `random_in_sphere`, `random_in_circle`, `random_seed`: [[Vectors and Math|Vectors-and-Math]].

Lists of numbers `floats`, `ints`, `bytes`: `fill`, `append`, `write`, `slice`, `copy`, `resize`, `clear`, `to_array`, `kind`. A mesh: `set`, `update`, `update_indices`, `free`, `vertex_count`, `index_count`, `bounds_min`, `bounds_max`, `freed`: [[Meshes from Code|Meshes-from-Code]].

Lists: `len`, `push`, `pop`, `remove`, `contains`, `sort`, `map`, `filter`. Maps: `keys`, `values`, `contains`, `remove`. Text: `len`, `to_upper`, `split`, `contains`, `replace`. A vector to a list: `to_array`.

## Limits

| What | How many |
| --- | --- |
| Scripts on an object / in a scene | 32 / 8192 |
| Size of a script file | 256 KB |
| Operations in one call of a function | 10,000,000, set in **File › Build Settings › Operations a call** |
| Functions in one file | 256 |
| Entries in `ctx.state` / values in them | 256 / 16,384 |
| A name in `ctx.state`, `ctx.fields`, `ctx.globals` and in the maps inside them | 64 letters of any alphabet |
| Timers / messages waiting | 4096 / 4096 |
| Instances of one prefab | 2000 |
| Saved values / size of one | 1024 / 64 KB; lists of `bytes`, `ints`, `floats` up to 512 MiB together |
