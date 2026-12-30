<!-- Made from the code by the test wiki_lists_every_command. Do not edit by hand. -->
[[Русский|Команды-редактора]] · **English**

Everything the editor can do is a command. The editor's windows, plugins and outside programs all use them, so any action of the mouse can be repeated by a command. How to call them is told in [[Your Own Plugin|Your-Own-Plugin]].

**Read** changes nothing, **change** can be undone (Ctrl+Z).

### activate_constraint

*change* — Unity's Activate: set the constraint's offsets so its object keeps its current pose, and switch it on; with zero: true (Unity's Zero) clear the offsets so the object snaps to its sources. Undoable.

Input: `id` (integer), `kind` (string), `zero` (boolean, optional).

### add_animation

*change* — Add a legacy Animation (no clips yet) to the given objects (default: the selection). One undo step.

Input: `ids` (array, optional).

### add_animator

*change* — Add an Animator to an object (undoable), with the .aanim clips of the model under it. Imported glTF models get one on their root automatically. Scripts on the object (or a child) switch clips with ctx.play_animation = "Name" or, over some seconds, ctx.play_animation("Name", 0.2), and stop with ctx.stop_animation = true.

Input: `id` (integer).

### add_audio

*change* — Add an Audio Source to an object, optionally with a clip (wav, ogg, mp3 or flac relative to the asset root). Scripts play it with ctx.play_sound = true and stop it with ctx.stop_sound = true.

Input: `clip` (string / null, optional), `id` (integer).

### add_audio_component

*change* — Add an audio component with default settings to the given objects (default: the selection): kind is listener, reverb_zone, chorus, distortion, echo, high_pass, low_pass or reverb. One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_camera

*change* — Give objects (default: the selection) a Camera (Add Component › Rendering › Camera); the first becomes the main camera if there is none. One undo step.

Input: `ids` (array, optional).

### add_collider

*change* — Add a Box, Sphere, Capsule, Mesh or Terrain Collider fitted to the object's mesh, to id, ids or (default) the selection. A Mesh Collider needs a mesh, a Terrain Collider a Terrain.

Input: `id` (integer, optional), `ids` (array, optional), `shape` ("box" / "sphere" / "capsule" / "mesh" / "terrain").

### add_constraint

*change* — Add a constraint with default settings (no sources yet) to the given objects (default: the selection). One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_effect

*change* — Add an effect component with default settings to the given objects (default: the selection): kind is halo, lens_flare, line_renderer, trail_renderer, projector, visual_effect, billboard_renderer, sprite_shape_renderer, sprite_mask, particle_system_force_field, wind_zone, grid, volume, terrain (generates its mesh; beside another mesh it is on a hidden node; one on an object), tilemap (adds its Tilemap Renderer too), tilemap_renderer (adds the Tilemap it draws), video_player, playable_director, ui_document, flare_layer, lod_group, light_anchor (moves its light around the target), light_probe_group, light_probe_proxy_volume, occlusion_area, occlusion_portal, reflection_probe, skybox, sorting_group, sprite_renderer, streaming_controller, decal_projector, canvas_renderer or text_mesh (a text in the world, without a Canvas). One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_event_component

*change* — Add an event component with default settings to the given objects (default: the selection): kind is event_system, standalone_input_module (adds the Event System too), physics_raycaster (on a camera), graphic_raycaster or event_trigger. One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_light

*change* — Give objects (default: the selection) a point Light (Add Component › Rendering › Light); edit it with edit_light. One undo step.

Input: `ids` (array, optional).

### add_mesh_component

*change* — Add a Mesh Filter (no mesh yet), a Mesh Renderer (back on a mesh whose renderer was removed) or a Skinned Mesh Renderer (only on a rigged model's mesh) to the given objects (default: the selection). One undo step.

Input: `ids` (array, optional), `kind` ("mesh_filter" / "mesh_renderer" / "skinned_mesh_renderer").

### add_nav_component

*change* — Add a navigation component (see set_nav_component) with default settings to the given objects (default: the selection); an agent's base offset lifts its mesh onto the floor. One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_object

*change* — Create an object and select it: type empty, camera, directional_light, point_light, spot_light, audio_source, particle_system, event_system (an EventSystem with its Standalone Input Module; one per scene), canvas (a screen Canvas with Rect Transform, Canvas Scaler and Graphic Raycaster, plus an EventSystem object when the scene has none), a ready element of the interface with all its parts linked: text, image, button, toggle, slider, scrollbar, scroll_view, dropdown, input_field, panel (in the parent when it is on a canvas, else on the first canvas, else on a new one), cube, sphere, cylinder, capsule, plane, quad or circle; optional parent id; optional at [x, y, z]: a point of the world (cameras and lamps are put above it), or for a child its place in the parent. Without at: the middle of the world. Returns {id}.

Input: `at` (array / null, optional), `parent` (integer / null, optional), `type` (string).

### add_object_target

*read* — Add Object window context: {open, parent (id or null), parent_name, at (where the Scene view looks, or the middle of the parent), generation}. Create with add_object {type, parent, at}, then close with close_add_object.

### add_particles

*change* — Add a Particle System with default settings to an object (undoable). Scripts control it with ctx.play_particles = true, ctx.stop_particles = true and ctx.emit_particles = N.

Input: `id` (integer).

### add_physics

*change* — Add a physics component with default settings to the given objects (default: the selection); joints and Constant Forces add a Rigidbody when missing. One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_player_component

*change* — Add a Player Input (up to four per scene) or the Player Input Manager (one) with default settings to the given objects (default: the selection). One undo step.

Input: `ids` (array, optional), `kind` (string).

### add_rigidbody

*change* — Make objects (id, ids or the selection) dynamic Rigidbodies; objects without a collider get a box fitted to the mesh.

Input: `id` (integer, optional), `ids` (array, optional).

### add_script

*change* — Add a script component (an existing .rhai file) after the object's other scripts; the same script may be added several times. The source is validated.

Input: `id` (integer), `path` (string).

### add_ui_component

*change* — Add a layout or UI component (see set_ui_component) with default settings to the given objects (default: the selection). A Canvas Scaler adds the Canvas too; an object has one layout group, one graphic and one control; a control's target graphic is the object's own. One undo step.

Input: `ids` (array, optional), `kind` (string).

### aim_constraint

*read* — Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.

Input: `id` (integer).

### animation

*read* — Animation (legacy) section context: {id, kind, settings (AnimatorSettings or null), clips [{path, name, duration} or {path, error}], available (clip files), has_animator, playing, selection}.

Input: `id` (integer).

### animation_keys

*change* — Keys of the open clip: action add (a key of what the clip has there), move, copy or delete; keys [ [object id, time], …], the id of the Animator meaning everything the clip moves; by: seconds, for move and copy. Moved and copied keys take the place of those that are there. Undoable.

Input: `action` ("add" / "move" / "copy" / "delete"), `by` (number, optional), `keys` (array).

### animation_window

*read* — What the Animation window shows: {open, in_game, selected, selected_name, near: the Animator of the selection {id, name, clips} or null}; with an open clip also {id (the Animator's object), name, clips [{path, name, error, changed}], clip, clip_name, time, duration, looping (null: as the Animator is set), events [{time, name, value}], rate, playing, recording, whole, ik, all_bones, also, changed (not saved), imported (an import of the model makes the file anew), foreign (of another skeleton: save a copy to edit it), moved (objects it moves), times (of all keys), rows [{id, name, times}] (of the selected bones, or all), ends [{id, name, held {id, name} or null}] (hands and feet)}.

### animator

*read* — Animator section context: {id, settings: {clips: [.aanim paths], clip (start index), play_on_start, looping, speed, layers: [{name, bones: [names or paths], weight 0..1, additive, looping, clip (start index or null)}]} or null, clips: [{path, name, duration, channels, retargeted (made for another humanoid skeleton and retargeted), mapped (bones it drives then), missing (channels without a bone), dropped (what a retargeted clip loses and why, or null)} or {path, error}], available: [.aanim files], avatars: [.aavatar files], controllers: [.acontroller files], bones: [paths of the objects under it; only with root_motion], preview: clip index or null, playing, selection}.

Input: `id` (integer).

### animator_graph

*read* — What the Animator window shows: {open, in_game, near: the Animator of the selection {id, name, controller (.acontroller or null)} or null, error}; with an open controller also {path, id and name of the object whose Animator is watched, controller (see set_animator_graph), clips (names of the clips the Animator has), changed (not saved), running: {values (of the parameters, in their order), layers [{state, from, share (of the transition, 0..1), phase (0..1)}]} or null}.

### apply_override

*change* — Give one thing a prefab instance has of its own to its file and to the other instances. token: from overrides of the prefab command.

Input: `id` (integer), `token` (string).

### apply_prefab

*change* — Write the prefab instance containing the object to its file and update every other instance (they keep their own name, parent and position).

Input: `id` (integer).

### articulation_body

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### aspect_ratio_fitter

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### asset

*read* — Asset inspector context of a resource: {path, kind, size, uses, material (a .amat definition), resources (textures and shaders for materials), image: {width, height}, audio: {seconds, sample_rate, previewing}, model: {vertices, triangles}, data_asset: {script, fields, values, set} or {error} for .adata files, script_fields (how many public fields a script declares), error}.

Input: `path` (string).

### assign_material

*change* — Assign an existing material by name, or clear the assignment with null.

Input: `id` (integer), `name` (string / null).

### attach_script

*change* — Add an existing .rhai script to the object as another script component.

Input: `id` (integer), `path` (string).

### audio

*read* — Audio section context: the object's Audio Source {clip, volume, pitch, loop, play_on_start, spatial, range} or null, audio files in the project, and whether its clip is being previewed.

Input: `id` (integer).

### audio_effects

*read* — Audio components section context: {id, effects: {listener, reverb_zone {min_distance, max_distance, room, decay_time, damping}, chorus {dry, wet, delay_ms, rate, depth}, distortion {level}, echo {delay_ms, decay, dry, wet}, high_pass {cutoff, resonance}, low_pass {cutoff, resonance}, reverb {dry, room, decay_time, damping}} (absent components omitted), source (has an Audio Source), listener_elsewhere (name of another object with the Audio Listener or null), playing}.

Input: `id` (integer).

### billboard_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### bring_files

*change* — Copy files and folders from outside of the project, as when they are dropped on the window: into folder (a folder of the project), or models into Models/ and, imported, to the point at [x, y, z] of the scene. Nothing is overwritten; files a .gltf or an .obj needs come along. The work goes on in the background, the Console tells its end. Control channel only.

Input: `at` (array, optional), `folder` (string, optional), `paths` (array).

### build

*change* — Build the game into the engine's builds folder in the background, with the Build Settings of ProjectSettings.json (development, sound). run: start the game when the build succeeds. A scene the editor was started with or request_open asked for is opened first (control channel); without objects in the scene it is an error. Progress and the result are in build_status and the Console, with warnings where scripts put paths of files together.

Input: `run` (boolean, optional).

### build_status

*read* — Build Settings panel context: {settings: {development, sound, run_after}, product_name, window: {width, height, fullscreen} (the player window), building, seconds (of the running build), last: {ok, path, error, seconds, launched} or null, available (a builder is installed)}.

### button

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### canvas

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### canvas_group

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### canvas_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### canvas_scaler

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### character_controller

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### character_joint

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### clear_console

*change* — Remove all console lines.

### clear_profiler

*change* — Drop the recorded profiler samples.

### close_add_object

*change* — Close the Add Object window.

### close_prefab

*change* — Go back from Prefab Mode to the scene as it was. save: true writes the changes first, false loses them; without it unsaved changes are an error on the control channel, elsewhere the window asks the user ({closed: false, waiting}). Returns {closed}.

Input: `save` (boolean, optional).

### cloth

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### configurable_joint

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### console

*read* — Editor console: {entries: [{seq, level (info|warning|error), source, text, path, line, time}], counts, playing}. Script print/debug output and errors appear here while the game plays.

### console_settings

*change* — Console options {clear_on_play}: clear the console when Play starts.

Input: `clear_on_play` (boolean).

### constant_force

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### content_size_fitter

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### copy_objects

*read* — Copy objects (default: the selection) with children and components into a clip (JSON) for paste_objects.

Input: `ids` (array, optional).

### create_data_asset

*change* — Create a data asset (Unity's ScriptableObject) Data/&lt;Script>.adata from a data script declaring fn fields(); returns its path and selects it. Scripts take it in a data("Script") field.

Input: `script` (string).

### create_file

*change* — Create a file {parent, name, template: script (.rhai behaviour) | scene (empty .ascene) | material (.amat with default settings) | text, unique}. Returns {path}.

Input: `name` (string), `parent` (string, optional), `template` ("script" / "scene" / "material" / "text"), `unique` (boolean, optional).

### create_folder

*change* — Create a folder {parent ("" = root), name, unique}; unique picks "name 1" etc. when taken. Returns {path}.

Input: `name` (string), `parent` (string, optional), `unique` (boolean, optional).

### create_material

*change* — Create a material file (.amat, default settings) in a folder of the asset root; assign it to object id when given. Returns {path}.

Input: `folder` (string), `id` (integer / null, optional), `name` (string).

### create_prefab

*change* — Save an object with its children and components as a .aprefab file (folder relative to the asset root, default Prefabs) and make the object an instance of it. Returns {path}.

Input: `folder` (string, optional), `id` (integer).

### create_script

*change* — Create Scripts/&lt;name>.rhai from the default template and add it to the object as another script component.

Input: `id` (integer), `name` (string).

### create_ui_document

*change* — Write a starter UI Toolkit document (UI/Document.uxml with its .uss: a panel with a title, a score label, a health bar, a Start button and a Sound toggle) and set it as the source of the UI Document on id (undoable). Returns the new .uxml path.

Input: `id` (integer).

### decal_projector

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### dropdown

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### duplicate

*change* — Duplicate objects (default: the selection) next to the originals; the copies become the selection. Returns their ids.

Input: `ids` (array, optional).

### duplicate_file

*change* — Copy a file or folder next to itself as "name 1". Returns {path}.

Input: `path` (string).

### edit_avatar

*change* — Change the avatar of a model (path: the .fbx/.gltf/.glb or its avatar.aavatar): kind humanoid (clips of other humanoids are carried over to its bones), generic (clips play as they are, with every shift of every bone) or none; part (hips, neck, head, L./R. shoulder, upper_arm, lower_arm, hand, upper_leg, lower_leg, foot, toes, thumb1..3, index1..3, middle1..3, ring1..3, little1..3; e.g. L.foot) with bone (a path of its skeleton, null: none); detect true finds the parts anew by the names of the bones, and makes the file for a model imported before. Written to the file at once (not undoable). The import makes it; Animators name it in their settings (avatar). Returns {path, kind, parts: [{part, bone, required}], missing: [parts a humanoid needs], bones: [paths]}.

Input: `bone` (string / null, optional), `detect` (boolean, optional), `kind` ("humanoid" / "generic" / "none" / null, optional), `part` (string / null, optional), `path` (string).

### edit_camera

*change* — Edit a camera component {settings: {fov_degrees 1..179, front_fov_degrees (of what is drawn over the world; none: the same), near (0.1) and far (2000) metres between which it sees, orthographic (null; else metres from the middle to the upper edge of the picture, everything in its size), clear skybox|solid_color, background [r,g,b] 0..1 (linear)}, main} of an object. With clear skybox the camera draws its object's Skybox component (or the default gradient sky).

Input: `id` (integer), `main` (boolean), `settings` (object).

### edit_light

*change* — Edit an object's Light component: settings {kind: directional|point|spot, color [r,g,b] 0..1, intensity (sun 0..32, others 0..128), range 0.1..1000, spot_angle 4..178 (full cone, degrees), shadows (sun; point and spot lights cast none), shadow_distance 5..1000 metres from the camera (default 80)}. The light shines along the object's -Z axis.

Input: `id` (integer), `settings` (object).

### edit_material

*change* — Replace a material definition by name (the full definition from project_session.object).

Input: `material` (object), `name` (string).

### edit_script_component

*change* — Change the script component in slot (see script): remove it, move it to another slot, turn it on or off, replace its script, or set a public field (value null: the script's default; object fields take an object id).

Input: `enabled` (boolean, optional), `field` (string, optional), `id` (integer), `move_to` (integer, optional), `path` (string, optional), `remove` (boolean, optional), `slot` (integer), `value` (any, optional).

### edit_selected

*change* — Change the local transforms of all selected objects in one undo step: {field translation|rotation|scale, axis 0..2, value (radians for rotation), keep_proportions (scale: the other axes change by the same factor)}, or {reset: true}.

Input: `axis` (integer, optional), `field` ("translation" / "rotation" / "scale", optional), `keep_proportions` (boolean, optional), `reset` (boolean, optional), `value` (number, optional).

### event_system

*read* — Event component section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], actions (input action names), functions {object id: [script functions taking (ctx, event)]} (Event Trigger only), has_camera, event_system {id, name, module} or null, playing}. See set_event_component for the settings.

Input: `id` (integer).

### event_trigger

*read* — Event component section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], actions (input action names), functions {object id: [script functions taking (ctx, event)]} (Event Trigger only), has_camera, event_system {id, name, module} or null, playing}. See set_event_component for the settings.

Input: `id` (integer).

### export_material

*change* — Save a named scene material as Materials/&lt;name>.amat; its objects use the file from then on. Returns {path}.

Input: `name` (string).

### files

*read* — Project resources under the asset root: {root, entries: [{path, dir, size, kind}], truncated, selected, scene (open scene path or null), dirty}. kind: folder, scene, script, shader, image, model, audio, data, text, file.

### fit_collider

*change* — Resize an object's collider to its mesh bounds.

Input: `id` (integer).

### fixed_joint

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### flare_layer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### frame_object

*change* — Show an object with its children whole in the Scene view (F, or a double click in the Hierarchy) and select it. Objects of the interface have no place in the scene: they are only selected.

Input: `id` (integer).

### graphic_raycaster

*read* — Event component section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], actions (input action names), functions {object id: [script functions taking (ctx, event)]} (Event Trigger only), has_camera, event_system {id, name, module} or null, playing}. See set_event_component for the settings.

