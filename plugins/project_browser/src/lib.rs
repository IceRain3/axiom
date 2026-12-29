//! Unity-style Project window, the WASM provider of the editor's
//! `explorer_view` role. The model (current folder, history, search, view
//! settings) lives here; the editor draws the folder tree and the asset
//! grid and does every file operation through `project_session.*`, so the
//! same actions are available to agents.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{assets_action, tree_action, AssetsAction, TreeAction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const PANEL: &str = "explorer";
const FOLDERS: &str = "folders";
const FILES: &str = "files";

const FILTERS: [(&str, &str); 12] = [
    ("Все типы", ""),
    ("Папки", "folder"),
    ("Сцены", "scene"),
    ("Префабы", "prefab"),
    ("Скрипты", "script"),
    ("Материалы", "material"),
    ("Изображения", "image"),
    ("Модели", "model"),
    ("Аудио", "audio"),
    ("Шейдеры", "shader"),
    ("Данные", "data"),
    ("Текст", "text"),
];

#[derive(Deserialize, Clone)]
struct Entry {
    path: String,
    dir: bool,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    kind: String,
}

#[derive(Deserialize, Default)]
struct Files {
    #[serde(default)]
    entries: Vec<Entry>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    selected: Option<String>,
    #[serde(default)]
    scene: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Browser {
    dir: String,
    back: Vec<String>,
    forward: Vec<String>,
    expanded: BTreeSet<String>,
    query: String,
    filter: String,
    list: bool,
    size: f32,
    #[serde(skip)]
    renaming: Option<String>,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            dir: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
            expanded: BTreeSet::from([String::new()]),
            query: String::new(),
            filter: String::new(),
            list: false,
            size: 72.0,
            renaming: None,
        }
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// File extension kept by renames (".axiom.json" counts as one).
fn extension(path: &str) -> &str {
    let file = name(path);
    let lower = file.to_ascii_lowercase();
    if lower.ends_with(".axiom.json") && file.len() > 11 {
        return &file[file.len() - 11..];
    }
    match file.rfind('.') {
        Some(dot) if dot > 0 => &file[dot..],
        _ => "",
    }
}

/// Name shown for an entry: files without their extension, like Unity.
fn label(entry: &Entry) -> String {
    let file = name(&entry.path);
    if entry.dir {
        return file.to_owned();
    }
    file[..file.len() - extension(&entry.path).len()].to_owned()
}

/// `path` with the folder `from` renamed or moved to `to`.
fn moved(path: &str, from: &str, to: &str) -> Option<String> {
    if path == from {
        return Some(to.to_owned());
    }
    let rest = path.strip_prefix(from)?.strip_prefix('/')?;
    Some(if to.is_empty() {
        rest.to_owned()
    } else {
        format!("{to}/{rest}")
    })
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "folder" => "Папка",
        "scene" => "Сцена",
        "prefab" => "Префаб",
        "script" => "Скрипт",
        "shader" => "Шейдер",
        "image" => "Изображение",
        "model" => "Модель",
        "audio" => "Аудио",
        "animation" => "Анимация",
        "avatar" => "Аватар",
        "data" => "Данные",
        "text" => "Текст",
        _ => "Файл",
    }
}

fn bytes(size: u64) -> String {
    match size {
        0..=1023 => format!("{size} Б"),
        1024..=1_048_575 => format!("{:.1} КБ", size as f64 / 1024.0),
        _ => format!("{:.1} МБ", size as f64 / 1_048_576.0),
    }
}

fn previewable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".ppm", ".pnm"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn path_of(result: &Value) -> PluginResult<String> {
    result
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| PluginError::invalid("host returned no path"))
}

impl Browser {
    fn searching(&self) -> bool {
        !self.query.trim().is_empty() || !self.filter.is_empty()
    }

    fn navigate(&mut self, dir: String) {
        if dir != self.dir {
            self.back.push(std::mem::replace(&mut self.dir, dir));
            if self.back.len() > 64 {
                self.back.remove(0);
            }
            self.forward.clear();
        }
        self.query.clear();
        self.filter.clear();
        self.reveal_dir();
    }

