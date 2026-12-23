[[Русский|Свой-плагин]] · **English**

A plugin adds a window, a menu entry or a component to the editor. It is written in Rust and built into WebAssembly; the engine need not be rebuilt.

We will make a window that counts the scene's objects and adds cubes.

## 1. A blank

```sh
cargo run -p axiom-cli -- plugin new plugins/cube_counter cube_counter
```

## 2. Permissions

In `plugins/cube_counter/axiom-plugin.json` list the commands the plugin needs. Everything else is forbidden to it.

```json
{
  "abi": 1,
  "id": "cube_counter",
  "name": "Cube Counter",
  "version": "0.1.0",
  "description": "Counts objects and adds cubes.",
  "module": "plugin.wasm",
  "capabilities": [
    "call:project_session.nodes",
    "call:project_session.add_object"
  ]
}
```

## 3. The code

`plugins/cube_counter/src/lib.rs`, all of it:

```rust
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "cubes";

#[derive(Default)]
struct CubeCounter {
    /// How many objects were counted last time.
    count: Option<usize>,
}

impl CubeCounter {
    fn recount(&mut self) -> PluginResult<()> {
        let scene = host::call("project_session.nodes", json!({}))?;
        self.count = scene["nodes"].as_array().map(Vec::len);
        Ok(())
    }
}

impl Plugin for CubeCounter {
    // What the plugin brings: one window.
    fn describe() -> Description {
        Description::new().panel(PANEL, "Cubes")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            // The editor asks how the window looks.
            "ui_panel" => {
                let text = match self.count {
                    Some(count) => format!("Objects in the scene: {count}"),
                    None => "Press «Count»".to_owned(),
                };
                let ui = Ui::column([
                    Ui::label(text),
                    Ui::row([
                        Ui::button("Count", "recount"),
                        Ui::button("Add Cube", "add"),
                    ]),
                ]);
                serde_json::to_value(ui).map_err(|error| PluginError::invalid(error.to_string()))
            }
            // A person pressed something.
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.action == "add" {
                    host::call("project_session.add_object", json!({ "type": "cube" }))?;
                }
                self.recount()?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(CubeCounter);
```

Note: commands cannot be called inside `ui_panel`; there the plugin only shows what it already knows. Everything is learned and changed in `ui_event`.

## 4. Build and approve

```sh
cargo run -p axiom-cli -- plugin build-all plugins
cargo run -p axiom-cli -- plugin approve plugins cube_counter
cargo run -p axiom-cli -- plugin check plugins/cube_counter
```

`approve` writes your consent into `plugins/axiom-plugins.json`. If a new version of the plugin asks for more rights, consent is needed again.

Restart the editor. The window appears in the **Window** menu. After later edits **File › Settings › Plugins › Reload Changed** is enough.

## Your own entry in «Add Component»

```rust
Description::new().menu(MenuEntry::new("Компонент/Разное", "My Component", "add"))
```

`Компонент/Разное` is the page of the menu: the editor's own names of pages are in Russian, and it shows this one as Miscellaneous. When the entry is chosen, the editor calls the plugin's `menu` with `{"action": "add"}`. A simple example in full is `plugins/ui_shadow`.

## A second language

Texts written in Russian are translated by a `lang/en.json` next to the plugin, texts written in English by a `lang/ru.json`:

```json
{
  "Cubes": "Кубы",
  "Count": "Посчитать",
  "Add Cube": "Добавить куб",
  "Objects in the scene: {}": "Объектов в сцене: {}"
}
```

`{}` stands for anything: a number, a name.

## What windows are made of

| Function | What it is |
| --- | --- |
| `Ui::column`, `Ui::row` | a column, a row |
| `Ui::label`, `Ui::heading`, `Ui::hint` | text, a heading, a hint |
| `Ui::button`, `Ui::checkbox` | a button, a checkbox |
| `Ui::slider`, `Ui::number`, `Ui::text_input` | a slider, a number, text |
| `Ui::select` | a choice from a list; with `.of_objects(None)`, from all objects of the scene, with a search |
| `Ui::property` | a row of the Inspector: a label and a field |

Their last parameter is the name of the action. It comes in `event.action`, and the new value in `event.value`.

## If it must be faster

Plugins are for tools. What works every tick (physics, rendering) is written right in the engine's crates. How a game behaves is the business of [[scripts|Script-Basics]].

The full description of the format: [docs/wasm-plugins.md](https://github.com/IceRain3/axiom/blob/main/docs/wasm-plugins.md).