Input: `id` (integer).

### grid

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### grid_layout_group

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### halo

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### hinge_joint

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### horizontal_layout_group

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### image

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### import_model

*change* — Import a .gltf/.glb/.fbx/.obj model of the asset root: meshes, textures, materials, skins and animation clips (anim-N.aanim) go to a folder beside it, and &lt;name>.aprefab holds the model (drag it into the scene). Animation-only files (Mixamo "without skin") give clips to add to an Animator. Returns {prefab, folder, nodes, meshes, triangles, warnings}.

Input: `path` (string).

### input_field

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### inspect

*read* — Inspector context: {object} for the selected object or {file} for the selected resource.

### instantiate_prefab

*change* — Place an instance of a .aprefab file, or of a .gltf/.glb/.fbx/.obj model (imported first when needed): optional parent object and a ground point [x, y, z] (the root keeps its authored height above it). Returns {id} of the new root (selected).

Input: `at` (array, optional), `parent` (integer / null, optional), `path` (string).

### layout_element

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### lens_flare

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### light_anchor

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### light_probe_group

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### light_probe_proxy_volume

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### lighting

*read* — Scene lighting: the sun (directional: direction toward the light, linear color 0..1, intensity 0..32), environment (light from all around and reflections; source: sky, what the main camera shows behind the scene, or studio, a room with three lamps), post-processing (exposure, bloom), fog (meshes and particles go over into its linear color with the distance: linear from start to end metres, exponential kinds by density 0..1), shadows, local lights, normal mapping and antialiasing (samples of each pixel at the edges).