    fn reveal_dir(&mut self) {
        let mut path = self.dir.clone();
        loop {
            self.expanded.insert(path.clone());
            if path.is_empty() {
                break;
            }
            path = parent(&path).to_owned();
        }
    }

    /// Drop history entries and folders that no longer exist.
    fn reconcile(&mut self, files: &Files) {
        let exists = |path: &str| {
            path.is_empty()
                || files
                    .entries
                    .iter()
                    .any(|entry| entry.dir && entry.path == path)
        };
        while !exists(&self.dir) {
            self.dir = parent(&self.dir).to_owned();
        }
        self.back.retain(|path| exists(path));
        self.forward.retain(|path| exists(path));
        self.back.dedup();
    }

    /// A folder renamed or moved: follow it in the current folder, history
    /// and expanded set.
    fn relocate(&mut self, from: &str, to: &str) {
        let update = |path: &mut String| {
            if let Some(new) = moved(path, from, to) {
                *path = new;
            }
        };
        update(&mut self.dir);
        self.back.iter_mut().for_each(update);
        self.forward.iter_mut().for_each(update);
        self.expanded = std::mem::take(&mut self.expanded)
            .into_iter()
            .map(|path| moved(&path, from, to).unwrap_or(path))
            .collect();
    }

    fn folder_rows(&self, files: &Files) -> Vec<TreeRow> {
        let mut rows = vec![TreeRow::new("", "Assets", 0)
            .icon("folder")
            .expandable(self.expanded.contains(""))];
        rows[0].draggable = false;
        if !self.expanded.contains("") {
            return rows;
        }
        for entry in files.entries.iter().filter(|entry| entry.dir) {
            // Hidden when any ancestor is collapsed.
            let mut ancestor = parent(&entry.path);
            let mut visible = true;
            loop {
                if !self.expanded.contains(ancestor) {
                    visible = false;
                    break;
                }
                if ancestor.is_empty() {
                    break;
                }
                ancestor = parent(ancestor);
            }
            if !visible {
                continue;
            }
            let depth = entry.path.matches('/').count() as u32 + 1;
            let has_children = files
                .entries
                .iter()
                .any(|child| child.dir && parent(&child.path) == entry.path);
            let mut row = TreeRow::new(entry.path.clone(), name(&entry.path), depth).icon("folder");
            if has_children {
                row = row.expandable(self.expanded.contains(&entry.path));
            }
            rows.push(row);
        }
        rows
    }

    fn items(&self, files: &Files) -> Vec<AssetItem> {
        let query = self.query.trim().to_lowercase();
        let mut entries: Vec<&Entry> = if self.searching() {
            files
                .entries
                .iter()
                .filter(|entry| self.filter.is_empty() || entry.kind == self.filter)
                .filter(|entry| {
                    query.is_empty() || name(&entry.path).to_lowercase().contains(&query)
                })
                .collect()
        } else {
            files
                .entries
                .iter()
                .filter(|entry| parent(&entry.path) == self.dir)
                .collect()
        };
        entries.sort_by(|a, b| {
            b.dir.cmp(&a.dir).then_with(|| {
                name(&a.path)
                    .to_lowercase()
                    .cmp(&name(&b.path).to_lowercase())
            })
        });
        entries
            .into_iter()
            .map(|entry| {
                let mut detail = kind_name(&entry.kind).to_owned();
                if !entry.dir {
                    detail = format!("{detail} · {}", bytes(entry.size));
                }
                if self.searching() {
                    let folder = parent(&entry.path);
                    detail = format!(
                        "{detail} · {}",
                        if folder.is_empty() { "Assets" } else { folder }
                    );
                }
                if files.scene.as_deref() == Some(entry.path.as_str()) {
                    detail = format!("{detail} · открыта");
                }
                let mut item =
                    AssetItem::new(entry.path.clone(), label(entry), &entry.kind).detail(detail);
                if entry.dir {
                    item = item.folder();
                } else {
                    item = item.asset(entry.path.clone());
                    if entry.kind == "image" && previewable(&entry.path) {
                        item = item.preview(entry.path.clone());
                    }
                }
                item
            })
            .collect()
    }

