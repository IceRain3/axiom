[[Русский|Как-работает-движок]] · **English**

A page for those who want to understand the code. There is no need to read all of it: begin with the first two parts.

## Two programs

| Program | What it does | Where it begins |
| --- | --- | --- |
| `axiom-editor` | the editor: windows, scene, Inspector, running the game | `crates/axiom-editor/src/shell_main.rs` |
| `axiom-player` | only plays; this is what the player gets | `crates/axiom-project/src/player_main.rs` |

Both run the game with the same code from `axiom-game`, so it works the same in the editor and in the finished game. The player holds neither the editor nor plugins.

There is also `axiom` (`crates/axiom-cli`), commands for the terminal: build plugins, check a project.

## What the engine is made of

The engine is split into crates, parts with a clear border. The lower ones know nothing about the upper ones.

```
        axiom-editor                 axiom-player
  windows, scene, Inspector      the player's finished game
      |            |                     |
 axiom-wasm    axiom-project  <-----------
  plugins      the scene on disk, gathering files
      |            |
      |        axiom-game
      |      the game tick, scripts, components
      |       /     |      \      \
      |  physics  render  audio  animation, input, assets
      |            |
      |      axiom-scene, axiom-runtime
      |      objects and their data
       \           |
         axiom-core
     plugins, services, commands
```

| Crate | What it answers for | Where to start reading |
| --- | --- | --- |
| `axiom-core` | what a plugin, a service and a command are | `lib.rs`: `trait Plugin`, `Engine` |
| `axiom-runtime` | the world: objects and columns of their data | `lib.rs`: `World::step` |
| `axiom-scene` | the tree of objects, parents and children | `lib.rs` |
| `axiom-physics` | collisions, joints, the character | `solver.rs`, `contacts.rs` |
| `axiom-render` | the picture on the graphics card, light, shadows | `gpu3d.rs`, the `.wgsl` shaders |
| `axiom-assets` | models, pictures, glTF and FBX import | `lib.rs`, `gltf_import.rs` |
| `axiom-audio`, `axiom-animation`, `axiom-input` | sound, animation, input | `lib.rs` of each |
| `axiom-game` | **the game tick**, scripts, all game components | `lib.rs`: `advance_world`; `behaviors.rs` |
| `axiom-project` | the `.ascene` file: what is in a scene and with which values | `lib.rs`: `struct Project` |
| `axiom-wasm` | the sandbox plugins work in | `host.rs`, `plugin.rs` |
| `axiom-plugin-sdk` | what a plugin itself uses | `lib.rs`, `ui.rs`, `form.rs` |
| `axiom-editor` | the editor | `shell.rs`, `project_commands.rs` |
| `axiom-harness` | the link to AI agents, games do not need it | `lib.rs` |

The `plugins/` folder holds the editor's tools, each in a plugin of its own. `contracts/` says what such a tool must be able to do.

## Three words everything stands on

A **service** is data that lives all the time: the open project, input, the game.

A **command** is an action with a name: `project_session.add_object`. It takes JSON and answers with JSON. A command either only reads or changes.

A **plugin** is what brings services and commands:

```rust
pub trait Plugin {
    fn name(&self) -> &'static str;
    fn build(&self, context: &mut PluginContext) -> Result<()>;
}
```

So any action in the editor is open to the mouse, to a plugin and to an outside program alike: all call the same command. The list: [[Editor Commands|Editor-Commands]].

## One tick of the game

The game goes in steps of exactly 1/60 of a second. If the computer draws 144 frames, there are still 60 ticks; if it manages only 30 frames, a frame gets two ticks. So physics does not depend on the computer's power.

`advance_world` in `crates/axiom-game/src/lib.rs` does everything, in order:

1. **Animation**: the Animator moves bones and objects.
2. **Interface**: the places of elements on the screen are worked out.
3. **Videos and timelines** go on.
4. **Events**: mouse, buttons and players' actions become a list of calls.
5. **Scripts**: all the steps from [[Script Basics|Script-Basics]].
6. **Navigation** moves enemies along the paths found.
7. **Physics**: forces, collisions, joints.

With `ctx.time_scale = 0.5` a tick is half as long, with `2` there are two in a frame, with `0` only the interface, events and scripts go on.

