//! Bounded declarative game rules executed as typed Rust data after physics.
//! No interpreter for arbitrary code, filesystem access or unbounded loops.
use axiom_animation::RuntimePose;
use axiom_core::{Error, Result};
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use axiom_scene::Scene;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_RULES: usize = 128;
pub const MAX_ACTIONS: usize = 16;
const MAX_SCORE: usize = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub target: usize,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    pub when: Trigger,
    #[serde(default)]
    pub min_score: usize,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    Near { a: u32, b: u32, radius: f32 },
    AfterTicks { ticks: u64 },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Remove { node: u32 },
    AddScore { amount: usize },
    Win,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub tick: u64,
    pub rule: String,
    pub score: usize,
    pub won: bool,
}

impl Program {
    pub fn validate(&self, scene: &Scene, player: u32) -> Result<()> {
        if !(1..=MAX_SCORE).contains(&self.target)
            || self.rules.is_empty()
            || self.rules.len() > MAX_RULES
        {
            return Err(Error("invalid script target or rule count".into()));
        }
        let nodes: BTreeSet<_> = scene.document().nodes.iter().map(|node| node.id).collect();
        let parents: BTreeSet<_> = scene
            .document()
            .nodes
            .iter()
            .filter_map(|node| node.parent)
            .collect();
        let mut names = BTreeSet::new();
        for rule in &self.rules {
            if rule.name.trim().is_empty()
                || rule.name.chars().count() > 64
                || !names.insert(&rule.name)
                || rule.min_score > self.target
                || rule.actions.len() > MAX_ACTIONS
            {
                return Err(Error(
                    "invalid script rule name, condition or action count".into(),
                ));
            }
            match rule.when {
                Trigger::Near { a, b, radius } => {
                    if a == b
                        || !nodes.contains(&a)
                        || !nodes.contains(&b)
                        || !(0.05..=100.0).contains(&radius)
                    {
                        return Err(Error("invalid proximity trigger".into()));
                    }
                }
                Trigger::AfterTicks { ticks } => {
                    if !(1..=216_000).contains(&ticks) {
                        return Err(Error("invalid timer trigger".into()));
                    }
                }
            }
            for action in &rule.actions {
                match *action {
                    Action::Remove { node } => {
                        if node == player || !nodes.contains(&node) || parents.contains(&node) {
                            return Err(Error(
                                "remove must reference a non-player leaf node".into(),
                            ));
                        }
                    }
                    Action::AddScore { amount } => {
                        if !(1..=self.target).contains(&amount) {
                            return Err(Error("invalid score action".into()));
                        }
                    }
                    Action::Win => {}
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Script {
    program: Program,
    positions: BTreeMap<u32, Vec3>,
    fired: Vec<bool>,
    events: Vec<Event>,
    score: usize,
    won: bool,
}

impl Script {
    pub(crate) fn new(program: Program, scene: &Scene, player: u32) -> Result<Self> {
        program.validate(scene, player)?;
        let count = program.rules.len();
        Ok(Self {
            program,
            positions: scene
                .iter()
                .map(|(node, matrix)| (node.id, matrix.w_axis.truncate()))
                .collect(),
            fired: vec![false; count],
            events: Vec::with_capacity(count),
            score: 0,
            won: false,
        })
    }

    pub(crate) fn score(&self) -> usize {
        self.score
    }

    pub(crate) fn target(&self) -> usize {
        self.program.target
    }

    pub(crate) fn won(&self) -> bool {
        self.won
    }

    pub(crate) fn events(&self) -> &[Event] {
        &self.events
    }

    pub(crate) fn reset(&mut self) {
        self.fired.fill(false);
        self.events.clear();
        self.score = 0;
        self.won = false;
    }

    /// Reconstruct one-shot rule state from the ordered event history.
    /// Historical proximity is not replayed; rule/score/order consistency
    /// is checked against the trusted authored program.
    pub(crate) fn restore_events(
        &mut self,
        events: Vec<Event>,
        tick: u64,
    ) -> Result<BTreeSet<u32>> {
        if events.len() > self.program.rules.len() {
            return Err(Error("saved rule history exceeds program".into()));
        }
        self.reset();
        let mut removed = BTreeSet::new();
        let mut last = (0, 0);
        for event in events {
            let index = self
                .program
                .rules
                .iter()
                .position(|rule| rule.name == event.rule)
                .ok_or_else(|| Error("unknown saved rule".into()))?;
            let rule = &self.program.rules[index];
            if event.tick == 0
                || event.tick > tick
                || (event.tick, index) <= last
                || self.fired[index]
                || self.won
                || self.score < rule.min_score
                || matches!(rule.when, Trigger::AfterTicks { ticks } if event.tick < ticks)
            {
                return Err(Error("invalid saved rule progression".into()));
            }
            for action in &rule.actions {
                match *action {
                    Action::Remove { node } => {
                        removed.insert(node);
                    }
                    Action::AddScore { amount } => {
                        self.score = (self.score + amount).min(self.program.target)
                    }
                    Action::Win => self.won = true,
                }
            }
            if event.score != self.score || event.won != self.won {
                return Err(Error("saved rule score or victory mismatch".into()));
            }
            self.fired[index] = true;
            last = (event.tick, index);
            self.events.push(event);
        }
        Ok(removed)
    }

    pub(crate) fn step(
        &mut self,
        world: &mut World,
        entities: &BTreeMap<u32, u32>,
        pose: Option<&RuntimePose>,
    ) -> Result<()> {
        let tick = world.tick();
        for (index, rule) in self.program.rules.iter().enumerate() {
            if self.fired[index] || self.score < rule.min_score {
                continue;
            }
            let ready = match rule.when {
                Trigger::AfterTicks { ticks } => tick >= ticks,
                Trigger::Near { a, b, radius } => {
                    let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
                    let position = |node: u32| -> Option<Vec3> {
                        let entity = *entities.get(&node)?;
                        world.get(entity).ok()?;
                        let authored = pose
                            .and_then(|pose| pose.world_matrix(node))
                            .map_or(self.positions[&node], |matrix| matrix.w_axis.truncate());
                        Some(
                            bodies
                                .get(entity)
                                .map_or(authored, |body| Vec3::from_array(body.position)),
                        )
                    };
                    position(a)
                        .zip(position(b))
                        .is_some_and(|(a, b)| a.distance_squared(b) <= radius * radius)
                }
            };
            if !ready {
                continue;
            }
            for action in &rule.actions {
                match *action {
                    Action::Remove { node } => {
                        let entity = entities[&node];
                        if world.get(entity).is_ok() {
                            world.despawn(entity)?;
                        }
                    }
                    Action::AddScore { amount } => {
                        self.score = (self.score + amount).min(self.program.target);
                    }
                    Action::Win => self.won = true,
                }
            }
            self.fired[index] = true;
            self.events.push(Event {
                tick,
                rule: rule.name.clone(),
                score: self.score,
                won: self.won,
            });
            if self.won {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Game, Input, Rules};

    fn fixture() -> (Scene, Rules) {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules =
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
        (scene, rules)
    }

    #[test]
    fn rejects_invalid_rules_and_player_removal() {
        let (scene, mut rules) = fixture();
        let program = rules.script.as_mut().unwrap();
        program.rules[0].actions.push(Action::Remove { node: 1 });
        assert!(program.validate(&scene, 1).is_err());
        program.rules[0].actions.pop();
        program.rules[0].when = Trigger::Near {
            a: 1,
            b: 999,
            radius: 1.0,
        };
        assert!(program.validate(&scene, 1).is_err());
        program.rules[0].when = Trigger::AfterTicks { ticks: 0 };
        assert!(program.validate(&scene, 1).is_err());
        program.rules[0].when = Trigger::AfterTicks { ticks: 1 };
        program.rules[0].name = program.rules[1].name.clone();
        assert!(program.validate(&scene, 1).is_err());
    }

    #[test]
    fn timers_fire_once_and_score_guards_follow_rule_order() {
        let (scene, mut rules) = fixture();
        rules.script = Some(Program {
            target: 3,
            rules: vec![
                Rule {
                    name: "first".into(),
                    when: Trigger::AfterTicks { ticks: 2 },
                    min_score: 0,
                    actions: vec![Action::AddScore { amount: 1 }],
                },
                Rule {
                    name: "second".into(),
                    when: Trigger::AfterTicks { ticks: 1 },
                    min_score: 1,
                    actions: vec![Action::AddScore { amount: 3 }],
                },
            ],
        });
        let mut game = Game::new(&scene, &rules).unwrap();
        game.step(Input::default()).unwrap();
        assert!(game.events().is_empty());
        for _ in 0..10 {
            game.step(Input::default()).unwrap();
        }
        assert_eq!(game.score(), 3);
        assert!(!game.won());
        assert_eq!(game.events().len(), 2);
        assert_eq!(game.events()[0].tick, 2);
        assert_eq!(game.events()[1].tick, 2);
    }

    #[test]
    fn removed_node_no_longer_triggers_proximity() {
        let (scene, mut rules) = fixture();
        rules.script = Some(Program {
            target: 1,
            rules: vec![
                Rule {
                    name: "remove".into(),
                    when: Trigger::AfterTicks { ticks: 1 },
                    min_score: 0,
                    actions: vec![Action::Remove { node: 8 }],
                },
                Rule {
                    name: "near".into(),
                    when: Trigger::Near {
                        a: 1,
                        b: 8,
                        radius: 100.0,
                    },
                    min_score: 0,
                    actions: vec![Action::Win],
                },
            ],
        });
        let mut game = Game::new(&scene, &rules).unwrap();
        game.step(Input::default()).unwrap();
        assert_eq!(game.events().len(), 1);
        assert!(!game.won());
    }
}