    fn crumbs(&self) -> Vec<Crumb> {
        let mut crumbs = vec![Crumb::new("", "Assets")];
        let mut path = String::new();
        for part in self.dir.split('/').filter(|part| !part.is_empty()) {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            crumbs.push(Crumb::new(path.clone(), part));
        }
        crumbs
    }

    fn toolbar(&self) -> Ui {
        let filter = FILTERS
            .iter()
            .find(|(_, kind)| *kind == self.filter)
            .map_or(FILTERS[0].0, |(label, _)| label);
        let mut row = vec![
            Ui::button("⏴", "back").disabled(self.back.is_empty()),
            Ui::button("⏵", "forward").disabled(self.forward.is_empty()),
            Ui::button("⏶", "up").disabled(self.dir.is_empty()),
            Ui::menu(
                "➕ Создать",
                [
                    MenuItem::new("Папку", "new_folder", false),
                    MenuItem::new("Скрипт", "new_script", false),
                    MenuItem::new("Сцену", "new_scene", false),
                    MenuItem::new("Материал", "new_material", false),
                    MenuItem::new("Текстовый файл", "new_text", false),
                ],
            ),
            Ui::text_input("", self.query.clone(), "search")
                .with_hint("🔍 Поиск")
                .live(),
            Ui::select(
                "",
                filter,
                FILTERS.iter().map(|(label, _)| label.to_string()),
                "filter",
            ),
            Ui::button("⊞", "grid").selected(!self.list),
            Ui::button("☰", "list").selected(self.list),
        ];
        if !self.list {
            row.push(Ui::slider("", self.size as f64, 40.0, 128.0, "size"));
        }
        row.push(Ui::button("⟳", "refresh"));
        Ui::row(row)
    }

    fn panel(&self, files: &Files) -> Ui {
        let items = self.items(files);
        let footer = match &files.selected {
            Some(path) => format!("Assets/{path}"),
            None if self.searching() => format!("Найдено: {}", items.len()),
            None => format!("Объектов: {}", items.len()),
        };
        let footer = if files.truncated {
            format!("{footer} · показаны не все файлы")
        } else {
            footer
        };
        let empty = if self.searching() {
            "Ничего не найдено"
        } else {
            "Папка пуста. ПКМ › Создать"
        };
        let assets = Assets {
            id: FILES.into(),
            items,
            selected: files.selected.clone(),
            view: if self.list {
                AssetView::List
            } else {
                AssetView::Grid
            },
            size: self.size,
            menu: vec![
                MenuItem::new("Открыть", "open", true),
                MenuItem::new("Переименовать", "rename", true),
                MenuItem::new("Дублировать", "duplicate", true),
                MenuItem::new("Удалить", "delete", true),
                MenuItem::new("Показать в проводнике ОС", "reveal", false),
                MenuItem::new("Создать папку", "new_folder", false),
                MenuItem::new("Создать скрипт", "new_script", false),
                MenuItem::new("Создать сцену", "new_scene", false),
                MenuItem::new("Создать материал", "new_material", false),
                MenuItem::new("Обновить", "refresh", false),
            ],
            empty: empty.into(),
            footer,
            renaming: self.renaming.clone(),
            accept: vec![FOLDERS.into()],
            folder: (!self.searching()).then(|| self.dir.clone()),
        };
        let mut right = Vec::new();
        if self.searching() {
            right.push(Ui::hint("Поиск по всем папкам проекта"));
        } else {
            right.push(Ui::breadcrumbs(self.crumbs(), "crumb"));
        }
        right.push(Ui::assets(assets));
        Ui::column([
            self.toolbar(),
            Ui::split(
                "browser",
                190.0,
                Ui::tree(Tree {
                    id: FOLDERS.into(),
                    rows: self.folder_rows(files),
                    selected: (!self.searching()).then(|| self.dir.clone()),
                    menu: vec![
                        MenuItem::new("Создать папку", "new_folder", true),
                        MenuItem::new("Переименовать", "rename", true),
                        MenuItem::new("Показать в проводнике ОС", "reveal", true),
                        MenuItem::new("Удалить", "delete", true),
                    ],
                    accept: vec![FILES.into()],
                    folders: true,
                    ..Tree::default()
                }),
                Ui::column(right),
            ),
        ])
    }

