//! A WASM provider of the editor's `hierarchy_view` role. It renders the
//! project snapshot the editor passes as context with the host-drawn tree
//! and edits the project only through `project_session.*` commands, so the
//! native hierarchy, this plugin and an agent all change the same data.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{tree_action, SceneRows, TreeAction};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const PANEL: &str = "hierarchy";
const TREE: &str = "nodes";
/// The scene without its objects: the editor lists those itself.
const CONTEXT: &str = "project_session.scene";

#[derive(Debug, Clone, Deserialize)]
struct Node {
    id: u32,
    name: String,
    parent: Option<u32>,
    #[serde(default)]
    camera: bool,
    /// Light type of a light object: directional, point or spot.
    #[serde(default)]
    light: Option<String>,
    /// Has an Audio Source.
    #[serde(default)]
    audio: bool,
    /// Has a Particle System.
    #[serde(default)]
    particles: bool,
    /// Has an Animator.
    #[serde(default)]
    animator: bool,
    #[serde(default)]
    asset: Option<String>,
    /// Prefab file of an instance root.
    #[serde(default)]
    prefab: Option<String>,
    /// Switched off at the start.
    #[serde(default)]
    inactive: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Snapshot {
    #[serde(default)]
    selected: Option<u32>,
    /// All selected objects; `selected` is the primary.
    #[serde(default)]
    selection: Vec<u32>,
    /// None: the editor lists the objects itself (`Tree::scene`).
    #[serde(default)]
    nodes: Option<Vec<Node>>,
    /// The open scene's name and whether it has unsaved changes.
    #[serde(default)]
    scene: String,
    #[serde(default)]
    dirty: bool,
    /// The prefab that is open for editing.
    #[serde(default)]
    prefab: Option<OpenPrefab>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct OpenPrefab {
    #[serde(default)]
    path: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    dirty: bool,
    #[serde(default)]
    auto_save: bool,
}

#[derive(Default)]
struct Hierarchy {
    collapsed: BTreeSet<u32>,
    /// Visible rows of the last render, for Shift+click ranges.
    visible: Vec<u32>,
    selected: Option<u32>,
    selection: Vec<u32>,
    /// The search text: rows are then the matching objects, flat.
    filter: String,
}

fn is_audio(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".wav", ".ogg", ".mp3", ".flac"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

fn id(text: &str) -> PluginResult<u32> {
    text.parse()
        .map_err(|_| PluginError::invalid(format!("not an object id: {text}")))
}

impl Hierarchy {
    /// Visible rows in display order: children follow their parent in
    /// document order; collapsed subtrees are hidden.
    fn rows(&self, nodes: &[Node]) -> Vec<TreeRow> {
        let known: BTreeSet<u32> = nodes.iter().map(|node| node.id).collect();
        let parents: BTreeMap<u32, Option<u32>> = nodes
            .iter()
            .map(|node| (node.id, node.parent.filter(|parent| known.contains(parent))))
            .collect();
        let prefabs: BTreeSet<u32> = nodes
            .iter()
            .filter(|node| node.prefab.is_some())
            .map(|node| node.id)
            .collect();
        // Objects of a prefab instance (its root and everything under it)
        // are drawn blue, as in Unity.
        let in_prefab = |mut id: u32| {
            for _ in 0..=parents.len() {
                if prefabs.contains(&id) {
                    return true;
                }
                match parents.get(&id).copied().flatten() {
                    Some(parent) => id = parent,
                    None => return false,
                }
            }
            false
        };
        // Switched off itself or under an object that is.
        let off: BTreeSet<u32> = nodes
            .iter()
            .filter(|node| node.inactive)
            .map(|node| node.id)
            .collect();
        let switched_off = |mut id: u32| {
            for _ in 0..=parents.len() {
                if off.is_empty() {
                    return false;
                }
                if off.contains(&id) {
                    return true;
                }
                match parents.get(&id).copied().flatten() {
                    Some(parent) => id = parent,
                    None => return false,
                }
            }
            false
        };
        let row_of = |node: &Node, depth: u32| {
            let light = node.light.as_deref().map(|kind| format!("{kind}_light"));
            let icon = match (&light, node.camera) {
                _ if node.prefab.is_some() => "prefab",
                (Some(light), _) => light.as_str(),
                (None, true) => "camera",
                (None, false) if node.audio && node.asset.is_none() => "speaker",
                (None, false) if node.particles && node.asset.is_none() => "particles",
                (None, false) if node.animator && node.asset.is_none() => "animator",
                (None, false) => "object",
            };
            let row = TreeRow::new(node.id.to_string(), node.name.clone(), depth).icon(icon);
            let row = row.dim(switched_off(node.id));
            if in_prefab(node.id) {
                row.accent()
            } else {
                row
            }
        };
        let query = self.filter.trim().to_lowercase();
        if !query.is_empty() {
            return nodes
                .iter()
                .filter(|node| node.name.to_lowercase().contains(&query))
                .map(|node| row_of(node, 0))
                .collect();
        }
        let mut children: BTreeMap<Option<u32>, Vec<&Node>> = BTreeMap::new();
        for node in nodes {
            let parent = node.parent.filter(|parent| known.contains(parent));
            children.entry(parent).or_default().push(node);
        }
        let mut rows = Vec::new();
        let mut stack: Vec<(&Node, u32)> = children
            .get(&None)
            .map(|roots| roots.iter().rev().map(|node| (*node, 0)).collect())
            .unwrap_or_default();
        let mut visited = BTreeSet::new();
        while let Some((node, depth)) = stack.pop() {
            if !visited.insert(node.id) {
                continue;
            }
            let kids = children.get(&Some(node.id));
            let expanded = !self.collapsed.contains(&node.id);
            let mut row = row_of(node, depth);
            if kids.is_some() {
                row = row.expandable(expanded);
            }
            rows.push(row);
            if expanded {
                if let Some(kids) = kids {
                    stack.extend(kids.iter().rev().map(|kid| (*kid, depth + 1)));
                }
            }
        }
        rows
    }

    fn panel(&mut self, snapshot: Option<Snapshot>) -> Ui {
        let Some(snapshot) = snapshot else {
            return Ui::label("Нет открытого проекта");
        };
        let rows = self.rows(snapshot.nodes.as_deref().unwrap_or_default());
        self.visible = rows.iter().filter_map(|row| row.id.parse().ok()).collect();
        self.selected = snapshot.selected;
        self.selection = snapshot.selection.clone();
        let searching = !self.filter.trim().is_empty();
        let scene = if snapshot.scene.is_empty() {
            "Без имени"
        } else {
            snapshot.scene.as_str()
        };
        let open = snapshot.prefab.as_ref();
        let dirty = open.map_or(snapshot.dirty, |open| open.dirty);
        let header = if dirty {
            format!("{scene}*")
        } else {
            scene.to_owned()
        };
        // Over the objects of an open prefab: the way back to the scene.
        let bar = open.map(|open| {
            Ui::row([
                Ui::button("Назад", "prefab/back").with_hint(open.path.as_str()),
                Ui::label(open.name.as_str()),
                Ui::checkbox("Сохранять сразу", open.auto_save, "prefab/auto")
                    .with_hint("Каждая правка сразу попадает в файл и во все экземпляры"),
                Ui::button("Сохранить", "prefab/save").disabled(!open.dirty),
            ])
        });
        let tree = Ui::tree(Tree {
            id: TREE.into(),
            rows,
            selected: snapshot.selected.map(|id| id.to_string()),
            selection: snapshot.selection.iter().map(ToString::to_string).collect(),
            // The scene row: dropping an object on it moves it to the root.
            header: Some(header),
            header_icon: if open.is_some() { "prefab" } else { "scene" }.into(),
            root: Some(
                if open.is_some() {
                    "Отпустите — в корень префаба"
                } else {
                    "Отпустите — в корень сцены"
                }
                .into(),
            ),
            filter: Some(self.filter.clone()),
            rename: true,
            empty: if searching {
                "Ничего не найдено".into()
            } else {
                String::new()
            },
            menu: vec![
                MenuItem::new("Добавить объект", "add", false),
                MenuItem::new("Удалить", "delete", true),
            ],
            // Rows are objects: the editor selects them itself.
            objects: true,
            // The arrow folds; a double click shows the object.
            opens: true,
            scene: snapshot.nodes.is_none().then(|| SceneRows {
                collapsed: self.collapsed.iter().copied().collect(),
            }),
            // Scripts dragged from the Project browser attach to objects.
            accept: vec![axiom_plugin_sdk::ui::ASSET.into()],
            ..Tree::default()
        });
        Ui::column(bar.into_iter().chain([tree]))
    }

    /// Delete the whole selection when `node` is part of it.
    fn delete(&self, node: u32) -> PluginResult<()> {
        // The panel is not rendered for every change of the selection.
        let selection = host::call("project_session.selection", json!({}))
            .ok()
            .and_then(|now| parse::<Vec<u32>>(now.get("ids")?.clone()).ok())
            .unwrap_or_else(|| self.selection.clone());
        let ids = if selection.contains(&node) {
            selection
        } else {
            vec![node]
        };
        host::call("project_session.request_delete", json!({ "ids": ids })).map(|_| ())
    }

    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        if let Some(action) = event.action.strip_prefix("prefab/") {
            let (command, input) = match action {
                "back" => ("close_prefab", json!({})),
                "save" => ("save", json!({})),
                "auto" => {
                    let on = event.value.as_bool();
                    let on = on.ok_or_else(|| PluginError::invalid("expected true or false"))?;
                    ("prefab_mode", json!({ "auto_save": on }))
                }
                other => return Err(PluginError::invalid(format!("unknown action {other}"))),
            };
            return host::call(&format!("project_session.{command}"), input).map(|_| ());
        }
        if let Some((_, action)) = tree_action(&event.action, &event.value) {
            return match action {
                TreeAction::Select(selected) => {
                    let selected = selected.as_deref().map(id).transpose()?;
                    host::call("project_session.select", json!({ "id": selected })).map(|_| ())
                }
                TreeAction::Extend { id: node, range } => {
                    let node = id(&node)?;
                    if !range {
                        return host::call(
                            "project_session.select",
                            json!({"id": node, "mode": "toggle"}),
                        )
                        .map(|_| ());
                    }
                    // Shift+click: the visible rows from the primary to here.
                    let anchor = self.selected.unwrap_or(node);
                    let position = |id: u32| self.visible.iter().position(|row| *row == id);
                    let ids: Vec<u32> = match (position(anchor), position(node)) {
                        (Some(a), Some(b)) if a <= b => self.visible[a..=b].to_vec(),
                        (Some(a), Some(b)) => self.visible[b..=a].iter().rev().copied().collect(),
                        _ => vec![node],
                    };
                    host::call("project_session.select_many", json!({ "ids": ids })).map(|_| ())
                }
                TreeAction::Toggle(node) => {
                    let node = id(&node)?;
                    if !self.collapsed.remove(&node) {
                        self.collapsed.insert(node);
                    }
                    Ok(())
                }
                TreeAction::Open(node) => {
                    let node = id(&node)?;
                    host::call("project_session.frame_object", json!({ "id": node })).map(|_| ())
                }
                TreeAction::Move { id: node, parent } => {
                    let parent = parent.as_deref().map(id).transpose()?;
                    if let Some(parent) = parent {
                        self.collapsed.remove(&parent);
                    }
                    host::call(
                        "project_session.reparent",
                        json!({"id": id(&node)?, "parent": parent}),
                    )
                    .map(|_| ())
                }
                TreeAction::Menu { action, id: node } => match action.as_str() {
                    "add" => {
                        let parent = node.as_deref().map(id).transpose()?;
                        host::call("project_session.request_add", json!({ "parent": parent }))
                            .map(|_| ())
                    }
                    "delete" => {
                        let node =
                            node.ok_or_else(|| PluginError::invalid("delete needs an item"))?;
                        self.delete(id(&node)?)
                    }
                    other => Err(PluginError::invalid(format!("unknown menu action {other}"))),
                },
                TreeAction::Delete(node) => self.delete(id(&node)?),
                TreeAction::Filter(text) => {
                    self.filter = text.chars().take(128).collect();
                    Ok(())
                }
                TreeAction::Rename { id: node, name } => host::call(
                    "project_session.rename",
                    json!({"id": id(&node)?, "name": name}),
                )
                .map(|_| ()),
                TreeAction::Drop {
                    id: Some(node),
                    item,
                    ..
                } if item.ends_with(".rhai") => host::call(
                    "project_session.attach_script",
                    json!({"id": id(&node)?, "path": item}),
                )
                .map(|_| ()),
                // A prefab file (or a glTF model, imported once) places an instance
                // (in the root zone: at the root).
                TreeAction::Drop { id: parent, item, .. }
                    if [".aprefab", ".gltf", ".glb", ".fbx", ".obj"]
                        .iter()
                        .any(|extension| item.to_ascii_lowercase().ends_with(extension)) =>
                {
                    let parent = parent.as_deref().map(id).transpose()?;
                    if let Some(parent) = parent {
                        self.collapsed.remove(&parent);
                    }
                    host::call(
                        "project_session.instantiate_prefab",
                        json!({"path": item, "parent": parent}),
                    )
                    .map(|_| ())
                }
                // A sound file becomes (or replaces) the object's Audio Source clip.
                TreeAction::Drop {
                    id: Some(node),
                    item,
                    ..
                } if is_audio(&item) => host::call(
                    "project_session.add_audio",
                    json!({"id": id(&node)?, "clip": item}),
                )
                .map(|_| ()),
                // A material file is assigned to the object's mesh.
                TreeAction::Drop {
                    id: Some(node),
                    item,
                    ..
                } if item.to_ascii_lowercase().ends_with(".amat") => host::call(
                    "project_session.assign_material",
                    json!({"id": id(&node)?, "name": item}),
                )
                .map(|_| ()),
                TreeAction::Drop { item, .. } => Err(PluginError::invalid(format!(
                    "drop a .rhai script, a sound (wav, ogg, mp3, flac), a material (.amat), a prefab or a model (.gltf, .glb, .fbx, .obj) onto an object ({item})"
                ))),
            };
        }
        if let Some(node) = event.action.strip_prefix("rename/") {
            let name = event
                .value
                .as_str()
                .ok_or_else(|| PluginError::invalid("rename expects a string"))?;
            return host::call(
                "project_session.rename",
                json!({"id": id(node)?, "name": name}),
            )
            .map(|_| ());
        }
        Err(PluginError::invalid(format!(
            "unknown action {}",
            event.action
        )))
    }
}

impl Plugin for Hierarchy {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Иерархия (WASM)", CONTEXT)
    }

    fn invoke(&mut self, name: &str, mut input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let panel = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {panel}")));
                }
                let snapshot = match input.get_mut("context").map(Value::take) {
                    None | Some(Value::Null) => None,
                    Some(context) => Some(parse::<Snapshot>(context)?),
                };
                serde_json::to_value(self.panel(snapshot))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                self.event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(&self.collapsed)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(collapsed) = load_json(state)? {
            self.collapsed = collapsed;
        }
        Ok(())
    }
}

