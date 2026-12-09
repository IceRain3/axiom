//! Editor transactions shared by desktop and future external clients.
#![forbid(unsafe_code)]

pub mod viewport;

#[cfg(feature = "desktop")]
pub mod object_catalog;
#[cfg(feature = "desktop")]
pub mod plugins;
#[cfg(feature = "desktop")]
pub mod project_commands;
#[cfg(feature = "desktop")]
pub mod shell;
#[cfg(feature = "desktop")]
pub mod system_builder;
#[cfg(feature = "desktop")]
pub mod system_camera;
#[cfg(feature = "desktop")]
pub mod system_colliders;
#[cfg(feature = "desktop")]
pub mod system_explorer;
#[cfg(feature = "desktop")]
pub mod system_hierarchy;
#[cfg(feature = "desktop")]
pub mod system_inspector;
#[cfg(feature = "desktop")]
pub mod system_materials;
#[cfg(feature = "desktop")]
pub mod system_scene;
#[cfg(feature = "desktop")]
pub mod system_scripts;
#[cfg(feature = "desktop")]
pub mod system_ui;
#[cfg(feature = "desktop")]
pub(crate) mod wasm_panels;

#[cfg(feature = "desktop")]
pub mod appearance;
#[cfg(feature = "desktop")]
pub mod live;
#[cfg(feature = "desktop")]
pub mod live_game;
#[cfg(feature = "desktop")]
pub mod live_scene;
#[cfg(feature = "desktop")]
pub mod project;

use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, Transform};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

const HISTORY_LIMIT: usize = 32;

/// A visible row in a parent-first, depth-first hierarchy.
pub struct HierarchyRow<'a> {
    pub node: &'a Node,
    pub depth: usize,
    pub has_children: bool,
}

/// Presentation order is independent of the scene's serialization order.
/// Scene validation guarantees existing parents and a bounded acyclic hierarchy.
pub fn hierarchy_rows<'a>(scene: &'a Scene, collapsed: &BTreeSet<u32>) -> Vec<HierarchyRow<'a>> {
    fn visit<'a>(
        parent: Option<u32>,
        depth: usize,
        children: &BTreeMap<Option<u32>, Vec<&'a Node>>,
        collapsed: &BTreeSet<u32>,
        rows: &mut Vec<HierarchyRow<'a>>,
    ) {
        if let Some(nodes) = children.get(&parent) {
            for &node in nodes {
                let has_children = children.contains_key(&Some(node.id));
                rows.push(HierarchyRow {
                    node,
                    depth,
                    has_children,
                });
                if has_children && !collapsed.contains(&node.id) {
                    visit(Some(node.id), depth + 1, children, collapsed, rows);
                }
            }
        }
    }

    let mut children = BTreeMap::<Option<u32>, Vec<&Node>>::new();
    for node in &scene.document().nodes {
        children.entry(node.parent).or_default().push(node);
    }
    let mut rows = Vec::with_capacity(scene.document().nodes.len());
    visit(None, 0, &children, collapsed, &mut rows);
    rows
}

pub struct Editor {
    scene: Scene,
    undo: VecDeque<Document>,
    redo: VecDeque<Document>,
    saved: Document,
    high_id: u32,
    revision: u64,
}

fn remember(history: &mut VecDeque<Document>, document: Document) {
    if history.len() >= HISTORY_LIMIT {
        history.pop_front();
    }
    history.push_back(document);
}

