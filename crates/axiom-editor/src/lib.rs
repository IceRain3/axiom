//! Editor transactions shared by desktop and future external clients.
#![forbid(unsafe_code)]

use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, Transform};
use std::collections::VecDeque;
use std::path::Path;

const HISTORY_LIMIT: usize = 32;

pub struct Editor {
    scene: Scene,
    undo: VecDeque<Document>,
    redo: VecDeque<Document>,
    saved: Document,
    high_id: u32,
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
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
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
        self.scene.replace(document)?;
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
        self.scene.replace(document)?;
        self.undo.pop_back();
        remember(&mut self.redo, previous);
        Ok(())
    }

    pub fn redo(&mut self) -> Result<()> {
        let Some(document) = self.redo.back().cloned() else {
            return Ok(());
        };
        let previous = self.scene.document().clone();
        self.scene.replace(document)?;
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
