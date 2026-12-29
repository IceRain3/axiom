//! The components a game has a limited number of, for [`axiom_game::limits`].
use crate::Project;
use axiom_game::limits::Limited;
use std::collections::BTreeMap;

impl Project {
    /// Every limited component by the object it is on.
    pub(crate) fn limited(&self) -> BTreeMap<u32, Vec<Limited>> {
        let mut found: BTreeMap<u32, Vec<Limited>> = BTreeMap::new();
        let mut add = |id: u32, title: &'static str, limit: usize, count: usize| {
            let all = found.entry(id).or_default();
            match all.iter_mut().find(|own| own.title == title) {
                Some(own) => own.count += count,
                None => all.push(Limited {
                    title,
                    limit,
                    count,
                }),
            }
        };
        for id in self.particles.components.keys() {
            add(*id, "particle systems", crate::MAX_SYSTEMS, 1);
        }
        for id in self.animators.components.keys() {
            add(*id, "Animators", crate::MAX_ANIMATORS, 1);
        }
        for id in self.animators.legacy.keys() {
            add(*id, "Animations", crate::MAX_ANIMATORS, 1);
        }
        for id in self.audio.components.keys() {
            add(*id, "audio sources", crate::MAX_AUDIO_SOURCES, 1);
        }
        for id in self.audio_effects.components.keys() {
            let limit = crate::audio_effects::MAX_AUDIO_EFFECT_OBJECTS;
            add(*id, "objects with audio effects", limit, 1);
        }
        for id in self.effects.objects() {
            for kind in axiom_game::effects::EffectKind::ALL {
                if self.effects.has(id, kind) {
                    add(id, kind.title(), kind.limit(), 1);
                }
            }
        }
        let walks = axiom_game::navigation::MAX_NAV_COMPONENTS;
        for id in self.navigation.agents.keys() {
            add(*id, "NavMesh Agents", walks, 1);
        }
        for id in self.navigation.obstacles.keys() {
            add(*id, "NavMesh Obstacles", walks, 1);
        }
        for id in self.navigation.links.keys() {
            add(*id, "Off Mesh Links", walks, 1);
        }
        for id in self.physics.objects() {
            let kinds = axiom_game::physics::PhysicsKind::ALL;
            let count = kinds.iter().filter(|kind| self.physics.has(id, **kind));
            let title = "joints and other physics components";
            add(
                id,
                title,
                axiom_game::physics::MAX_COMPONENTS,
                count.count(),
            );
        }
        for kind in axiom_game::constraints::ConstraintKind::ALL {
            for id in self.constraints.map(kind).keys() {
                add(
                    *id,
                    kind.title(),
                    axiom_game::constraints::MAX_CONSTRAINTS,
                    1,
                );
            }
        }
        for id in self.events.triggers.keys() {
            add(*id, "Event Triggers", axiom_game::events::MAX_TRIGGERS, 1);
        }
        for id in self.players.players.keys() {
            add(*id, "Player Inputs", axiom_game::players::MAX_PLAYERS, 1);
        }
        for (id, list) in &self.scripts {
            add(
                *id,
                "scripts",
                axiom_game::behaviors::MAX_SCRIPTS,
                list.len(),
            );
        }
        found
    }
}