### lighting_overview

*read* — The Lighting window's context: {settings (as lighting), lights: [{id, name, kind, ignored, selected}], from_objects (light objects drive the scene; otherwise the default sun in settings.directional is used)}.

### line_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### lod_group

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### log

*change* — Write a console line {level: info|warning|error, text, path?, line?} (source: plugin).

Input: `level` ("info" / "warning" / "error", optional), `line` (integer / null, optional), `path` (string / null, optional), `text` (string).

### look_at_constraint

*read* — Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.

Input: `id` (integer).

### mask

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### material

*read* — Material section context: assigned material, its definition, all material names and usable resources.

Input: `id` (integer).

### mesh_filter

*read* — Mesh section context: {id, kind, settings (or null without the component), selection, mesh (the object's asset), playing}; mesh_filter adds meshes [{path, label}] (built-in primitives and the project's model meshes), mesh_renderer adds material, materials and has_mesh, skinned_mesh_renderer adds bones, root_bone, material and materials.

Input: `id` (integer).

### mesh_renderer

*read* — Mesh section context: {id, kind, settings (or null without the component), selection, mesh (the object's asset), playing}; mesh_filter adds meshes [{path, label}] (built-in primitives and the project's model meshes), mesh_renderer adds material, materials and has_mesh, skinned_mesh_renderer adds bones, root_bone, material and materials.

Input: `id` (integer).

### move_file

*change* — Move a file or folder {path, to (folder, "" = root)}; references of the open scene follow. Returns {path}.

Input: `path` (string), `to` (string, optional).

### nav_mesh_agent

*read* — Navigation section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], baked {walkable (floor cells), cell (metres)} or null, playing}; agents add on_navmesh, links start_connected and end_connected (null without floors or ends).

Input: `id` (integer).

### nav_mesh_obstacle

*read* — Navigation section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], baked {walkable (floor cells), cell (metres)} or null, playing}; agents add on_navmesh, links start_connected and end_connected (null without floors or ends).

Input: `id` (integer).

### new_animation

*change* — Make a clip without keys for the Animator on object id (one is added when there is none), open it and turn recording on. path: an .aanim file that is not there yet (default: a free name in Animations); duration: seconds, 1 by default. Returns the path.

Input: `duration` (number, optional), `id` (integer), `path` (string / null, optional).

