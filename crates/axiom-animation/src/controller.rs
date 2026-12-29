//! A graph of states an Animator goes through by itself (Unity's Animator
//! Controller): states play clips or mixes of clips, transitions lead from
//! one to the next when parameters say so, and layers with a mask have graphs
//! of their own. Scripts only set the parameters. Clips are named as the
//! Animator has them, so that characters with clips of their own under the
//! same names share a controller.
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const CONTROLLER_VERSION: u32 = 1;
const MAX_FILE: u64 = 16 << 20;
/// The longest transition, in seconds.
pub const MAX_TRANSITION: f32 = 10.0;

fn one() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

fn not(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterKind {
    Number,
    Integer,
    /// True (1) or false (0).
    Flag,
    /// A flag the transition that needed it takes back.
    Trigger,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub name: String,
    pub kind: ParameterKind,
    /// At the start.
    #[serde(default)]
    pub value: f32,
}

/// A clip at a place of a mix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point<At> {
    pub at: At,
    pub clip: String,
}

/// What a state plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Motion {
    /// A clip by its name or file; empty: the pose of the scene.
    Clip(String),
    /// Mixed by one number: stand, walk, run.
    Line { by: String, points: Vec<Point<f32>> },
    /// Mixed by two: forwards and sideways.
    Plane {
        by: [String; 2],
        points: Vec<Point<[f32; 2]>>,
        /// By direction and distance from the middle, for steps to all
        /// sides: halfway between forwards and sideways is a whole step
        /// that way and not half a stand. Else by the places alone.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        directional: bool,
    },
}

impl Default for Motion {
    fn default() -> Self {
        Self::Clip(String::new())
    }
}

impl Controller {
    /// With places for the states that have none of their own or stand on
    /// another one, for a window to draw them.
    pub fn laid_out(&self) -> Self {
        /// A little more than a state is drawn with.
        const STEP: [f32; 2] = [200.0, 110.0];
        const ROW: usize = 4;
        let mut graph = self.clone();
        for layer in &mut graph.layers {
            let near =
                |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 20.0 && (a[1] - b[1]).abs() < 20.0;
            let mut taken: Vec<[f32; 2]> = Vec::new();
            let mut homeless = Vec::new();
            for (at, state) in layer.states.iter().enumerate() {
                // Files made by hand say nothing, which is the corner.
                let nowhere = state.place == [0.0; 2] && layer.states.len() > 1;
                if nowhere || taken.iter().any(|own| near(*own, state.place)) {
                    homeless.push(at);
                } else {
                    taken.push(state.place);
                }
            }
            // Under those that are where somebody put them.
            let lowest = taken.iter().map(|own| own[1]).fold(f32::MIN, f32::max);
            let top = if taken.is_empty() {
                40.0
            } else {
                lowest + STEP[1]
            };
            for (number, at) in homeless.into_iter().enumerate() {
                let (column, row) = ((number % ROW) as f32, (number / ROW) as f32);
                layer.states[at].place = [40.0 + column * STEP[0], top + row * STEP[1]];
            }
        }
        graph
    }
}

impl Motion {
    pub fn clips(&self) -> Vec<&str> {
        match self {
            Self::Clip(clip) => vec![clip],
            Self::Line { points, .. } => points.iter().map(|point| &*point.clip).collect(),
            Self::Plane { points, .. } => points.iter().map(|point| &*point.clip).collect(),
        }
    }

    fn parameters(&self) -> Vec<&str> {
        match self {
            Self::Clip(_) => Vec::new(),
            Self::Line { by, .. } => vec![by],
            Self::Plane { by, .. } => by.iter().map(String::as_str).collect(),
        }
    }