    fn select(&self, path: Option<&str>) -> PluginResult<()> {
        match path {
            Some(path) => host::call("project_session.select_file", json!({ "path": path })),
            None => host::call("project_session.select", json!({ "id": null })),
        }
        .map(|_| ())
    }

    fn create(&mut self, kind: &str) -> PluginResult<()> {
        let parent = self.dir.clone();
        let result = match kind {
            "new_folder" => host::call(
                "project_session.create_folder",
                json!({"parent": parent, "name": "New Folder", "unique": true}),
            ),
            "new_script" => host::call(
                "project_session.create_file",
                json!({"parent": parent, "name": "NewBehaviour", "template": "script", "unique": true}),
            ),
            "new_scene" => host::call(
                "project_session.create_file",
                json!({"parent": parent, "name": "New Scene", "template": "scene", "unique": true}),
            ),
            "new_material" => host::call(
                "project_session.create_file",
                json!({"parent": parent, "name": "New Material", "template": "material", "unique": true}),
            ),
            _ => host::call(
                "project_session.create_file",
                json!({"parent": parent, "name": "New Text.txt", "template": "text", "unique": true}),
            ),
        }?;
        let path = path_of(&result)?;
        self.query.clear();
        self.filter.clear();
        self.select(Some(&path))?;
        self.renaming = Some(path);
        Ok(())
    }

    fn open(&mut self, path: &str, files: &Files) -> PluginResult<()> {
        let entry = files.entries.iter().find(|entry| entry.path == path);
        match entry.map(|entry| entry.kind.as_str()) {
            Some("folder") => {
                self.navigate(path.to_owned());
                self.select(None)
            }
            Some("scene") => {
                host::call("project_session.request_open", json!({ "path": path })).map(|_| ())
            }
            Some("prefab") => {
                host::call("project_session.open_prefab", json!({ "path": path })).map(|_| ())
            }
            _ => host::call("project_session.open_external", json!({ "path": path })).map(|_| ()),
        }
    }

    fn rename(&mut self, path: &str, new_name: &str, files: &Files) -> PluginResult<()> {
        self.renaming = None;
        let dir = files
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .is_some_and(|entry| entry.dir);
        let keep = extension(path);
        let full = if dir
            || keep.is_empty()
            || new_name
                .to_ascii_lowercase()
                .ends_with(&keep.to_ascii_lowercase())
        {
            new_name.to_owned()
        } else {
            format!("{new_name}{keep}")
        };
        let result = host::call(
            "project_session.rename_file",
            json!({"path": path, "name": full}),
        )?;
        let new = path_of(&result)?;
        if dir {
            self.relocate(path, &new);
        }
        self.select(Some(&new))
    }

    fn move_to(&mut self, path: &str, folder: &str, files: &Files) -> PluginResult<()> {
        if parent(path) == folder {
            return Ok(());
        }
        let result = host::call(
            "project_session.move_file",
            json!({"path": path, "to": folder}),
        )?;
        let new = path_of(&result)?;
        if files
            .entries
            .iter()
            .any(|entry| entry.path == path && entry.dir)
        {
            self.relocate(path, &new);
        }
        Ok(())
    }

    fn delete(&self, path: &str) -> PluginResult<()> {
        host::call(
            "project_session.request_delete_file",
            json!({ "path": path }),
        )
        .map(|_| ())
    }

    fn reveal(&self, path: &str) -> PluginResult<()> {
        host::call("project_session.reveal", json!({ "path": path })).map(|_| ())
    }