### new_animator_graph

*change* — Make a controller for the Animator on object id, with a state for each of its clips, give it to the Animator and open it. path: an .acontroller file that is not there yet (default: a free name in Animations). Returns the path.

Input: `id` (integer), `path` (string / null, optional).

### new_material

*change* — Create a material with default settings and assign it to the object.

Input: `id` (integer), `name` (string).

### new_project

*change* — Create a project in a folder (File › New Project) and open it: path is absolute, the folder is missing or empty. Fails when the open scene has unsaved changes, unless discard_changes is true. Returns {root, scene}. Control channel only.

Input: `discard_changes` (boolean, optional), `path` (string).

### nodes

*read* — Scene objects in document order with parent, name, camera flag and asset, plus the selection and the generation/revision guards.

### object

*read* — One object with name, parent, transform and its camera, collider, script and material components.

Input: `id` (integer).

### occlusion_area

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### occlusion_portal

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### off_mesh_link

*read* — Navigation section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], baked {walkable (floor cells), cell (metres)} or null, playing}; agents add on_navmesh, links start_connected and end_connected (null without floors or ends).

Input: `id` (integer).

### open_animation

*change* — Open a clip of the Animator on object id in the Animation window (clip: its .aanim path; none: the one of the start); id null closes it. The Scene view shows the clip at the time of the window.

Input: `clip` (string / null, optional), `id` (integer / null).

### open_animator_graph

*change* — Open the controller of the Animator on object id, or of the file path, in the Animator window; both null: close it.

Input: `id` (integer / null, optional), `path` (string / null, optional).

### open_build_folder

*change* — Show the folder of the last successful build in the OS file manager.

### open_external

*change* — Open a script, shader, image, model, audio, data or text file with the OS default application.

Input: `path` (string).

### open_prefab

*change* — Open a .aprefab file for editing (Prefab Mode): the Hierarchy and the Scene tab show only its objects, all other commands work on them, save writes the file and updates the instances of the scene, undo has a history of its own. The scene is put aside with its changes, history and running game. An open prefab with unsaved changes is an error on the control channel; elsewhere the window asks the user first and the reply is {opened: false, waiting}. A scene that is being opened comes first. Returns {opened, prefab: {path, name, root, dirty, auto_save, changed_outside, playing}}.

Input: `path` (string).

### outline

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### paint_tiles

*change* — Paint the Tilemap's brush tile into cells [ [x, y]…] (≤4096) of the Tilemap on id, or erase them (erase true). One undo step.

Input: `cells` (array), `erase` (boolean, optional), `id` (integer).

### parent_constraint

*read* — Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.

Input: `id` (integer).

### particle_system_force_field

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### particles

*read* — Particle section context: {id, settings: {shape billboard|cube|sphere, rate, burst, lifetime, speed, spread_degrees, gravity, size [start,end], color_start, color_end, brightness, max_particles, looping, play_on_start, world_space, texture, soft_edges, blend alpha|additive} or null, selection, images (PNG/JPEG files of the project)}.

Input: `id` (integer).

### paste_objects

*change* — Paste a clip from copy_objects. parent: an object id or null (scene root) keeps world positions; omitted pastes next to the originals. Returns the new ids, which become the selection.

Input: `clip` (object), `parent` (integer / null, optional).

### physics_raycaster

*read* — Event component section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], actions (input action names), functions {object id: [script functions taking (ctx, event)]} (Event Trigger only), has_camera, event_system {id, name, module} or null, playing}. See set_event_component for the settings.

Input: `id` (integer).

### pin_bone

*change* — Hold a hand or a foot (id: one of the ends of animation_window) at an object as they are now, whatever is changed in the clip after that, or let it go (target null). With apply true all of the open clip is made so that what is held stays at its object (undoable).

Input: `apply` (boolean, optional), `id` (integer / null, optional), `target` (integer / null, optional).

### play

*change* — Start the game in the Game tab (the ▶ button); a game that runs goes on. A scene the editor was started with or request_open asked for is opened first. Returns {playing} or the error that kept it from starting. Errors of scripts appear in console. Control channel only.

### playable_director

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### player_input

*read* — Player Input / Player Input Manager section context: {id, kind, settings (or null without the component), selection, actions (input action names), gamepad_bindings (an action binds a gamepad control), players [{id, name}] (Player Input objects in player order), manager {id, name} or null, playing}.

Input: `id` (integer).

### player_input_manager

*read* — Player Input / Player Input Manager section context: {id, kind, settings (or null without the component), selection, actions (input action names), gamepad_bindings (an action binds a gamepad control), players [{id, name}] (Player Input objects in player order), manager {id, name} or null, playing}.

Input: `id` (integer).

### pose_bone

*change* — Give a bone or object under the Animator of the open clip a local transform {translation, rotation (radians), scale} at the time shown: a key, or with whole on a change of the whole clip. Undoable.

Input: `id` (integer), `transform` (object).

### position_as_uv1

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### position_constraint

*read* — Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.

Input: `id` (integer).

### prefab

*read* — Prefab section context: {id, instance: {root, path, is_root, exists, modified, count, overrides: [{token, kind: field|added|removed|material, object, name, path, before, now}]} or null} for the object or the instance it belongs to.

Input: `id` (integer).

### prefab_mode

*change* — The prefab open for editing: {prefab: {path, name, root, dirty, auto_save, changed_outside, playing} or null}. auto_save: write every change to the file at once. keep: when another program changed the file (changed_outside), mine goes on with what is open, file takes what is in the file.

Input: `auto_save` (boolean, optional), `keep` ("mine" / "file", optional).

### preview_animator