    /// The share of each of its clips, 1 together, with `value` giving the
    /// parameters.
    pub fn shares(&self, value: impl Fn(&str) -> f32, shares: &mut Vec<f32>) {
        shares.clear();
        match self {
            Self::Clip(_) => shares.push(1.0),
            Self::Line { by, points } => {
                let at = value(by);
                shares.resize(points.len(), 0.0);
                // The nearest ones below and above.
                let below = (0..points.len()).filter(|i| points[*i].at <= at);
                let below = below.max_by(|a, b| points[*a].at.total_cmp(&points[*b].at));
                let above = (0..points.len()).filter(|i| points[*i].at > at);
                let above = above.min_by(|a, b| points[*a].at.total_cmp(&points[*b].at));
                match (below, above) {
                    (Some(low), Some(high)) => {
                        let room = points[high].at - points[low].at;
                        let share = (at - points[low].at) / room;
                        (shares[low], shares[high]) = (1.0 - share, share);
                    }
                    (Some(only), None) | (None, Some(only)) => shares[only] = 1.0,
                    (None, None) => {}
                }
            }
            Self::Plane {
                by,
                points,
                directional: true,
            } => {
                by_direction(points, [value(&by[0]), value(&by[1])], shares);
            }
            Self::Plane { by, points, .. } => {
                let at = [value(&by[0]), value(&by[1])];
                // Each fades towards every other: 1 at itself, 0 at that.
                shares.extend(points.iter().enumerate().map(|(own, point)| {
                    let others = points.iter().enumerate();
                    let others = others.filter(|(other, _)| *other != own);
                    let share = others.map(|(_, other)| {
                        let way = [other.at[0] - point.at[0], other.at[1] - point.at[1]];
                        let from = [at[0] - point.at[0], at[1] - point.at[1]];
                        let long = way[0] * way[0] + way[1] * way[1];
                        1.0 - (from[0] * way[0] + from[1] * way[1]) / long.max(1e-12)
                    });
                    share.fold(1.0f32, f32::min).max(0.0)
                }));
                make_one(shares);
            }
        }
    }
}

fn make_one(shares: &mut [f32]) {
    let all: f32 = shares.iter().sum();
    if all > 1e-6 {
        shares.iter_mut().for_each(|share| *share /= all);
    } else if let Some(first) = shares.first_mut() {
        *first = 1.0;
    }
}