impl Editor {
    pub fn new(scene: Scene) -> Self {
        let saved = scene.document().clone();
        let high_id = saved.nodes.iter().map(|node| node.id).max().unwrap_or(0);
        Self {
            scene,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            saved,
            high_id,
            revision: 0,
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn high_id(&self) -> u32 {
        self.high_id
    }

    /// Restore the persistent ID high-water mark without restoring session history.
    pub fn with_high_id(scene: Scene, high_id: u32) -> Result<Self> {
        let mut editor = Self::new(scene);
        if high_id < editor.high_id {
            return Err(Error(
                "project ID high-water mark is below existing node IDs".into(),
            ));
        }
        editor.high_id = high_id;
        Ok(editor)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn dirty(&self) -> bool {
        self.scene.document() != &self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn commit(&mut self, document: Document) -> Result<()> {
        if &document == self.scene.document() {
            return Ok(());
        }
        let previous = self.scene.document().clone();
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("scene revision exhausted".into()))?;
        self.scene.replace(document)?;
        self.revision = revision;
        remember(&mut self.undo, previous);
        self.redo.clear();
        Ok(())
    }

    pub fn edit(&mut self, node: Node) -> Result<()> {
        let mut document = self.scene.document().clone();
        let target = document
            .nodes
            .iter_mut()
            .find(|old| old.id == node.id)
            .ok_or_else(|| Error("unknown node".into()))?;
        *target = node;
        self.commit(document)
    }

    pub fn add(&mut self, parent: Option<u32>, asset: Option<String>) -> Result<u32> {
        let id = self
            .high_id
            .checked_add(1)
            .ok_or_else(|| Error("node IDs exhausted".into()))?;
        let mut document = self.scene.document().clone();
        document.nodes.push(Node {
            id,
            name: format!("Node {id}"),
            parent,
            asset,
            transform: Transform::default(),
        });
        self.commit(document)?;
        self.high_id = id;
        Ok(id)
    }

    pub fn delete_leaf(&mut self, id: u32) -> Result<()> {
        let mut document = self.scene.document().clone();
        if document.nodes.iter().any(|node| node.parent == Some(id)) {
            return Err(Error("detach or delete children first".into()));
        }
        let index = document
            .nodes
            .iter()
            .position(|node| node.id == id)
            .ok_or_else(|| Error("unknown node".into()))?;
        document.nodes.remove(index);
        self.commit(document)
    }

    pub fn undo(&mut self) -> Result<()> {
        let Some(document) = self.undo.back().cloned() else {
            return Ok(());
        };
        let previous = self.scene.document().clone();
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("scene revision exhausted".into()))?;
        self.scene.replace(document)?;
        self.revision = revision;
        self.undo.pop_back();
        remember(&mut self.redo, previous);
        Ok(())
    }

    pub fn redo(&mut self) -> Result<()> {
        let Some(document) = self.redo.back().cloned() else {
            return Ok(());
        };
        let previous = self.scene.document().clone();
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("scene revision exhausted".into()))?;
        self.scene.replace(document)?;
        self.revision = revision;
        self.redo.pop_back();
        remember(&mut self.undo, previous);
        Ok(())
    }

    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        self.scene.save_new(path)?;
        self.saved = self.scene.document().clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_hierarchy_groups_children_under_their_actual_parent() {
        let scene = Scene::from_json(include_bytes!("../../../assets/scenes/demo.json")).unwrap();
        let rows = hierarchy_rows(&scene, &BTreeSet::new());
        assert_eq!(rows.len(), 32);
        assert_eq!(rows[0].node.id, 1);
        assert!(rows[0].has_children);
        assert_eq!(rows[0].depth, 0);
        for row in &rows[1..16] {
            assert_eq!(row.node.parent, Some(1));
            assert_eq!(row.depth, 1);
        }
        assert_eq!(rows[16].node.id, 2);
        for row in &rows[17..] {
            assert_eq!(row.node.parent, Some(2));
            assert_eq!(row.depth, 1);
        }
        let hidden = hierarchy_rows(&scene, &BTreeSet::from([1]));
        assert_eq!(hidden.len(), 17);
        assert_eq!(hidden[0].node.id, 1);
        assert_eq!(hidden[1].node.id, 2);
    }

    #[test]
    fn nested_hierarchy_updates_after_reparent_and_undo() {
        let mut editor = Editor::new(Scene::default());
        let a = editor.add(None, None).unwrap();
        let b = editor.add(None, None).unwrap();
        let c = editor.add(Some(a), None).unwrap();
        let d = editor.add(Some(c), None).unwrap();
        let order = |editor: &Editor, collapsed: &BTreeSet<u32>| {
            hierarchy_rows(editor.scene(), collapsed)
                .iter()
                .map(|row| (row.node.id, row.depth))
                .collect::<Vec<_>>()
        };
        let expanded = BTreeSet::new();
        assert_eq!(
            order(&editor, &expanded),
            vec![(a, 0), (c, 1), (d, 2), (b, 0)]
        );
        assert_eq!(
            order(&editor, &BTreeSet::from([c])),
            vec![(a, 0), (c, 1), (b, 0)]
        );
        let mut node = editor.scene().document().nodes[2].clone();
        node.parent = Some(b);
        editor.edit(node).unwrap();
        assert_eq!(
            order(&editor, &expanded),
            vec![(a, 0), (b, 0), (c, 1), (d, 2)]
        );
        editor.undo().unwrap();
        assert_eq!(
            order(&editor, &expanded),
            vec![(a, 0), (c, 1), (d, 2), (b, 0)]
        );
    }

    #[test]
    fn undo_redo_and_branching() {
        let mut editor = Editor::new(Scene::default());
        let root = editor.add(None, None).unwrap();
        let child = editor.add(Some(root), None).unwrap();
        assert!(editor.dirty());
        editor.undo().unwrap();
        assert_eq!(editor.scene().document().nodes.len(), 1);
        editor.redo().unwrap();
        assert_eq!(editor.scene().document().nodes.len(), 2);
        editor.undo().unwrap();
        assert!(editor.add(None, None).unwrap() > child);
        assert!(!editor.can_redo());
    }

    #[test]
    fn rejected_edits_preserve_scene_and_history() {
        let mut editor = Editor::new(Scene::default());
        assert!(editor.add(Some(99), None).is_err());
        assert!(!editor.can_undo());
        let root = editor.add(None, None).unwrap();
        editor.add(Some(root), None).unwrap();
        assert!(editor.delete_leaf(root).is_err());
        let mut node = editor.scene().document().nodes[0].clone();
        node.transform.scale = 0.0;
        assert!(editor.edit(node).is_err());
        assert_eq!(editor.scene().document().nodes[0].transform.scale, 1.0);
        editor.undo().unwrap();
        assert_eq!(editor.scene().document().nodes.len(), 1);
    }

    #[test]
    fn edit_parent_and_restore_child_matrix() {
        let mut editor = Editor::new(Scene::default());
        let root = editor.add(None, None).unwrap();
        let child = editor.add(Some(root), None).unwrap();
        let mut node = editor.scene().document().nodes[0].clone();
        node.transform.translation = [4.0, 0.0, 0.0];
        editor.edit(node).unwrap();
        assert_eq!(editor.scene().world_matrix(child).unwrap().w_axis.x, 4.0);
        editor.undo().unwrap();
        assert_eq!(editor.scene().world_matrix(child).unwrap().w_axis.x, 0.0);
        editor.undo().unwrap();
        editor.undo().unwrap();
        assert!(!editor.dirty());
    }
}