*change* — Play clip `clip` (index into the Animator's clips) of an object's Animator in the Scene view in Edit mode, or stop the preview with clip null (nothing is saved).

Input: `clip` (integer / null), `id` (integer).

### preview_audio

*change* — Play an object's Audio Source clip once in the editor (2D, with its volume, pitch and loop); null id stops the preview.

Input: `id` (integer / null).

### preview_clip

*change* — Play a sound file of the asset root once in the editor (the asset inspector); null stops it.

Input: `path` (string / null).

### profiler

*read* — Profiler panel context: {recording, count, latest: {frame_ms, game_ms, ticks, playing, submitted, visible, draw_calls, shadow_draw_calls, cull_ms, encode_ms, gpu_ms, particles}, average: {frame_ms, fps, game_ms, draw_calls}, max: {frame_ms, game_ms}, frame_ms: [..], game_ms: [..], scene: {objects, scripts, bodies, lights, particle_systems, audio_sources}}. Samples are editor frames (last 300).

### profiler_settings

*change* — Pause or resume recording profiler samples: {recording}.

Input: `recording` (boolean).

### project_settings

*read* — Project Settings (ProjectSettings.json in the asset root): {settings: {version, product_name, window: {width, height, fullscreen}, input: [{name, negative: [key], positive: [key]}], build: {development, sound, run_after}, network: {enabled: scripts may talk to other computers}, script_memory_mb: most MiB of the lists and meshes of scripts, script_operations: most operations of one call of a script, audio_voices: most sounds at once}, keys: bindable key names, playing, error (an invalid file; settings are then the defaults)}.

### projector

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### raw_image

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### rect_mask_2d

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### rect_transform

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### redo

*change* — Redo the last undone project change. Returns {changed, can_undo, can_redo}.

### reflection_probe

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### refresh_files

*change* — Scan the asset root again now (the listing is otherwise refreshed every 1.5 s).

### reimport_model

*change* — Import a .gltf/.glb/.fbx/.obj model again, replacing its generated folder and prefab (the previous ones come back if the import fails). Use after re-exporting a model or after an engine update that imports more (bones, animations). Returns what import_model returns.

Input: `path` (string).

### remove_animation_value

*change* — Take away the key set_animation_value made at a time (the time shown without it); with all true, every key of that value: the clip leaves it alone then. Undoable.

Input: `all` (boolean, optional), `id` (integer), `property` (string / object), `time` (number / null, optional).

### remove_animator

*change* — Remove an object's Animator (undoable); its model stays in its rest pose.

Input: `id` (integer).

### remove_audio

*change* — Remove an object's Audio Source (undoable).

Input: `id` (integer).

### remove_audio_component

*change* — Remove an audio component (see add_audio_component) from an object (undoable).

Input: `id` (integer), `kind` (string).

### remove_camera

*change* — Remove an object's Camera (undoable).

Input: `id` (integer).

### remove_collider

*change* — Remove an object's collider; pass generation/revision from project_session.object to reject stale edits.

Input: `generation` (integer, optional), `id` (integer), `revision` (integer, optional).

### remove_constraint

*change* — Remove a constraint from an object (undoable).

Input: `id` (integer), `kind` (string).

### remove_effect

*change* — Remove an effect component (see add_effect) from an object (undoable).

Input: `id` (integer), `kind` (string).

### remove_event_component

*change* — Remove an event component (see add_event_component) from an object (undoable). The Event System stays while its Standalone Input Module is there.

Input: `id` (integer), `kind` (string).

### remove_light

*change* — Remove an object's Light (undoable).

Input: `id` (integer).

### remove_mesh_component

*change* — Remove a Mesh Filter (the object loses its mesh), Mesh Renderer or Skinned Mesh Renderer (the mesh is no longer drawn). Undoable.

Input: `id` (integer), `kind` ("mesh_filter" / "mesh_renderer" / "skinned_mesh_renderer").

### remove_nav_component

*change* — Remove a navigation component from an object (undoable).

Input: `id` (integer), `kind` (string).

### remove_particles

*change* — Remove an object's Particle System (undoable).

Input: `id` (integer).

### remove_physics

*change* — Remove a physics component from an object (undoable).

Input: `id` (integer), `kind` (string).

### remove_player_component

*change* — Remove a Player Input or the Player Input Manager from an object (undoable).

Input: `id` (integer), `kind` (string).

### remove_rigidbody

*change* — Remove an object's Rigidbody; its collider, trigger flag and physic material stay.

Input: `id` (integer).

### remove_ui_component

*change* — Remove a layout component from an object (undoable). The Canvas stays while its Canvas Scaler is there.

Input: `id` (integer), `kind` (string).

### rename

*change* — Rename an object; its transform is unchanged.

Input: `id` (integer), `name` (string).

### rename_file

*change* — Rename a file or folder {path, name (with extension)}; references of the open scene follow. Returns {path}.

Input: `name` (string), `path` (string).

### reparent

*change* — Move an object under parent (null: scene root), keeping its world transform. Pass generation and revision from project_session.nodes to reject stale edits.

Input: `generation` (integer, optional), `id` (integer), `parent` (integer / null), `revision` (integer, optional).

### request_add

*change* — Open the editor's object catalog to add an object, optionally under a parent.

Input: `parent` (integer / null, optional).

### request_delete

*change* — Ask the editor to delete objects ({id} or {ids}; default: the selection); the person confirms gameplay changes in the usual dialog.

Input: `id` (integer, optional), `ids` (array, optional).

### request_delete_file

*change* — Ask the editor to delete a file or folder; the user confirms in a dialog. Files used by the open scene are refused.

Input: `path` (string).

### request_open

*change* — Open a scene file (.ascene, .axiom.json) of the asset root. When the open scene has unsaved changes, the editor asks the user in its window first: the reply is then {opened: false, waiting: why} and the scene is not open yet. discard_changes: true (control channel only) opens it without asking. On the control channel the reply {opened: true, scene} comes when the scene is open; plugins get {opened: false} at once.

Input: `discard_changes` (boolean, optional), `path` (string).

### restart_particles

*change* — Start the Scene view's particle preview over (edit mode only; nothing is saved).

### reveal

*change* — Show a resource in the OS file manager ("" = the asset root).

Input: `path` (string).

### revert_animation

*change* — Give up what was changed in the open clip since it was saved. Undoable.

### revert_override

*change* — Make one thing a prefab instance has of its own as in its file again. token: from overrides of the prefab command.

Input: `id` (integer), `token` (string).

### revert_prefab

*change* — Replace the prefab instance containing the object with the file's content (keeps its name, parent and position).

Input: `id` (integer).

### rotation_constraint

*read* — Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.

Input: `id` (integer).

### save

*change* — Save the open scene, or the prefab that is open for editing, over its file (Ctrl+S). Fails for a scene that was never saved; the person uses Save As then.

### save_animation

*change* — Save the changed clips (saving the scene does it too): without copy those of paths, or all; the running game has changes at once. With copy the open clip goes to another file: path (default: a free name beside the model), replace true: it takes the place of the old one in the Animator under the same name (default), false: it comes beside it, named like the file. A clip of another skeleton becomes one of this. Returns the paths written.

Input: `copy` (boolean, optional), `path` (string / null, optional), `paths` (array, optional), `replace` (boolean, optional).

### save_animator_graph

*change* — Write changed controllers to their files (saving the scene does it too).

### scale_constraint

*read* — Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.

Input: `id` (integer).

### scene

*read* — The open scene without its objects: name (its file without extensions), dirty (unsaved changes) and the count of its objects.

### script

*read* — Script section context: components [{slot, path, enabled, source, error, info {fields [{name, kind number|integer|toggle|text|vector|color|object|asset|choice|slider, default, min, max, options, asset}], order, functions, handlers}, info_error, values {field: value}, set [fields set on this object]}], path/source of the first script, scripts (project .rhai files), objects [{id, name}], assets [{path, kind}] (when a script has asset fields), data_assets [{path, script}] (when a script has data fields), attach_blocked, selection.

Input: `id` (integer).

### scroll_rect

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### scrollbar

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### select

*change* — Select an object by id, or clear the selection with null. mode: replace (default), toggle (Ctrl+click) or add (Shift+click).

Input: `id` (integer / null), `mode` ("replace" / "toggle" / "add", optional).

### select_all

*change* — Select every object of the scene; returns how many.

### select_file

*change* — Select a file or folder by path relative to the asset root (clears object selection).

Input: `path` (string).

### select_many

*change* — Select several objects (the last is the primary). mode: replace (default), toggle or add.

Input: `ids` (array), `mode` ("replace" / "toggle" / "add", optional).

### selectable

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### selection

*read* — Selected object ids in selection order; primary is the last.

### set_active

*change* — Switch an object on or off at the start (undoable). An object that is off waits outside the game with its children until a script switches it on (other.active = true).

Input: `active` (boolean), `id` (integer).

### set_animation

*change* — Add or replace (settings {clips: [.aanim paths], clip (default index), play_on_start, looping, speed, wrap default|once|loop|ping_pong|clamp_forever}) or remove (null) an object's legacy Animation. An object has an Animator or an Animation, not both. Undoable.

Input: `id` (integer), `settings` (object / null).

### set_animation_events

*change* — Set all events of the open clip: events [{time (seconds), name, value (a text, a number, true or false; optional)}]. When the clip passes one, on_animation_event(ctx, event) of the scripts on the Animator's object and above it is called once with #{name, value, clip, time, layer, object}. Undoable.

Input: `events` (array).

### set_animation_length

*change* — Make the open clip end at duration seconds; keys after that go. Undoable.

Input: `duration` (number).

### set_animation_looping

*change* — Whether the open clip repeats: looping true, false, or null: as the Animator that plays it is set. play_animation(…, #{ looping: … }) goes before it. Undoable.

Input: `looping` (boolean / null).

### set_animation_value

*change* — A key of the open clip for something of an object besides its place. property: "active", "color" (red, green, blue, alpha), "emission" (red, green, blue), "light" (brightness), "alpha" (of an interface element or Canvas Group) or {"shape": name}; value: that many numbers, or one number, or true/false. time: seconds, the time shown without it. animation_window lists in can what the selected object has. Undoable.

Input: `id` (integer), `property` (string / object), `time` (number / null, optional), `value` (number / boolean / array).

### set_animation_view

*change* — Change what the Animation window shows and does; omitted fields stay: time (seconds), playing, recording (moving bones and objects under the Animator, by set_transform or in the Scene view, changes the clip), whole (a change is added to all of the clip instead of making a key), also (paths of other clips of the Animator that get changes of a whole clip too), ik (moving a hand or a foot bends the arm or the leg), rate (frames a second of the time line), all_bones.

Input: `all_bones` (boolean, optional), `also` (array, optional), `ik` (boolean, optional), `playing` (boolean, optional), `rate` (number, optional), `recording` (boolean, optional), `time` (number, optional), `whole` (boolean, optional).

### set_animator

*change* — Replace an object's Animator settings: clips (list of .aanim paths under the project), clip (index played on start), play_on_start, looping, speed (-10..10; negative plays backwards), avatar (an .aavatar file or null: how the skeleton stands in rest and which bone is which part of a body; see edit_avatar), controller (an .acontroller file or null: the graph of states that says which clips play; see animator_graph), root_motion (steps and turns of the clips move the object, through its Character Controller when it has one; false by default), root_bone (the bone whose way that is, by path or name; null: the topmost that travels of the hips and what is above them). Clips animate the object's children by name path (Armature/Hips/...). Validated and undoable.

Input: `id` (integer), `settings` (object).

### set_animator_graph

*change* — Replace the open controller (undoable; a running game has it at once): {version: 1, parameters [{name, kind number|integer|flag|trigger, value (at the start; 1 and 0 for true and false)}], layers [{name, bones [names or paths; none: all], weight 0..1, additive, start (a state; empty: the first), states [{name, motion {clip: name} | {line: {by: parameter, points [{at, clip}]}} | {plane: {by: [x, y], points [{at: [x, y], clip}], directional (mixed by direction and distance from the middle, for steps to all sides; else by the places)}}, speed, speed_by (a parameter), looping (null: as the clip or the Animator is set), place [x, y]}], transitions [{from (null: any state), to, seconds, after (part of the state that has to play, 1 its end; null: do not wait), interrupt, when [{parameter, is greater|less|equal|differs|on|off, value}]}]}]}. The first layer has the whole body. Clips are named as the Animator has them, so characters can share a controller. Scripts set parameters with ctx.set_animation("speed", 2.0).

Input: `controller` (object).

### set_audio

*change* — Replace an object's Audio Source settings {clip, volume 0..1, pitch 0.1..3, loop, play_on_start, spatial, range 0.1..1000, group (sounds, music, voice or another name: its volume is that of ProjectSettings sound_volumes or what the player chose)}; validated and undoable.

Input: `id` (integer), `settings` (object).

### set_audio_effects

*change* — Replace an object's Audio Listener, Reverb Zone and audio filters with `effects` (the audio_effects shape; {} removes them); validated, one listener per scene, undoable.

Input: `effects` (object), `id` (integer).

### set_collider

*change* — Add or replace an object's collider; spec is {node, half_extents, shape, collision, dynamic, physics?: {mass, gravity_scale, damping, friction (0..100), bounciness (0..1), friction_combine and bounce_combine (average, minimum, multiply, maximum; old for scenes saved before there was a choice), rotate, trigger}}.

Input: `id` (integer), `spec` (object).

### set_constraint

*change* — Replace a constraint's settings (undoable): {active, weight 0..1, sources [{object, weight, translation_offset, rotation_offset (Parent only)}], offset (position, rotation in degrees, or scale), axes [x, y, z] constrained (Parent: translation), rotation_axes (Parent), aim_vector, up_vector, world_up scene|object_up|object_rotation_up|vector|none, world_up_vector, world_up_object (Aim), roll, use_up_object, world_up_object (Look At)}. Constraints apply in Play and in the Scene view.

Input: `id` (integer), `kind` (string), `settings` (object).

### set_data_field

*change* — Set a field of a data asset (.adata), checked against its script's field; value null returns it to the default.

Input: `name` (string), `path` (string), `value` (any, optional).

### set_effect

*change* — Replace an effect component's settings (undoable). kind: halo {color, size, brightness}; lens_flare {color, brightness, directional}; line_renderer {points [ [x,y,z]…] 2..256, world_space, looped, width [start,end], color_start, color_end, brightness, blend alpha|additive, soft_edges}; trail_renderer {time, min_vertex_distance, width, color_start, color_end, brightness, blend, soft_edges, emitting}; projector {orthographic, fov, size, aspect, near, far, color, brightness, blend multiply|additive|alpha, shape disc|square|texture, texture (project image path), falloff}; visual_effect {capacity ≤131072, rate, burst, looping, play_on_start, shape point|sphere|cone|box, radius, angle, box_size, lifetime [min,max], speed [min,max], gravity [x,y,z], drag, turbulence, frequency, swirl, color_start, color_end, brightness, size [start,end], world_space, blend}; tilemap {palette [{image, columns, rows, index, color}] ≤256, tiles [ [x, y, palette index] ] ≤65536, color, anchor [x, y] 0..1, brush (palette index painted)}; tilemap_renderer {mode chunk|individual, order_in_layer, mask_interaction none|visible_inside_mask|visible_outside_mask}; video_player {clip (.avi Motion JPEG or .gif), play_on_awake, looping, playback_speed 0..10, render_mode material_override|camera_far_plane|camera_near_plane|api_only, aspect stretch|fit_inside|fit_outside, alpha}; playable_director {play_on_awake, wrap hold|loop|none, initial_time, tracks [{kind activation|animation|audio|signal, name, target (object id or null), muted, clips [{start, duration, name}]}] ≤32 with ≤64 clips each}; ui_document {source (.uxml), sort_order, scale_mode constant_pixel_size|scale_with_screen_size, reference_resolution [w, h], scale}; flare_layer {}; lod_group {size, levels [{height 0..1 (falling), renderers [ids]}] 1..8}; light_anchor {target (id or null), yaw, pitch -90..90, roll, distance}; light_probe_group {probes [ [x,y,z] ] ≤4096}; light_probe_proxy_volume {bounding_box automatic_local|automatic_world|custom, size, origin, resolution [x,y,z] 1..32, refresh automatic|every_frame|via_scripting, quality normal|low}; occlusion_area {size, center, view_volume}; occlusion_portal {open}; reflection_probe {mode baked|custom|realtime, importance, intensity, box_projection, blend_distance, size, offset, resolution (power of two 16..2048), hdr, shadow_distance, near, far, custom (image)}; skybox {mode gradient|panorama, top, horizon, bottom, image, tint, exposure 0..8, rotation}; sorting_group {order_in_layer, sort_at_root}; sprite_renderer {image, color, flip [x, y], draw_mode simple|tiled, size [w, h] (0: the image's pixels over pixels_per_unit), pixels_per_unit, pivot [x, y] 0..1, order_in_layer, mask_interaction}; streaming_controller {mip_bias -3..3, preload}; decal_projector {image, color, size [w, h, depth], pivot [x, y, z], tiling, offset, opacity, draw_distance}; canvas_renderer {cull_transparent_mesh}; text_mesh {text (lines split by \n), size (height of a line in metres), color, alignment upper_left|upper_center|upper_right|middle_left|middle_center|middle_right|lower_left|lower_center|lower_right (the point of the text at the object), line_spacing, order_in_layer}. Omitted fields take their defaults; colours are 0..1.