/// Unity's Freeform Directional: each clip fades towards every other by how
/// far from the middle and in which direction the place is between them.
fn by_direction(points: &[Point<[f32; 2]>], at: [f32; 2], shares: &mut Vec<f32>) {
    /// How much a direction counts next to a distance.
    const TURN: f32 = 2.0;
    let long = |[x, y]: [f32; 2]| x.hypot(y);
    // Farther than all of them it is as at the farthest.
    let most = points.iter().map(|point| long(point.at));
    let far = long(at).min(most.fold(0.0, f32::max));
    // In the middle there is no direction to go by.
    let middle = points.iter().position(|point| long(point.at) < 1e-6);
    if let (Some(middle), true) = (middle, far < 1e-6) {
        shares.resize(points.len(), 0.0);
        shares[middle] = 1.0;
        return;
    }
    let angle = |from: [f32; 2], to: [f32; 2]| {
        let cross = from[0] * to[1] - from[1] * to[0];
        TURN * cross.atan2(from[0] * to[0] + from[1] * to[1])
    };
    shares.extend(points.iter().enumerate().map(|(own, point)| {
        let size = long(point.at);
        let others = points.iter().enumerate();
        let others = others.filter(|(other, _)| *other != own);
        let share = others.map(|(_, other)| {
            let to = long(other.at);
            let mean = ((size + to) * 0.5).max(1e-6);
            // The middle is in every direction.
            let turned = size > 1e-6 && to > 1e-6;
            let turn = |place: [f32; 2]| if turned { angle(point.at, place) } else { 0.0 };
            let way = [(to - size) / mean, turn(other.at)];
            let from = [(far - size) / mean, turn(at)];
            let long = way[0] * way[0] + way[1] * way[1];
            1.0 - (from[0] * way[0] + from[1] * way[1]) / long.max(1e-12)
        });
        share.fold(1.0f32, f32::min).max(0.0)
    }));
    make_one(shares);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub name: String,
    #[serde(default)]
    pub motion: Motion,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f32,
    /// A number the speed is multiplied with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_by: Option<String>,
    /// None: as its clip is set, else as the Animator; a mix repeats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    /// Where the window draws it.
    #[serde(default)]
    pub place: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Test {
    Greater,
    Less,
    Equal,
    Differs,
    /// A flag is true, or a trigger was fired.
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub parameter: String,
    pub is: Test,
    #[serde(default)]
    pub value: f32,
}

impl Condition {
    pub fn holds(&self, now: f32) -> bool {
        match self.is {
            Test::Greater => now > self.value,
            Test::Less => now < self.value,
            Test::Equal => now == self.value,
            Test::Differs => now != self.value,
            Test::On => now != 0.0,
            Test::Off => now == 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// None: from any state but the one it leads to.
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    /// How long it takes.
    #[serde(default)]
    pub seconds: f32,
    /// Wait until so much of the state has played: 1 is its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<f32>,
    /// Another transition may begin before this one is over.
    #[serde(default, skip_serializing_if = "not")]
    pub interrupt: bool,
    /// All of them have to hold.
    #[serde(default)]
    pub when: Vec<Condition>,
}

/// A graph on some of the bones; the first layer has all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphLayer {
    pub name: String,
    /// Bones, by path or name, that it moves with all under them. None: all.
    #[serde(default)]
    pub bones: Vec<String>,
    #[serde(default = "one")]
    pub weight: f32,
    #[serde(default, skip_serializing_if = "not")]
    pub additive: bool,
    /// The state it begins in; empty: the first.
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub states: Vec<State>,
    #[serde(default)]
    pub transitions: Vec<Transition>,
}

impl GraphLayer {
    pub fn state(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|state| state.name == name)
    }

    pub fn first(&self) -> Option<usize> {
        let first = self.state(&self.start);
        first.or((!self.states.is_empty()).then_some(0))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controller {
    pub version: u32,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    pub layers: Vec<GraphLayer>,
}

impl Default for Controller {
    /// One layer without states.
    fn default() -> Self {
        Self {
            version: CONTROLLER_VERSION,
            parameters: Vec::new(),
            layers: vec![GraphLayer {
                name: "Base".into(),
                bones: Vec::new(),
                weight: 1.0,
                additive: false,
                start: String::new(),
                states: Vec::new(),
                transitions: Vec::new(),
            }],
        }
    }
}

fn names<'a>(what: &str, names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut known = BTreeSet::new();
    for name in names {
        if name.trim().is_empty() || name.chars().count() > 128 {
            return Err(Error(format!(
                "a {what} needs a name of up to 128 characters"
            )));
        }
        if !known.insert(name) {
            return Err(Error(format!("two of the {what}s are called {name}")));
        }
    }
    Ok(())
}

impl Controller {
    pub fn parameter(&self, name: &str) -> Option<usize> {
        self.parameters.iter().position(|own| own.name == name)
    }

    fn number(&self, name: &str) -> Result<()> {
        let known = self.parameter(name).map(|at| self.parameters[at].kind);
        match known {
            Some(ParameterKind::Number | ParameterKind::Integer) => Ok(()),
            Some(_) => Err(Error(format!("the parameter {name} is not a number"))),
            None => Err(Error(format!("there is no parameter {name}"))),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != CONTROLLER_VERSION {
            return Err(Error("unsupported animator controller version".into()));
        }
        names(
            "parameter",
            self.parameters.iter().map(|own| own.name.as_str()),
        )?;
        names("layer", self.layers.iter().map(|own| own.name.as_str()))?;
        if self.layers.is_empty() {
            return Err(Error("an animator controller needs a layer".into()));
        }
        if self.parameters.iter().any(|own| !own.value.is_finite()) {
            return Err(Error("animation values must be finite".into()));
        }
        self.layers.iter().try_for_each(|layer| {
            let told = |error: Error| Error(format!("layer {}: {}", layer.name, error.0));
            self.check(layer).map_err(told)
        })
    }

    fn check(&self, layer: &GraphLayer) -> Result<()> {
        names("state", layer.states.iter().map(|own| own.name.as_str()))?;
        if !(0.0..=1.0).contains(&layer.weight) {
            return Err(Error(format!(
                "its weight must be 0 to 1, it is {}",
                layer.weight
            )));
        }
        if !layer.start.is_empty() && layer.state(&layer.start).is_none() {
            return Err(Error(format!("there is no state {}", layer.start)));
        }
        for state in &layer.states {
            let told = |error: Error| Error(format!("state {}: {}", state.name, error.0));
            let speed = state.speed_by.as_deref();
            let wanted = state.motion.parameters().into_iter().chain(speed);
            for name in wanted {
                self.number(name).map_err(told)?;
            }
            if !(-10.0..=10.0).contains(&state.speed)
                || state.place.iter().any(|at| !at.is_finite())
            {
                return Err(told(Error("its speed must be within ±10".into())));
            }
            let places: Vec<[f32; 2]> = match &state.motion {
                Motion::Clip(_) => vec![[0.0; 2]],
                Motion::Line { points, .. } => points.iter().map(|point| [point.at, 0.0]).collect(),
                Motion::Plane { points, .. } => points.iter().map(|point| point.at).collect(),
            };
            let twice = |at: usize| places[..at].contains(&places[at]);
            if places.iter().flatten().any(|at| !at.is_finite()) || (0..places.len()).any(twice) {
                return Err(told(Error(
                    "the clips of a mix need places of their own".into(),
                )));
            }
        }
        for transition in &layer.transitions {
            self.check_transition(layer, transition)?;
        }
        Ok(())
    }

    fn check_transition(&self, layer: &GraphLayer, transition: &Transition) -> Result<()> {
        let from = transition.from.as_deref();
        let told = |error: String| {
            let from = from.unwrap_or("*");
            Error(format!(
                "the transition from {from} to {}: {error}",
                transition.to
            ))
        };
        for name in from.into_iter().chain([transition.to.as_str()]) {
            if layer.state(name).is_none() {
                return Err(told(format!("there is no state {name}")));
            }
        }
        if !(0.0..=MAX_TRANSITION).contains(&transition.seconds)
            || !transition
                .after
                .is_none_or(|after| (0.0..=1000.0).contains(&after))
        {
            return Err(told(format!(
                "it takes 0 to {MAX_TRANSITION} seconds, and waits for 0 to 1000 passes"
            )));
        }
        if transition.when.is_empty() && transition.after.is_none() {
            return Err(told(
                "it needs a condition, or to wait for the end of the state".into(),
            ));
        }
        for condition in &transition.when {
            let name = &condition.parameter;
            let kind = self.parameter(name).map(|at| self.parameters[at].kind);
            let kind = kind.ok_or_else(|| told(format!("there is no parameter {name}")))?;
            let flag = matches!(kind, ParameterKind::Flag | ParameterKind::Trigger);
            let on_off = matches!(condition.is, Test::On | Test::Off);
            if flag != on_off || !condition.value.is_finite() {
                return Err(told(format!("the parameter {name} cannot be asked that")));
            }
        }
        Ok(())
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let controller: Self = serde_json::from_slice(bytes)
            .map_err(|error| Error(format!("invalid animator controller: {error}")))?;
        controller.validate()?;
        Ok(controller)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))
    }

    pub fn load(path: &std::path::Path) -> Result<Self> {
        let told = |error: std::io::Error| Error(error.to_string());
        let size = std::fs::metadata(path).map_err(told)?.len();
        if size > MAX_FILE {
            return Err(Error(format!(
                "the animator controller has {size} bytes of at most {MAX_FILE}: split it into several"
            )));
        }
        Self::from_json(&std::fs::read(path).map_err(told)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk() -> Controller {
        Controller::from_json(
            br#"{"version": 1,
            "parameters": [{"name": "speed", "kind": "number"},
                {"name": "side", "kind": "number"}, {"name": "hit", "kind": "trigger"}],
            "layers": [{"name": "Base", "states": [
                {"name": "Move", "motion": {"line": {"by": "speed", "points": [
                    {"at": 0, "clip": "Idle"}, {"at": 2, "clip": "Walk"}, {"at": 6, "clip": "Run"}]}}},
                {"name": "Hit", "motion": {"clip": "Hit"}, "looping": false}],
              "transitions": [
                {"to": "Hit", "seconds": 0.1, "when": [{"parameter": "hit", "is": "on"}]},
                {"from": "Hit", "to": "Move", "after": 1.0}]}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn a_controller_goes_to_a_file_and_back() {
        let controller = walk();
        let text = controller.to_json().unwrap();
        assert_eq!(Controller::from_json(&text).unwrap(), controller);
        assert!(Controller::default().validate().is_ok());
    }

    #[test]
    fn what_cannot_work_is_refused_with_the_place() {
        let wrong = |change: &dyn Fn(&mut Controller), told: &str| {
            let mut controller = walk();
            change(&mut controller);
            let error = controller.validate().unwrap_err().0;
            assert!(error.contains(told), "{error}");
        };
        wrong(&|own| own.layers.clear(), "needs a layer");
        wrong(
            &|own| own.parameters[1].name = "speed".into(),
            "are called speed",
        );
        wrong(&|own| own.layers[0].start = "Fly".into(), "no state Fly");
        wrong(
            &|own| own.layers[0].states[1].name = "Move".into(),
            "are called Move",
        );
        wrong(
            &|own| own.layers[0].transitions[0].to = "Fly".into(),
            "no state Fly",
        );
        wrong(
            &|own| own.layers[0].transitions[0].when.clear(),
            "needs a condition",
        );
        wrong(
            &|own| own.layers[0].transitions[0].when[0].is = Test::Greater,
            "hit cannot be asked",
        );
        wrong(
            &|own| own.parameters[0].kind = ParameterKind::Flag,
            "not a number",
        );
        wrong(&|own| drop(own.parameters.remove(0)), "no parameter speed");
        wrong(&|own| own.layers[0].weight = 2.0, "layer Base: its weight");
        assert!(Controller::from_json(b"{}").is_err());
    }

    fn point<At>(at: At, clip: &str) -> Point<At> {
        Point {
            at,
            clip: clip.into(),
        }
    }

    #[test]
    fn states_without_a_place_get_one_each() {
        let state = |name: &str, place: [f32; 2]| State {
            place,
            ..serde_json::from_value(serde_json::json!({ "name": name })).unwrap()
        };
        let graph = |states: Vec<State>| {
            let mut graph = Controller::from_json(
                br#"{"version": 1, "layers": [{"name": "Base", "states": [{"name": "A"}]}]}"#,
            )
            .unwrap();
            graph.layers[0].states = states;
            graph.laid_out().layers.remove(0).states
        };
        let names: Vec<String> = (0..6).map(|at| format!("S{at}")).collect();
        let mut states: Vec<State> = names.iter().map(|name| state(name, [0.0; 2])).collect();
        states[2].place = [300.0, 500.0];
        states[5].place = [300.0, 505.0];
        let laid = graph(states);
        assert_eq!(laid[2].place, [300.0, 500.0], "it stays");
        for (at, own) in laid.iter().enumerate() {
            for other in &laid[..at] {
                let away = (own.place[0] - other.place[0]).abs() >= 100.0
                    || (own.place[1] - other.place[1]).abs() >= 100.0;
                assert!(away, "{own:?} {other:?}");
            }
        }
        let kept = vec![state("A", [40.0, 40.0]), state("B", [240.0, 40.0])];
        assert_eq!(graph(kept.clone()), kept);
    }

    #[test]
    fn mixes_go_from_clip_to_clip() {
        let of = |motion: &Motion, x: f32, y: f32| {
            let mut shares = Vec::new();
            let value = |name: &str| if name == "x" { x } else { y };
            motion.shares(value, &mut shares);
            let all: f32 = shares.iter().sum();
            assert!((all - 1.0).abs() < 1e-5, "{shares:?}");
            shares
        };
        let line = Motion::Line {
            by: "x".into(),
            // In any order.
            points: vec![point(6.0, "Run"), point(0.0, "Idle"), point(2.0, "Walk")],
        };
        assert_eq!(of(&line, -1.0, 0.0), [0.0, 1.0, 0.0]);
        assert_eq!(of(&line, 1.0, 0.0), [0.0, 0.5, 0.5]);
        assert_eq!(of(&line, 5.0, 0.0), [0.75, 0.0, 0.25]);
        assert_eq!(of(&line, 60.0, 0.0), [1.0, 0.0, 0.0]);
        let plane = Motion::Plane {
            by: ["x".into(), "y".into()],
            points: vec![
                point([0.0, 0.0], "Idle"),
                point([0.0, 1.0], "Forward"),
                point([1.0, 0.0], "Right"),
                point([-1.0, 0.0], "Left"),
            ],
            directional: false,
        };
        assert_eq!(of(&plane, 0.0, 0.0), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(of(&plane, 0.0, 1.0), [0.0, 1.0, 0.0, 0.0]);
        let shares = of(&plane, 0.7, 0.7);
        assert!((shares[1] - shares[2]).abs() < 1e-5 && shares[3] == 0.0);
        assert!(shares[0] > 0.2, "{shares:?}");
        // Of old files it is not said.
        let text = serde_json::to_string(&plane).unwrap();
        assert!(!text.contains("directional"), "{text}");
        assert_eq!(serde_json::from_str::<Motion>(&text).unwrap(), plane);

        let Motion::Plane { by, mut points, .. } = plane else {
            unreachable!()
        };
        points.push(point([0.0, -1.0], "Back"));
        points.push(point([0.0, 2.0], "Run"));
        let plane = Motion::Plane {
            by,
            points,
            directional: true,
        };
        for (x, y, own) in [(0.0, 0.0, 0), (0.0, 1.0, 1), (1.0, 0.0, 2), (0.0, 2.0, 5)] {
            let shares = of(&plane, x, y);
            assert!((shares[own] - 1.0).abs() < 1e-5, "{x} {y}: {shares:?}");
        }
        // Aside and forwards at a whole step nobody stands.
        let shares = of(&plane, 0.7, 0.7);
        assert!(shares[0] < 0.02, "{shares:?}");
        assert!((shares[1] - shares[2]).abs() < 1e-5 && shares[1] > 0.45);
        // Half a step on the way of a clip is half a stand; far outside all
        // is as at the edge.
        let shares = of(&plane, 0.5, 0.0);
        assert!((shares[0] - 0.5).abs() < 1e-5 && (shares[2] - 0.5).abs() < 1e-5);
        assert!(of(&plane, 9.0, 0.0)[2] > 0.95);
        // Without a middle too, and right in it.
        let Motion::Plane { by, mut points, .. } = plane else {
            unreachable!()
        };
        points.remove(0);
        let plane = Motion::Plane {
            by,
            points,
            directional: true,
        };
        assert!(of(&plane, 0.0, 0.0).iter().all(|share| share.is_finite()));
    }
}