axiom_plugin!(Hierarchy);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn snapshot() -> Value {
        json!({
            "generation": 1, "revision": 1, "selected": 2,
            "nodes": [
                {"id": 1, "name": "Car", "parent": null, "camera": false},
                {"id": 2, "name": "Wheel", "parent": 1, "camera": false},
                {"id": 3, "name": "View", "parent": null, "camera": true}
            ]
        })
    }

    fn labels(panel: &Value) -> Vec<String> {
        panel["children"][0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["label"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn renders_rows_and_edits_through_project_commands() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            if name != "project_session.selection" {
                log.borrow_mut().push((name.to_owned(), input));
            }
            Ok(Value::Null)
        });
        let mut plugin = Hierarchy::default();
        let panel = plugin
            .invoke(
                "ui_panel",
                json!({"panel": "hierarchy", "context": snapshot()}),
            )
            .unwrap();
        assert_eq!(labels(&panel), ["Car", "Wheel", "View"]);
        assert_eq!(panel["children"][0]["rows"][1]["depth"], 1);
        let tree = &panel["children"][0];
        assert_eq!(tree["header"], "Без имени");
        assert_eq!(tree["filter"], "");
        assert_eq!(tree["rename"], true);
        assert_eq!(panel["children"].as_array().unwrap().len(), 1);

        let event = |action: TreeAction| {
            let (action, value) = action.to_event(TREE);
            json!({"panel": PANEL, "action": action, "value": value})
        };
        // A double click shows the object, the arrow folds it.
        assert_eq!(tree["opens"], true);
        plugin
            .invoke("ui_event", event(TreeAction::Open("1".into())))
            .unwrap();
        plugin
            .invoke("ui_event", event(TreeAction::Toggle("1".into())))
            .unwrap();
        let panel = plugin
            .invoke(
                "ui_panel",
                json!({"panel": "hierarchy", "context": snapshot()}),
            )
            .unwrap();
        assert_eq!(labels(&panel), ["Car", "View"]);

        plugin
            .invoke(
                "ui_event",
                event(TreeAction::Move {
                    id: "3".into(),
                    parent: Some("1".into()),
                }),
            )
            .unwrap();
        plugin
            .invoke("ui_event", event(TreeAction::Delete("2".into())))
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "rename/2", "value": "Tyre"}),
            )
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                event(TreeAction::Menu {
                    action: "add".into(),
                    id: None,
                }),
            )
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                event(TreeAction::Drop {
                    id: Some("2".into()),
                    source: "asset".into(),
                    item: "Scripts/spin.rhai".into(),
                }),
            )
            .unwrap();
        assert!(plugin
            .invoke(
                "ui_event",
                event(TreeAction::Drop {
                    id: Some("2".into()),
                    source: "asset".into(),
                    item: "sky.png".into(),
                }),
            )
            .is_err());
        plugin
            .invoke(
                "ui_event",
                event(TreeAction::Drop {
                    id: Some("3".into()),
                    source: "asset".into(),
                    item: "Audio/Chime.OGG".into(),
                }),
            )
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                event(TreeAction::Drop {
                    id: None,
                    source: "asset".into(),
                    item: "Prefabs/Enemy.aprefab".into(),
                }),
            )
            .unwrap();
        let calls = calls.borrow();
        assert_eq!(
            calls[7],
            (
                "project_session.instantiate_prefab".into(),
                json!({"path": "Prefabs/Enemy.aprefab", "parent": null})
            )
        );
        assert_eq!(
            calls[6],
            (
                "project_session.add_audio".into(),
                json!({"id": 3, "clip": "Audio/Chime.OGG"})
            )
        );
        assert_eq!(
            calls[5],
            (
                "project_session.attach_script".into(),
                json!({"id": 2, "path": "Scripts/spin.rhai"})
            )
        );
        assert_eq!(
            calls[0],
            ("project_session.frame_object".into(), json!({"id": 1}))
        );
        assert_eq!(
            calls[1],
            (
                "project_session.reparent".into(),
                json!({"id": 3, "parent": 1})
            )
        );
        assert_eq!(
            calls[2],
            ("project_session.request_delete".into(), json!({"ids": [2]}))
        );
        assert_eq!(
            calls[3],
            (
                "project_session.rename".into(),
                json!({"id": 2, "name": "Tyre"})
            )
        );
        assert_eq!(
            calls[4],
            (
                "project_session.request_add".into(),
                json!({"parent": null})
            )
        );
        // Moving into a collapsed parent expands it.
        assert!(!plugin.collapsed.contains(&1));
        mock::clear();
    }

    #[test]
    fn ctrl_and_shift_clicks_extend_the_selection() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            if name != "project_session.selection" {
                log.borrow_mut().push((name.to_owned(), input));
            }
            Ok(Value::Null)
        });
        let mut plugin = Hierarchy::default();
        let mut context = snapshot();
        context["selected"] = json!(1);
        context["selection"] = json!([3, 1]);
        let panel = plugin
            .invoke(
                "ui_panel",
                json!({"panel": "hierarchy", "context": context}),
            )
            .unwrap();
        assert_eq!(panel["children"][0]["selection"], json!(["3", "1"]));
        let event = |action: TreeAction| {
            let (action, value) = action.to_event(TREE);
            json!({"panel": PANEL, "action": action, "value": value})
        };
        for range in [false, true] {
            plugin
                .invoke(
                    "ui_event",
                    event(TreeAction::Extend {
                        id: "3".into(),
                        range,
                    }),
                )
                .unwrap();
        }
        // Delete on a selected row removes the whole selection.
        plugin
            .invoke("ui_event", event(TreeAction::Delete("1".into())))
            .unwrap();
        let calls = calls.borrow();
        assert_eq!(
            calls[0],
            (
                "project_session.select".into(),
                json!({"id": 3, "mode": "toggle"})
            )
        );
        assert_eq!(
            calls[1],
            (
                "project_session.select_many".into(),
                json!({"ids": [1, 2, 3]})
            )
        );
        assert_eq!(
            calls[2],
            (
                "project_session.request_delete".into(),
                json!({"ids": [3, 1]})
            )
        );
        mock::clear();
    }

    #[test]
    fn search_lists_matches_and_prefabs_are_blue() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            if name != "project_session.selection" {
                log.borrow_mut().push((name.to_owned(), input));
            }
            Ok(Value::Null)
        });
        let mut context = snapshot();
        context["scene"] = json!("Level");
        context["dirty"] = json!(true);
        context["nodes"][0]["prefab"] = json!("Prefabs/Car.aprefab");
        let render = |plugin: &mut Hierarchy| {
            plugin
                .invoke(
                    "ui_panel",
                    json!({"panel": "hierarchy", "context": context.clone()}),
                )
                .unwrap()
        };
        let event = |action: TreeAction| {
            let (action, value) = action.to_event(TREE);
            json!({"panel": PANEL, "action": action, "value": value})
        };
        let mut plugin = Hierarchy::default();
        let panel = render(&mut plugin);
        let rows = &panel["children"][0]["rows"];
        assert_eq!(panel["children"][0]["header"], "Level*");
        // The prefab root and its child are blue; the camera is not.
        assert_eq!(rows[0]["accent"], true);
        assert_eq!(rows[1]["accent"], true);
        assert!(rows[2].get("accent").is_none());

        plugin
            .invoke("ui_event", event(TreeAction::Filter("WHE".into())))
            .unwrap();
        let panel = render(&mut plugin);
        assert_eq!(labels(&panel), ["Wheel"]);
        assert_eq!(panel["children"][0]["rows"][0]["depth"], 0);
        assert_eq!(panel["children"][0]["filter"], "WHE");
        plugin
            .invoke("ui_event", event(TreeAction::Filter("zzz".into())))
            .unwrap();
        let panel = render(&mut plugin);
        assert!(labels(&panel).is_empty());
        assert_eq!(panel["children"][0]["empty"], "Ничего не найдено");

        plugin
            .invoke(
                "ui_event",
                event(TreeAction::Rename {
                    id: "2".into(),
                    name: "Tyre".into(),
                }),
            )
            .unwrap();
        assert_eq!(
            calls.borrow().last().unwrap(),
            &(
                "project_session.rename".to_owned(),
                json!({"id": 2, "name": "Tyre"})
            )
        );
    }

    #[test]
    fn the_editor_lists_a_scene_given_without_objects() {
        mock::install(|_, _| Ok(Value::Null));
        let mut plugin = Hierarchy::default();
        for action in [
            TreeAction::Toggle("7".into()),
            TreeAction::Filter("cub".into()),
        ] {
            let (action, value) = action.to_event(TREE);
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap();
        }
        let context = json!({"scene": "Level", "dirty": true, "count": 16000});
        let panel = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": context}))
            .unwrap();
        let tree = &panel["children"][0];
        assert_eq!(tree["scene"], json!({"collapsed": [7]}));
        assert_eq!(tree["header"], "Level*");
        assert_eq!(tree["filter"], "cub");
        assert_eq!(tree["rows"], json!([]));
        mock::clear();
    }

    #[test]
    fn handles_missing_context_and_bad_input() {
        let mut plugin = Hierarchy::default();
        let panel = plugin
            .invoke("ui_panel", json!({"panel": "hierarchy", "context": null}))
            .unwrap();
        assert_eq!(panel["type"], "label");
        assert!(plugin
            .invoke("ui_panel", json!({"panel": "other"}))
            .is_err());
        assert!(plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "nodes:toggle", "value": {"id": "x"}})
            )
            .is_err());
        // Cycles in a malformed snapshot never loop forever.
        let cyclic = json!({"nodes": [
            {"id": 1, "name": "A", "parent": 2},
            {"id": 2, "name": "B", "parent": 1}
        ]});
        assert!(plugin
            .invoke("ui_panel", json!({"panel": "hierarchy", "context": cyclic}))
            .is_ok());
    }

    #[test]
    fn an_open_prefab_has_a_way_back_over_its_objects() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = Hierarchy::default();
        let mut context = snapshot();
        context["prefab"] = json!({"path": "Prefabs/Car.aprefab", "name": "Car",
            "dirty": true, "auto_save": false, "root": 1});
        let ui = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": context}))
            .unwrap();
        let bar = ui["children"][0].to_string();
        for part in ["Назад", "Car", "Сохранять сразу", "prefab/save"] {
            assert!(bar.contains(part), "{part}: {bar}");
        }
        for (action, value) in [
            ("prefab/back", Value::Null),
            ("prefab/auto", json!(true)),
            ("prefab/save", Value::Null),
        ] {
            let event = json!({"panel": PANEL, "action": action, "value": value});
            plugin.invoke("ui_event", event).unwrap();
        }
        let wrong = json!({"panel": PANEL, "action": "prefab/none", "value": null});
        assert!(plugin.invoke("ui_event", wrong).is_err());
        assert_eq!(
            *sent.borrow(),
            [
                ("project_session.close_prefab".to_owned(), json!({})),
                (
                    "project_session.prefab_mode".to_owned(),
                    json!({"auto_save": true})
                ),
                ("project_session.save".to_owned(), json!({})),
            ]
        );
        mock::clear();
    }
}