Input: `id` (integer), `kind` (string), `settings` (object).

### set_event_component

*change* — Replace an event component's settings (undoable). kind: event_system {first_selected (object id or null), send_navigation_events, drag_threshold (pixels)}; standalone_input_module {horizontal, vertical, submit, cancel (input action names; vertical negative is up), actions_per_second, repeat_delay}; physics_raycaster {event_mask (collision layers), max_distance} (needs a Camera on the object); graphic_raycaster {ignore_reversed, blocking none|three_d, blocking_mask} (hits the visible objects of its hierarchy); event_trigger {entries: [{event, target (object id or null: itself), action call|play_sound|stop_sound|play_particles|stop_particles|play_animation|destroy|select, argument (function or clip name)}]}. Events: pointer_enter, pointer_exit, pointer_down, pointer_up, pointer_click, initialize_potential_drag, begin_drag, drag, end_drag, drop, scroll, update_selected, select, deselect, move, submit, cancel. Scripts receive them as fn on_&lt;event>(ctx, event).

Input: `id` (integer), `kind` (string), `settings` (object).

### set_import_settings

*change* — Keep import settings for a model, in &lt;file>.aimport beside it: settings {scale (times its size, 0.0001 to 10000), normals file|computed (smooth, with edges over 60 degrees), mesh_collider (on every object with a mesh without bones), animations, clips animator|repeat|once (whether the clips repeat; animator: as the Animator is set, or as it was chosen for a clip), materials}; the ones left out are the usual. They are used by the next import: call reimport_model for a model that was imported already. project_session.asset shows them as import {settings, pending}.

