//! Stage a root-confined authoring deletion without mutating the source project.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::{
    script::{Action, Trigger},
    Rules,
};
use std::collections::BTreeSet;

#[derive(Debug, Default)]
pub struct DeletionImpact {
    pub nodes: BTreeSet<u32>,
    pub bodies: usize,
    pub animation_tracks: usize,
    pub pickups: usize,
    pub script_rules: Vec<String>,
    pub player_removed: bool,
    pub physics_only: bool,
    pub native_bindings: bool,
}

impl DeletionImpact {
    pub fn requires_confirmation(&self) -> bool {
        self.pickups != 0
            || !self.script_rules.is_empty()
            || self.player_removed
            || self.physics_only
            || self.native_bindings
    }
}

impl Project {
    /// Build and validate a complete candidate and report any gameplay changes.
    /// No files, unrelated physics bodies or ID high-water marks are removed.
    pub fn stage_delete(&self, id: u32) -> Result<(Self, DeletionImpact)> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown object".into()));
        }
        let mut impact = DeletionImpact {
            nodes: BTreeSet::from([id]),
            ..Default::default()
        };
        loop {
            let previous = impact.nodes.len();
            for node in &self.scene.nodes {
                if node.parent.is_some_and(|id| impact.nodes.contains(&id)) {
                    impact.nodes.insert(node.id);
                }
            }
            if previous == impact.nodes.len() {
                break;
            }
        }
        let removed = &impact.nodes;
        let mut candidate = self.clone();
        candidate
            .scene
            .nodes
            .retain(|node| !removed.contains(&node.id));
        candidate.empty_nodes.retain(|id| !removed.contains(id));
        candidate.extras.retain(|id, _| !removed.contains(id));
        candidate.scripts.retain(|id, _| !removed.contains(id));
        candidate
            .surfaces
            .assignments
            .retain(|id, _| !removed.contains(id));
        candidate
            .cameras
            .components
            .retain(|id, _| !removed.contains(id));
        candidate
            .lights
            .components
            .retain(|id, _| !removed.contains(id));
        candidate
            .audio
            .components
            .retain(|id, _| !removed.contains(id));
        candidate
            .audio_effects
            .components
            .retain(|id, _| !removed.contains(id));
        candidate
            .particles
            .components
            .retain(|id, _| !removed.contains(id));
        candidate.effects.retain(|id| !removed.contains(&id));
        candidate.events.retain(|id| !removed.contains(&id));
        candidate.players.retain(|id| !removed.contains(&id));
        candidate.ui.retain(|id| !removed.contains(&id));
        candidate.meshes.retain(|id| !removed.contains(&id));
        candidate.navigation.retain(|id| !removed.contains(&id));
        candidate.constraints.retain(|id| !removed.contains(&id));
        candidate.physics.retain(|id| !removed.contains(&id));
        candidate
            .animators
            .legacy
            .retain(|id, _| !removed.contains(id));
        candidate
            .animators
            .components
            .retain(|id, _| !removed.contains(id));
        candidate.prefabs.retain(|id, _| !removed.contains(id));
        candidate.prefab_links.retain(|id, _| !removed.contains(id));
        candidate.inactive.retain(|id| !removed.contains(id));
        candidate.tags.retain(|id, _| !removed.contains(id));
        if candidate
            .cameras
            .main
            .is_some_and(|id| removed.contains(&id))
        {
            candidate.cameras.main = candidate.cameras.components.keys().next().copied();
        }
        if let Some(clip) = &mut candidate.animation {
            let before = clip.tracks.len();
            clip.tracks.retain(|track| !removed.contains(&track.node));
            impact.animation_tracks = before - clip.tracks.len();
            if clip.tracks.is_empty() {
                candidate.animation = None;
            }
        }
        if let Some(rules) = &mut candidate.rules {
            let before = rules.bodies.len();
            rules.bodies.retain(|body| !removed.contains(&body.node));
            impact.bodies = before - rules.bodies.len();
            let before = rules.pickups.len();
            rules.pickups.retain(|node| !removed.contains(node));
            impact.pickups = before - rules.pickups.len();
            impact.player_removed = rules.player != 0 && removed.contains(&rules.player);
            impact.native_bindings = rules.version == 3;
            if let Some(program) = &mut rules.script {
                program.rules.retain(|rule| {
                    let references_removed = match rule.when {
                        Trigger::Near { a, b, .. } => removed.contains(&a) || removed.contains(&b),
                        Trigger::AfterTicks { .. } => false,
                    } || rule.actions.iter().any(|action| {
                        matches!(action, Action::Remove { node } if removed.contains(node))
                    });
                    if references_removed || impact.player_removed {
                        impact.script_rules.push(rule.name.clone());
                        false
                    } else {
                        true
                    }
                });
            }
            // Never fabricate a replacement player or silently reinterpret the
            // remaining script's score guards. If its required player or last
            // objective is gone, retain all remaining bodies in portable mode.
            let lost_gameplay = match rules.version {
                1 => impact.player_removed || rules.pickups.is_empty(),
                2 => {
                    impact.player_removed
                        || rules
                            .script
                            .as_ref()
                            .is_some_and(|program| program.rules.is_empty())
                }
                _ => false,
            };
            if lost_gameplay {
                impact.pickups += rules.pickups.len();
                *rules = Rules::physics_only(std::mem::take(&mut rules.bodies));
                impact.physics_only = true;
            } else if rules.version == 3 && impact.player_removed {
                rules.player = 0;
            }
        }
        candidate.validated_scene()?;
        Ok((candidate, impact))
    }
}