    fn event(&mut self, event: UiEvent, files: &Files) -> PluginResult<()> {
        let text = || event.value.as_str().unwrap_or_default().to_owned();
        match event.action.as_str() {
            "back" => {
                if let Some(dir) = self.back.pop() {
                    self.forward.push(std::mem::replace(&mut self.dir, dir));
                    self.reveal_dir();
                }
                return Ok(());
            }
            "forward" => {
                if let Some(dir) = self.forward.pop() {
                    self.back.push(std::mem::replace(&mut self.dir, dir));
                    self.reveal_dir();
                }
                return Ok(());
            }
            "up" => {
                let up = parent(&self.dir).to_owned();
                self.navigate(up);
                return Ok(());
            }
            "crumb" => {
                self.navigate(text());
                return Ok(());
            }
            "search" => {
                self.query = text();
                return Ok(());
            }
            "filter" => {
                let label = text();
                self.filter = FILTERS
                    .iter()
                    .find(|(name, _)| *name == label)
                    .map_or("", |(_, kind)| kind)
                    .to_owned();
                return Ok(());
            }
            "grid" => {
                self.list = false;
                return Ok(());
            }
            "list" => {
                self.list = true;
                return Ok(());
            }
            "size" => {
                self.size = event.value.as_f64().unwrap_or(72.0).clamp(40.0, 128.0) as f32;
                return Ok(());
            }
            "refresh" => {
                return host::call("project_session.refresh_files", json!({})).map(|_| ());
            }
            "new_folder" | "new_script" | "new_scene" | "new_material" | "new_text" => {
                return self.create(&event.action.clone());
            }
            _ => {}
        }
        if let Some((_, action)) =
            tree_action(&event.action, &event.value).filter(|(widget, _)| widget == FOLDERS)
        {
            return match action {
                // It does not ask for double clicks.
                TreeAction::Open(_) => Ok(()),
                TreeAction::Select(Some(path)) => {
                    self.navigate(path);
                    Ok(())
                }
                TreeAction::Select(None) => Ok(()),
                // The folder tree is single-select.
                TreeAction::Extend { id: path, .. } => {
                    self.navigate(path);
                    Ok(())
                }
                TreeAction::Toggle(path) => {
                    if !self.expanded.remove(&path) {
                        self.expanded.insert(path);
                    }
                    Ok(())
                }
                TreeAction::Move { id, parent } => {
                    self.move_to(&id, parent.as_deref().unwrap_or(""), files)
                }
                TreeAction::Drop { id, item, .. } => {
                    self.move_to(&item, id.as_deref().unwrap_or(""), files)
                }
                TreeAction::Delete(path) if !path.is_empty() => self.delete(&path),
                TreeAction::Delete(_) => Ok(()),
                // The folder tree has no search field or inline rename.
                TreeAction::Filter(_) | TreeAction::Rename { .. } => Ok(()),
                TreeAction::Menu { action, id } => {
                    let path = id.unwrap_or_default();
                    match action.as_str() {
                        "new_folder" => {
                            self.navigate(path);
                            self.create("new_folder")
                        }
                        "rename" if !path.is_empty() => {
                            self.navigate(parent(&path).to_owned());
                            self.select(Some(&path))?;
                            self.renaming = Some(path);
                            Ok(())
                        }
                        "reveal" => self.reveal(&path),
                        "delete" if !path.is_empty() => self.delete(&path),
                        _ => Ok(()),
                    }
                }
            };
        }
        if let Some((_, action)) =
            assets_action(&event.action, &event.value).filter(|(widget, _)| widget == FILES)
        {
            return match action {
                AssetsAction::Select(path) => self.select(path.as_deref()),
                AssetsAction::Open(path) => self.open(&path, files),
                AssetsAction::Move { id, to } => self.move_to(&id, &to, files),
                AssetsAction::Drop { to, item, .. } => self.move_to(&item, &to, files),
                AssetsAction::Delete(path) => self.delete(&path),
                AssetsAction::Rename { id, name } => self.rename(&id, &name, files),
                AssetsAction::RenameCancel(_) => {
                    self.renaming = None;
                    Ok(())
                }
                AssetsAction::Duplicate(path) => {
                    let result =
                        host::call("project_session.duplicate_file", json!({ "path": path }))?;
                    self.select(Some(&path_of(&result)?))
                }
                AssetsAction::Menu { action, id } => match (action.as_str(), id) {
                    ("open", Some(path)) => self.open(&path, files),
                    ("rename", Some(path)) => {
                        self.select(Some(&path))?;
                        self.renaming = Some(path);
                        Ok(())
                    }
                    ("duplicate", Some(path)) => {
                        let result =
                            host::call("project_session.duplicate_file", json!({ "path": path }))?;
                        self.select(Some(&path_of(&result)?))
                    }
                    ("delete", Some(path)) => self.delete(&path),
                    ("reveal", path) => {
                        let path = path.unwrap_or_else(|| self.dir.clone());
                        self.reveal(&path)
                    }
                    ("refresh", _) => {
                        host::call("project_session.refresh_files", json!({})).map(|_| ())
                    }
                    (create @ ("new_folder" | "new_script" | "new_scene" | "new_material"), _) => {
                        let create = create.to_owned();
                        self.create(&create)
                    }
                    _ => Ok(()),
                },
            };
        }
        Err(PluginError::invalid(format!(
            "unsupported action {}",
            event.action
        )))
    }
}