Input: `path` (string), `settings` (object).

### set_lighting

*change* — Replace the scene lighting settings (all fields, as returned by lighting); validated and undoable.

Input: `antialiasing` (0 / 2 / 4 / 8, optional), `directional` (object, optional), `environment` (object, optional), `fog` (object, optional), `local_lights` (boolean, optional), `normal_mapping` (boolean, optional), `post` (object, optional), `shadows` (boolean, optional).

### set_mesh

*change* — Set the mesh of an object's Mesh Filter (undoable): a built-in primitive path (__axiom_builtin__/cube.json …) or a model mesh manifest from project_session.mesh_filter's meshes; null empties it. Skinned meshes are refused (place the model instead).

Input: `id` (integer), `mesh` (string / null).

### set_mesh_component

*change* — Replace a renderer's settings (undoable). kind mesh_renderer: {enabled, cast_shadows off|on|shadows_only, receive_shadows, in_front (drawn over the world, with the objects under it)}; skinned_mesh_renderer: the same plus quality auto|one_bone|two_bones|four_bones and update_when_offscreen.

Input: `id` (integer), `kind` ("mesh_renderer" / "skinned_mesh_renderer"), `settings` (object).

### set_mesh_shape

*change* — How much of a shape of its mesh (a smile, a blink) an object has: weight, 1 is the whole shape; null: as the model says. The section skinned_mesh_renderer lists shapes [{name, weight, own}]. Undoable.

Input: `id` (integer), `name` (string), `weight` (number / null, optional).

### set_nav_component

*change* — Replace a navigation component's settings (undoable). nav_mesh_agent {speed, angular_speed (°/s), acceleration, stopping_distance, auto_braking, radius, height, base_offset, obstacle_avoidance, avoidance_priority 0..99, auto_traverse_off_mesh_link, max_slope (°), step_height, target (object id to follow) or null}; nav_mesh_obstacle {shape box|capsule, center, size, radius, height, carve, move_threshold, time_to_stationary, carve_only_stationary}; off_mesh_link {start, end (object ids or null), cost_override (negative: its length), bidirectional, activated, auto_update_positions}. Floors are baked when the game starts from static colliders and mesh boxes, for the largest agent.

Input: `id` (integer), `kind` (string), `settings` (object).

### set_particles

*change* — Replace an object's Particle System settings (all fields optional, defaults otherwise): shape billboard|cube|sphere, rate 0..1000/s, burst 0..2000, lifetime 0.05..30 s, speed 0..100, spread_degrees 0..180 around local +Y, gravity -10..10, size [start, end] 0..10, color_start/color_end RGBA 0..1, brightness 0..20 (unlit glow), max_particles 1..2000, looping, play_on_start, world_space, texture (project image of a billboard, empty: none), soft_edges (billboards without an image: round points fading to the edge, otherwise squares), blend alpha|additive (light). The alpha of the colours is the opacity. Validated and undoable.

Input: `id` (integer), `settings` (object).

### set_physics

*change* — Replace a physics component's settings (undoable). Joints: connected_body, anchor, axis, secondary_axis (object space), auto_connect, connected_anchor, break_force, break_torque, enable_collision; hinge use_limits/min/max, use_spring/spring/damper/target_angle, use_motor/motor_speed/motor_force (degrees); spring min_distance/max_distance/spring/damper; character low_twist/high_twist/swing1/swing2/limit_spring/limit_damper; configurable motion/angular_motion [locked|limited|free ×3], linear_limit, drives. Articulation: immovable, mass, use_gravity, damping, joint_type fixed|prismatic|revolute|spherical, anchor, axis, motion, low/high, swing, stiffness/damping/force_limit/target/target_velocity. Constant Force: force, relative_force, torque, relative_torque. Character Controller: slope_limit, step_offset, skin_width, min_move_distance, center, radius, height. Wheel: mass, radius, damping_rate, suspension_distance, force_point, center, spring, damper, target_position, forward/sideways friction, motor, steer. Cloth: stretching_stiffness, bending_stiffness, use_gravity, damping, external/random_acceleration, friction, solver_frequency, pin, collide, wind.

Input: `id` (integer), `kind` (string), `settings` (object).

### set_player_component

*change* — Replace a Player Input or Player Input Manager's settings (undoable). player_input {scheme any|keyboard_mouse|gamepad, behavior send_messages|broadcast_messages|none}; player_input_manager {join_behavior button_pressed|join_action|manually, join_action (input action name), max_players 1..4, joining_enabled, leave_on_disconnect}. Devices: 0 keyboard and mouse, 1–4 gamepads (bind PadSouth, PadLeftX… in Player Input settings). Scripts of a player read its device in ctx.input / ctx.pressed / ctx.released and get ctx.player, ctx.joined, ctx.device; send messages call fn on_&lt;action>(ctx, value); the manager's script gets fn on_player_joined(ctx, player) / on_player_left and may set ctx.join_player = device.