Then a frame is drawn: the renderer takes the places of objects and changes nothing in the game.

## What happens to a script

| File in `crates/axiom-game/src/` | What is in it |
| --- | --- |
| `behaviors.rs` | reading a script, the order of steps, timers, calling a function (`invoke`) |
| `script_api.rs` | functions: `ctx.raycast(…)`, `other.destroy()` |
| `script_host.rs` | properties: `ctx.position`, `other.color`, and their checks |
| `script_math.rs` | `vec3`, rotations, `lerp`, random numbers |
| `stage.rs` | the scene itself: parents, switching, the stock of prefabs |

1. The `.rhai` file is read once, at the start. No files are read while the game runs.
2. The scene is lent to the scripts while they run (`Behaviors::step`) and then goes back to the game.
3. `ctx` is not a copy of the data but a key to it. `ctx.x = 5` calls `object_set` at once and the object is there. An object's id works the same way.
4. Every write is checked: is it a number, has the object flown too far. If not, there is an error with the file and line, and nothing in the engine is spoiled.
5. A counter of operations keeps a script from hanging.

### Where new objects come from

Before the start, `Project::for_play` (`crates/axiom-project/src/play.rs`) reads the scripts and learns which prefabs they create. Instances with a number in `fn prefabs()` are put ready into a copy of the project; the game prepares the others in the background from the first tick on (`Project::stock`). While an instance is not needed, its data lies aside (`World::park`) and no system of the engine sees it. `instantiate` puts it back, `destroy` returns it to the stock.

## What happens when you press a button in the Inspector

An example: **Add Component › Physics › Box Collider**.

1. The menu entry came from the plugin `plugins/box_collider`. You pressed it, and the editor calls the plugin.
2. The plugin calls the command `project_session.add_collider`. It can do nothing else: the commands it may use are listed in its `axiom-plugin.json`.
3. The command (`project_commands.rs`) makes a **copy** of the project, adds a collider to it and checks the whole copy.
4. If the check fails, the copy is thrown away and you see an error. The project is untouched.
5. If it passes, the copy becomes the project (`publish` in `shell.rs`) and the old one goes to the undo list. That is where Ctrl+Z comes from.
6. The project's version number has grown. The windows see it and redraw only what changed.

Every edit goes this way, so a broken scene cannot be saved.

## How the editor speaks two languages

Texts in the code are written once: hints in Russian, component names in English, as in Unity. Before it is drawn, each text goes through `t()` from `i18n.rs`, which looks it up in `lang/ru.json` or `lang/en.json`. So no plugin thinks about the language, and a translation is fixed in one file.

If a Russian text has no English one, the test `every_russian_text_has_english` shows it.

## The scene file

`.ascene` is plain JSON. It has a list of objects and, apart from it, components by kind: colliders, lights, sounds, scripts. Each component is kept by its object's id. Meshes, pictures and sounds are not in the file, only paths to them.

## Why the editor does not wait for plugins

Plugins work in a WebAssembly sandbox: they have no files, network or clock, and their memory and time are limited. A plugin that hangs is switched off and the editor goes on. They get about 3 ms of each frame, the rest moves to the next.

A plugin draws nothing itself. It returns a description («a row, a slider, a button») and the editor draws it. So all plugins look alike. How to write your own: [[Your Own Plugin|Your-Own-Plugin]].

## Where to look

| I want to change | Look at |
| --- | --- |
| what `ctx` offers | `crates/axiom-game/src/script_host.rs`, `script_api.rs` |
| the order inside a tick | `crates/axiom-game/src/lib.rs`, `advance_world` |
| how a component looks in the Inspector | `plugins/<component>/src/lib.rs` |
| what a component does in the game | `crates/axiom-game/src/`: `effects.rs`, `physics.rs`, `ui_widgets.rs`… |
| an editor command | `crates/axiom-editor/src/project_commands.rs` |
| the Scene window | `crates/axiom-editor/src/system_scene.rs` |
| the translation of a text | `crates/axiom-editor/lang/ru.json`, `en.json` |
| menus and tabs | `crates/axiom-editor/src/system_ui.rs` |
| what goes into a built game | `crates/axiom-project/src/resources.rs` |

The first line of each file says briefly what it is.

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

GitHub does the same on Windows, Linux and macOS after every update.