#[derive(Default)]
struct Explorer {
    browser: Browser,
    /// Last context, for events (they arrive without one).
    files: Files,
}

fn context(input: &Value) -> PluginResult<Option<Files>> {
    match input.get("context") {
        None | Some(Value::Null) => Ok(None),
        Some(context) => parse::<Files>(context.clone()).map(Some),
    }
}

impl Plugin for Explorer {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Проект")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let Some(files) = context(&input)? else {
                    return serde_json::to_value(Ui::label("Нет открытого проекта"))
                        .map_err(|error| PluginError::invalid(error.to_string()));
                };
                let mut browser = self.browser.clone();
                browser.reconcile(&files);
                let panel = browser.panel(&files);
                self.browser = browser;
                self.files = files;
                serde_json::to_value(panel).map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                let files = std::mem::take(&mut self.files);
                let result = self.browser.event(event, &files);
                self.files = files;
                result.map(|()| Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(&self.browser)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(browser) = load_json(state)? {
            self.browser = browser;
        }
        Ok(())
    }
}

axiom_plugin!(Explorer);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::sync::{Arc, Mutex};

    fn files() -> Value {
        json!({"root": "Assets", "entries": [
            {"path": "Scenes", "dir": true, "size": 0, "kind": "folder"},
            {"path": "Scenes/level.ascene", "dir": false, "size": 900, "kind": "scene"},
            {"path": "Scripts", "dir": true, "size": 0, "kind": "folder"},
            {"path": "Scripts/orb.rhai", "dir": false, "size": 120, "kind": "script"},
            {"path": "Scripts/Old", "dir": true, "size": 0, "kind": "folder"},
            {"path": "sky.png", "dir": false, "size": 4096, "kind": "image"}
        ], "truncated": false, "selected": null, "scene": "Scenes/level.ascene", "dirty": false})
    }

    fn panel(plugin: &mut Explorer) -> Value {
        plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": files()}))
            .unwrap()
    }

    fn send(plugin: &mut Explorer, action: &str, value: Value) -> PluginResult {
        plugin.invoke(
            "ui_event",
            json!({"panel": PANEL, "action": action, "value": value}),
        )
    }

    fn assets(panel: &Value) -> &Value {
        &panel["children"][1]["right"]["children"][1]
    }

    fn calls() -> Arc<Mutex<Vec<(String, Value)>>> {
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let log = calls.clone();
        mock::install(move |name, input| {
            log.lock().unwrap().push((name.to_owned(), input.clone()));
            Ok(match name {
                "project_session.create_folder" => json!({"path": "New Folder"}),
                "project_session.rename_file" => {
                    json!({"path": format!("Scripts/{}", input["name"].as_str().unwrap())})
                }
                "project_session.move_file" => json!({"path": "Scenes/Old"}),
                "project_session.duplicate_file" => json!({"path": "sky 1.png"}),
                _ => Value::Null,
            })
        });
        calls
    }

    #[test]
    fn root_lists_folders_first_with_previews() {
        let mut plugin = Explorer::default();
        let panel = panel(&mut plugin);
        let items = assets(&panel)["items"].as_array().unwrap();
        let labels: Vec<_> = items
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels, ["Scenes", "Scripts", "sky"]);
        assert_eq!(items[2]["preview"], "sky.png");
        assert_eq!(items[2]["asset"], "sky.png");
        assert_eq!(items[0]["folder"], true);
        let tree = &panel["children"][1]["left"];
        assert_eq!(tree["rows"][0]["label"], "Assets");
        assert_eq!(tree["rows"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn navigation_search_and_history() {
        let mut plugin = Explorer::default();
        panel(&mut plugin);
        let calls = calls();
        send(&mut plugin, "files:open", json!({"id": "Scripts"})).unwrap();
        let shown = panel(&mut plugin);
        let labels: Vec<_> = assets(&shown)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(labels, ["Old", "orb"]);
        assert_eq!(
            shown["children"][1]["right"]["children"][0]["items"][1]["label"],
            "Scripts"
        );
        send(&mut plugin, "back", Value::Null).unwrap();
        assert_eq!(plugin.browser.dir, "");
        send(&mut plugin, "forward", Value::Null).unwrap();
        assert_eq!(plugin.browser.dir, "Scripts");
        send(&mut plugin, "search", json!("lev")).unwrap();
        let shown = panel(&mut plugin);
        assert_eq!(assets(&shown)["items"][0]["id"], "Scenes/level.ascene");
        send(&mut plugin, "search", json!("")).unwrap();
        send(&mut plugin, "filter", json!("Изображения")).unwrap();
        let shown = panel(&mut plugin);
        assert_eq!(assets(&shown)["items"].as_array().unwrap().len(), 1);
        // A scene opens through the editor; other files externally.
        send(
            &mut plugin,
            "files:open",
            json!({"id": "Scenes/level.ascene"}),
        )
        .unwrap();
        send(&mut plugin, "files:open", json!({"id": "sky.png"})).unwrap();
        let names: Vec<_> = calls
            .lock()
            .unwrap()
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        assert!(names.contains(&"project_session.request_open".to_string()));
        assert!(names.contains(&"project_session.open_external".to_string()));
        mock::clear();
    }

    #[test]
    fn create_rename_move_and_delete_use_host_commands() {
        let mut plugin = Explorer::default();
        panel(&mut plugin);
        let calls = calls();
        send(&mut plugin, "new_folder", Value::Null).unwrap();
        assert_eq!(plugin.browser.renaming.as_deref(), Some("New Folder"));
        send(
            &mut plugin,
            "files:rename_cancel",
            json!({"id": "New Folder"}),
        )
        .unwrap();
        assert!(plugin.browser.renaming.is_none());
        // Renaming a file keeps its extension.
        send(
            &mut plugin,
            "files:rename",
            json!({"id": "Scripts/orb.rhai", "name": "Ball"}),
        )
        .unwrap();
        // Moving the current folder keeps the view on it.
        plugin.browser.dir = "Scripts/Old".into();
        send(
            &mut plugin,
            "folders:drop",
            json!({"id": "Scenes", "source": "files", "item": "Scripts/Old"}),
        )
        .unwrap();
        assert_eq!(plugin.browser.dir, "Scenes/Old");
        send(&mut plugin, "files:delete", json!({"id": "sky.png"})).unwrap();
        send(&mut plugin, "files:duplicate", json!({"id": "sky.png"})).unwrap();
        let log = calls.lock().unwrap().clone();
        let find = |name: &str| {
            log.iter()
                .find(|(call, _)| call == name)
                .map(|(_, input)| input.clone())
        };
        assert_eq!(
            find("project_session.rename_file").unwrap()["name"],
            "Ball.rhai"
        );
        assert_eq!(
            find("project_session.move_file").unwrap(),
            json!({"path": "Scripts/Old", "to": "Scenes"})
        );
        assert_eq!(
            find("project_session.request_delete_file").unwrap()["path"],
            "sky.png"
        );
        assert_eq!(
            log.last().unwrap(),
            &(
                "project_session.select_file".to_string(),
                json!({"path": "sky 1.png"})
            )
        );
        mock::clear();
    }

    #[test]
    fn missing_folders_fall_back_and_state_round_trips() {
        let mut plugin = Explorer::default();
        plugin.browser.dir = "Gone/Deeper".into();
        plugin.browser.back = vec!["Gone".into(), "Scripts".into()];
        panel(&mut plugin);
        assert_eq!(plugin.browser.dir, "");
        assert_eq!(plugin.browser.back, ["Scripts"]);
        plugin.browser.list = true;
        let state = plugin.save_state();
        let mut restored = Explorer::default();
        restored.load_state(&state).unwrap();
        assert!(restored.browser.list);
        assert_eq!(extension("a/level.axiom.json"), ".axiom.json");
        assert_eq!(moved("A/B", "A", "").as_deref(), Some("B"));
    }
}
