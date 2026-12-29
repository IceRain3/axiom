//! Controls of the interface that cannot be pressed, because a text or a
//! picture nobody sees lies over them and takes the pointer.
use crate::Project;
use axiom_game::ui::{layout, UiNode, UiRect};
use std::collections::BTreeMap;

/// The view the controls are looked at in.
const VIEW: [f32; 2] = [1920.0, 1080.0];
/// Named in one message.
const NAMED: usize = 5;

impl Project {
    /// What to tell of controls under texts and unseen pictures with
    /// “Raycast Target”. Pictures that are seen are windows, and mean it.
    pub(crate) fn covered_controls(&self) -> Option<String> {
        let ui = &self.ui;
        if ui.canvases.is_empty() {
            return None;
        }
        let inactive = self.inactive_objects();
        let nodes = self.scene.nodes.iter().map(|node| UiNode {
            node: node.id,
            parent: node.parent,
            alive: !inactive.contains(&node.id),
        });
        let nodes: Vec<UiNode> = nodes.collect();
        let places = layout(ui, &nodes, VIEW);
        let parents: BTreeMap<u32, Option<u32>> =
            nodes.iter().map(|node| (node.node, node.parent)).collect();
        let controls = |id: u32| axiom_game::ui_widgets::selectable(ui, id).is_some();
        // Itself and everything above.
        let line = |id: u32| {
            std::iter::successors(Some(id), |id| parents.get(id).copied().flatten()).take(64)
        };
        let unseen = |rect: &&UiRect| {
            let id = rect.node;
            let clear = |alpha: f32| alpha * rect.alpha < 0.02;
            let faint = ui.images.get(&id).is_some_and(|own| clear(own.color[3]))
                || ui
                    .raw_images
                    .get(&id)
                    .is_some_and(|own| clear(own.color[3]));
            rect.blocks_raycasts
                && ui.raycast_target(id) == Some(true)
                && (faint || ui.texts.contains_key(&id))
                // What is part of a control, or has a script, is for it.
                && !line(id).any(|id| {
                    controls(id) || self.scripts.contains_key(&id) || self.has_trigger(id)
                })
        };
        let order = |rect: &UiRect| {
            let canvas = places.canvases.iter().find(|own| own.node == rect.canvas);
            (canvas.map_or(0, |own| own.settings.sort_order), rect.depth)
        };
        let over: Vec<&UiRect> = places.rects.values().filter(unseen).collect();
        let mut found = Vec::new();
        for rect in places.rects.values().filter(|rect| controls(rect.node)) {
            let Some([x, y, w, h]) = rect.screen_bounds() else {
                continue;
            };
            let middle = [x + w * 0.5, y + h * 0.5];
            let covers = |own: &&&UiRect| {
                order(own) > order(rect)
                    && own.screen_bounds().is_some_and(|[x, y, w, h]| {
                        (x..x + w).contains(&middle[0]) && (y..y + h).contains(&middle[1])
                    })
            };
            if let Some(own) = over.iter().find(covers) {
                found.push((own.node, rect.node));
            }
        }
        let name = |id: u32| {
            let node = self.scene.nodes.iter().find(|node| node.id == id);
            node.map_or_else(|| id.to_string(), |node| node.name.clone())
        };
        let named: Vec<String> = (found.iter().take(NAMED))
            .map(|(over, control)| format!("\"{}\" - \"{}\"", name(*over), name(*control)))
            .collect();
        (!found.is_empty()).then(|| {
            format!(
                "{} controls cannot be pressed, a text or an unseen picture lies over them: {}; switch its Raycast Target off",
                found.len(),
                named.join(", ")
            )
        })
    }

    fn has_trigger(&self, id: u32) -> bool {
        self.events.triggers.contains_key(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_game::ui::UiComponentKind as Kind;
    use axiom_scene::{Document, Node, Scene, Transform};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn controls_under_what_nobody_sees_are_named() {
        let parents = [None, Some(1), Some(2), Some(1)];
        let names = ["Canvas", "Play", "Label", "Fade"];
        let nodes = parents.iter().zip(names).enumerate();
        let nodes = nodes.map(|(at, (parent, name))| Node {
            id: at as u32 + 1,
            name: name.into(),
            parent: *parent,
            transform: Transform::default(),
            asset: None,
        });
        let scene = Scene::new(Document {
            version: 1,
            nodes: nodes.collect(),
        })
        .unwrap();
        let mut project = Project::from_scene(Path::new("."), &scene, None, None).unwrap();
        assert_eq!(project.covered_controls(), None);
        let set = |project: &mut Project, id: u32, kind: Kind, value: serde_json::Value| {
            project.ui.set(id, kind, Some(Some(value))).unwrap();
        };
        set(&mut project, 1, Kind::Canvas, json!({}));
        set(&mut project, 2, Kind::Image, json!({}));
        set(&mut project, 2, Kind::Button, json!({}));
        set(&mut project, 3, Kind::Text, json!({"text": "Play"}));
        assert_eq!(project.covered_controls(), None, "its own text");
        set(&mut project, 4, Kind::Image, json!({}));
        assert_eq!(project.covered_controls(), None, "a window");
        set(&mut project, 4, Kind::Image, json!({"color": [0, 0, 0, 0]}));
        let told = project.covered_controls().unwrap();
        assert!(told.contains("\"Fade\" - \"Play\""), "{told}");
        let off = json!({"color": [0, 0, 0, 0], "raycast_target": false});
        set(&mut project, 4, Kind::Image, off);
        assert_eq!(project.covered_controls(), None);
    }
}