Input: `id` (integer), `kind` (string), `settings` (object).

### set_project_settings

*change* — Validate and save Project Settings (the whole settings object, as returned by project_settings). Input actions apply at the next Play and in built games.

Input: `settings` (object).

### set_script

*change* — Set the object's first script (path relative to the asset root; its other scripts stay) or remove all its scripts with null. The source is validated. To add another script use add_script.

Input: `id` (integer), `path` (string / null).

### set_script_favorite

*change* — Star a script (relative .rhai path) or remove its star: starred scripts come first in Add Component › Scripts. A preference of this user, not project data.

Input: `favorite` (boolean), `path` (string).

### set_script_sort

*change* — Sort Add Component › Scripts by folder or by usage (the most used in the scene first). A preference of this user, not project data.

Input: `sort` ("folder" / "usage").

### set_tag

*change* — Give an object a tag scripts find it by (ctx.find_tag), or take it away with an empty one (undoable).

Input: `id` (integer), `tag` (string).

### set_transform

*change* — Set an object's local transform {translation, rotation (radians), scale}.

Input: `id` (integer), `transform` (object).

### set_transforms

*change* — Set several objects' local transforms in one undo step: {transforms: [{id, transform}]}.

Input: `transforms` (array).

### set_ui_component

*change* — Replace a layout component's settings (undoable). Objects under a Canvas are UI objects laid out by their Rect Transform (default: 100×100 at the parent's centre). kind: rect_transform {anchor_min, anchor_max ([x, y] 0..1), pivot, anchored_position, size_delta, rotation (degrees), scale}; canvas {render_mode screen_space_overlay|screen_space_camera|world_space, sort_order, pixel_perfect}; canvas_scaler {mode constant_pixel_size|scale_with_screen_size|constant_physical_size, scale_factor, reference_resolution, screen_match match_width_or_height|expand|shrink, match_width_or_height, physical_unit, fallback_dpi}; canvas_group {alpha, interactable, blocks_raycasts, ignore_parent_groups}; horizontal_layout_group / vertical_layout_group {padding [left, right, top, bottom], spacing, child_alignment upper_left…lower_right, reverse_arrangement, control_child_size [w, h], use_child_scale [w, h], child_force_expand [w, h]}; grid_layout_group {padding, cell_size, spacing [x, y], start_corner upper_left|upper_right|lower_left|lower_right, start_axis horizontal|vertical, child_alignment, constraint flexible|fixed_column_count|fixed_row_count, constraint_count}; layout_element {ignore_layout, min_width, min_height, preferred_width, preferred_height, flexible_width, flexible_height (null: unset)}; content_size_fitter {horizontal, vertical: unconstrained|min_size|preferred_size}; aspect_ratio_fitter {mode none|width_controls_height|height_controls_width|fit_in_parent|envelope_parent, ratio}. The UI tab (drawn on the canvas; one graphic — image, raw_image or text — and one control per object): image {sprite (image path), color [r,g,b,a], raycast_target, image_type simple|sliced|tiled|filled, border [left, right, top, bottom] pixels, pixels_per_unit, fill_method horizontal|vertical|radial360, fill_reverse, fill_origin top|right|bottom|left (radial360), fill_amount 0..1, preserve_aspect}; raw_image {texture, color, raycast_target, uv_rect [x, y, w, h]}; text {text, font (a .ttf or .otf file of the project, empty: the built-in one), font_size, color, alignment upper_left…lower_right, line_spacing, horizontal_overflow wrap|overflow, vertical_overflow truncate|overflow, best_fit, min_size, max_size, raycast_target, rich_text (tags &lt;b>, &lt;i>, &lt;color=#rrggbb>, &lt;size=30>)}; mask {show_mask_graphic}; rect_mask_2d {padding [left, bottom, right, top], softness [x, y]}; outline / shadow {effect_color, effect_distance [x, y], use_graphic_alpha}; position_as_uv1 {}; selectable {interactable, transition none|color_tint, target_graphic (object id or null: this one), colors {normal, highlighted, pressed, selected, disabled, multiplier}}; the controls below hold those under selectable: button {selectable, on_click [{target (object id or null: this one), function}]}; toggle {selectable, is_on, graphic (check mark object), group (Toggle Group object), on_value_changed}; toggle_group {allow_switch_off}; slider {selectable, fill_rect, handle_rect, direction left_to_right|right_to_left|bottom_to_top|top_to_bottom, min_value, max_value, whole_numbers, value, on_value_changed}; scrollbar {selectable, handle_rect, direction, value, size, number_of_steps, on_value_changed}; scroll_rect {content, horizontal, vertical, movement_type unrestricted|elastic|clamped, elasticity, inertia, deceleration_rate, scroll_sensitivity, viewport, horizontal_scrollbar, vertical_scrollbar, on_value_changed}; dropdown {selectable, caption_text (Text object), options [text], value, on_value_changed}; input_field {selectable, text_component (Text object), placeholder (Text object), text, character_limit, content_type standard|integer_number|decimal_number|alphanumeric|password|pin, multi_line, on_value_changed, on_end_edit}. Handlers get (ctx, value): the Button's id, the Toggle's bool, the number, or the text.

Input: `id` (integer), `kind` (string), `settings` (object).

### shadow

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### skinned_mesh_renderer

*read* — Mesh section context: {id, kind, settings (or null without the component), selection, mesh (the object's asset), playing}; mesh_filter adds meshes [{path, label}] (built-in primitives and the project's model meshes), mesh_renderer adds material, materials and has_mesh, skinned_mesh_renderer adds bones, root_bone, material and materials.

Input: `id` (integer).

### skybox

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### slider

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### sorting_group

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### spring_joint

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### sprite_mask

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### sprite_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### sprite_shape_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### standalone_input_module

*read* — Event component section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], actions (input action names), functions {object id: [script functions taking (ctx, event)]} (Event Trigger only), has_camera, event_system {id, name, module} or null, playing}. See set_event_component for the settings.

Input: `id` (integer).

### stop

*change* — Stop the game; its changes to the scene are undone, as with the ▶ button. Returns {playing}. Control channel only.

### streaming_controller

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### terrain

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### text

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### text_mesh

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### tilemap

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### tilemap_brush

*change* — Turn the Scene view's tile brush on for the Tilemap on id (mode paint: clicks and drags paint its brush tile; erase: they clear cells) or off (mode off). Not undoable itself; each stroke undoes as one step.

Input: `id` (integer), `mode` ("paint" / "erase" / "off").

### tilemap_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### toggle

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### toggle_group

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### trail_renderer

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### try_animator_parameter

*change* — Set a parameter of the open controller in the running game, to try the graph (nothing is saved).

Input: `name` (string), `value` (number).

### ui_document

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### undo

*change* — Undo the last project change (a gizmo drag is one step). Returns {changed, can_undo, can_redo}.

### unpack_prefab

*change* — Turn the prefab instance containing the object into ordinary objects.

Input: `id` (integer).

### vertical_layout_group

*read* — Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.

Input: `id` (integer).

### video_player

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### visual_effect

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### volume

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### wheel_collider

*read* — Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.

Input: `id` (integer).

### wind_zone

*read* — Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.

Input: `id` (integer).

### write_script

*change* — Validate and save a script. original must equal the current file, so other edits are never overwritten.

Input: `original` (string), `path` (string), `source` (string).
