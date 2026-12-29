//! An Animator with a controller: which states its layers are in, what they
//! play and when they go over to others. Runs at the fixed step; the graph
//! was read before.
use crate::animators::{repeats, Clips, Ways, MAX_ANIMATION_FADE};
use axiom_animation::controller::{Controller, Motion, ParameterKind, Transition};
use axiom_animation::model::{events_on, Clock, Pose, Rig, Wrap};
use axiom_animation::root_motion::Way;
use std::sync::Arc;

/// A state that plays.
#[derive(Clone)]
struct Playing {
    state: usize,
    /// Its time goes from 0 to 1, however long its clips are.
    clock: Clock,
    fresh: bool,
    /// How often it has passed, with the part of the pass it is in.
    before: f32,
    total: f32,
    shares: Vec<f32>,
    duration: f32,
}

struct Fade {
    /// None: from the pose there was.
    from: Option<Playing>,
    elapsed: f32,
    seconds: f32,
    interrupt: bool,
}

/// A layer of the graph and where it is.
struct Run {
    weight: f32,
    mask: Vec<bool>,
    playing: Option<Playing>,
    fade: Option<Fade>,
    pose: Pose,
    left: Pose,
    /// One clip of a mix.
    one: Pose,
    /// For what is added: the start of the state.
    begin: Pose,
    moves: Vec<bool>,
}

pub(crate) struct Machine {
    graph: Arc<Controller>,
    values: Vec<f32>,
    runs: Vec<Run>,
    /// The clips of each state of each layer, as the Animator has them.
    clips: Vec<Vec<Vec<Option<usize>>>>,
    /// What the Animator repeats that is not set itself.
    looping: bool,
}

/// Clips with their times and shares, the bones they are for, a weight.
type Parts<'a> = (Vec<(usize, f32, f32)>, Option<&'a [bool]>, f32);

/// What a layer of a graph does now.
pub(crate) struct Now<'a> {
    pub state: &'a str,
    /// The clip that has the most of it.
    pub clip: Option<usize>,
    pub time: f32,
    pub duration: f32,
    pub playing: bool,
    pub fading: bool,
}

/// What the window of the controller shows of a running one.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MachineView {
    pub values: Vec<f32>,
    pub layers: Vec<MachineLayerView>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MachineLayerView {
    pub state: Option<String>,
    /// The state it comes from, and how far it has come, 0 to 1.
    pub from: Option<String>,
    pub share: f32,
    /// The part of the state that has played.
    pub phase: f32,
}

type Tell<'a> = &'a mut dyn FnMut(Option<&str>, usize, usize);
type Taken<'a> = Option<(&'a Rig, &'a mut Ways, &'a mut Way)>;

impl Machine {
    pub fn new(
        graph: &Arc<Controller>,
        rig: &Rig,
        looping: bool,
        find: impl Fn(&str) -> Option<usize>,
    ) -> Self {
        let pose = Pose::new(rig);
        let runs = graph.layers.iter().enumerate().map(|(at, layer)| {
            // The first one is the whole body.
            let mask = if at == 0 {
                vec![true; rig.len()]
            } else {
                rig.mask(&layer.bones).0
            };
            Run {
                weight: if at == 0 { 1.0 } else { layer.weight },
                moves: vec![false; mask.len()],
                mask,
                playing: None,
                fade: None,
                pose: pose.clone(),
                left: pose.clone(),
                one: pose.clone(),
                begin: pose.clone(),
            }
        });
        let mut machine = Self {
            values: Vec::new(),
            runs: runs.collect(),
            clips: Vec::new(),
            graph: graph.clone(),
            looping,
        };
        machine.bind(find);
        machine
    }

    /// Look the clips up: the Animator got others.
    pub fn bind(&mut self, find: impl Fn(&str) -> Option<usize>) {
        let layers = self.graph.layers.iter().map(|layer| {
            let states = layer.states.iter();
            let clips = states.map(|state| {
                let clips = state.motion.clips();
                clips.into_iter().map(&find).collect()
            });
            clips.collect()
        });
        self.clips = layers.collect();
    }

    /// Names in the graph the Animator has no clip for.
    pub fn missing(&self) -> Vec<String> {
        let mut names = Vec::new();
        for (layer, clips) in self.graph.layers.iter().zip(&self.clips) {
            for (state, clips) in layer.states.iter().zip(clips) {
                for (name, clip) in state.motion.clips().into_iter().zip(clips) {
                    if clip.is_none() && !name.is_empty() && !names.iter().any(|own| own == name) {
                        names.push(name.to_owned());
                    }
                }
            }
        }
        names
    }

    pub fn restart(&mut self, clips: &Clips) {
        let parameters = self.graph.parameters.iter();
        self.values = parameters.map(|parameter| parameter.value).collect();
        for at in 0..self.runs.len() {
            let first = self.graph.layers[at].first();
            let playing = first.map(|state| self.begin(at, state, clips));
            let run = &mut self.runs[at];
            (run.playing, run.fade) = (playing, None);
        }
    }

    /// Take over where another state of this graph was.
    pub fn go_on(&mut self, before: &Self, clips: &Clips) {
        for (parameter, value) in before.graph.parameters.iter().zip(&before.values) {
            self.set(&parameter.name, *value);
        }
        for (own, run) in before.graph.layers.iter().zip(&before.runs) {
            let (Some(layer), Some(was)) = (self.layer(Some(&own.name)), &run.playing) else {
                continue;
            };
            let state = self.graph.layers[layer].state(&own.states[was.state].name);
            if let Some(state) = state {
                let mut playing = self.begin(layer, state, clips);
                playing.clock.time = was.clock.time;
                playing.clock.playing = was.clock.playing;
                (playing.total, playing.before) = (was.total, was.before);
                playing.fresh = was.fresh;
                self.runs[layer].playing = Some(playing);
            }
        }
    }

    fn value(&self, name: &str) -> f32 {
        let at = self.graph.parameter(name);
        at.map_or(0.0, |at| self.values[at])
    }

    fn begin(&self, layer: usize, state: usize, clips: &Clips) -> Playing {
        let own = &self.graph.layers[layer].states[state];
        let clip = self.clips[layer][state].first().copied().flatten();
        // A mix goes on and on unless it is said otherwise.
        let looping = own.looping.unwrap_or(match own.motion {
            Motion::Clip(_) => repeats(clips, clip, self.looping),
            _ => true,
        });
        let mut playing = Playing {
            state,
            clock: Clock {
                time: if own.speed < 0.0 { 1.0 } else { 0.0 },
                speed: 1.0,
                looping,
                playing: true,
                wrap: Wrap::Default,
            },
            fresh: true,
            before: 0.0,
            total: 0.0,
            shares: Vec::new(),
            duration: 0.0,
        };
        self.mix(layer, &mut playing, clips);
        playing
    }

    /// The shares of the clips as the parameters are now.
    fn mix(&self, layer: usize, playing: &mut Playing, clips: &Clips) {
        let own = &self.graph.layers[layer].states[playing.state];
        let mut shares = std::mem::take(&mut playing.shares);
        own.motion.shares(|name| self.value(name), &mut shares);
        let long = self.clips[layer][playing.state].iter().zip(&shares);
        // They go in step: each takes as long as all of them together.
        playing.duration = long
            .map(|(clip, share)| clip.map_or(0.0, |clip| clips[clip].duration()) * share)
            .sum();
        playing.shares = shares;
    }

    /// The clip with the most of a state.
    fn main(&self, layer: usize, playing: &Playing) -> Option<usize> {
        let clips = &self.clips[layer][playing.state];
        let most = clips.iter().zip(&playing.shares);
        let most = most.max_by(|a, b| a.1.total_cmp(b.1))?;
        *most.0
    }

    fn play_on(
        &self,
        layer: usize,
        playing: &mut Playing,
        seconds: f32,
        clips: &Clips,
        mut ways: Taken<'_>,
        mut tell: impl FnMut(usize, usize),
    ) {
        self.mix(layer, playing, clips);
        let own = &self.graph.layers[layer].states[playing.state];
        let by = own.speed_by.as_ref().map_or(1.0, |name| self.value(name));
        let pace = seconds * own.speed * by.clamp(-100.0, 100.0);
        playing.before = playing.total;
        let fresh = std::mem::take(&mut playing.fresh);
        if playing.duration <= 0.0 {
            // A pose without a length is over at once.
            playing.total += 1.0;
            return;
        }
        if !playing.clock.playing {
            return;
        }
        let step = pace / playing.duration;
        let main = self.main(layer, playing);
        let events = main.map(|clip| (clip, clips[clip].clip()));
        let mut begins = fresh;
        let mut gone = vec![Way::default(); playing.shares.len()];
        playing.clock.advance_by(step, 1.0, |[from, to], anew| {
            let begins = std::mem::take(&mut begins) || anew;
            if let Some((clip, own)) = &events {
                // Of a mix only the clip with the most of it: two of them
                // would step twice.
                let piece = [from * own.duration, to * own.duration];
                events_on(&own.events, piece, begins).for_each(|event| tell(*clip, event));
            }
            let Some((rig, ways, _)) = &mut ways else {
                return;
            };
            for (gone, clip) in gone.iter_mut().zip(&self.clips[layer][playing.state]) {
                if let Some(clip) = clip {
                    let long = clips[*clip].duration();
                    let piece = [from * long, to * long];
                    *gone = gone.then(ways.of(rig, clips, *clip, piece));
                }
            }
        });
        if let Some((.., way)) = ways {
            for (gone, share) in gone.iter().zip(&playing.shares) {
                way.shift += gone.shift * *share;
                way.turn += gone.turn * *share;
            }
        }
        playing.total += step.abs();
        if !playing.clock.playing {
            playing.total = playing.total.max(1.0);
        }
    }

    fn passed(after: f32, playing: &Playing) -> bool {
        if playing.clock.looping && after <= 1.0 {
            // At that part of every pass.
            (playing.total - after).floor() > (playing.before - after).floor()
        } else if playing.clock.looping {
            playing.total >= after
        } else {
            playing.total >= after.min(1.0)
        }
    }

    /// The transition that is due.
    fn due(&self, layer: usize) -> Option<&Transition> {
        let run = &self.runs[layer];
        let playing = run.playing.as_ref()?;
        if run.fade.as_ref().is_some_and(|fade| !fade.interrupt) {
            return None;
        }
        let own = &self.graph.layers[layer];
        let now = &own.states[playing.state].name;
        let of = |any: bool| {
            let all = own.transitions.iter();
            all.filter(move |transition| match &transition.from {
                None => any && transition.to != *now,
                Some(from) => !any && from == now,
            })
        };
        let mut all = of(true).chain(of(false));
        all.find(|transition| {
            let in_time = transition
                .after
                .is_none_or(|after| Self::passed(after, playing));
            let mut when = transition.when.iter();
            in_time && when.all(|condition| condition.holds(self.value(&condition.parameter)))
        })
    }

    /// Go on by some seconds; `rate`: the speed of the Animator. Whether
    /// there is another pose.
    pub fn advance(
        &mut self,
        seconds: f32,
        rate: f32,
        clips: &Clips,
        mut ways: Taken<'_>,
        tell: Tell<'_>,
    ) -> bool {
        let mut fired = Vec::new();
        let mut changed = false;
        for at in 0..self.runs.len() {
            let Some(mut playing) = self.runs[at].playing.take() else {
                continue;
            };
            changed = true;
            let name = (at > 0).then(|| self.graph.layers[at].name.clone());
            let heard = self.runs[at].weight > 0.0;
            // Only the whole body goes anywhere.
            let mut way = Way::default();
            let mut taken = ways.as_mut().filter(|_| at == 0);
            let own = taken
                .as_mut()
                .map(|(rig, ways, _)| (*rig, &mut **ways, &mut way));
            self.play_on(
                at,
                &mut playing,
                seconds * rate,
                clips,
                own,
                |clip, event| {
                    if heard {
                        tell(name.as_deref(), clip, event);
                    }
                },
            );
            self.runs[at].playing = Some(playing);
            if let Some(mut fade) = self.runs[at].fade.take() {
                fade.elapsed += seconds;
                if let Some(from) = &mut fade.from {
                    let mut left = Way::default();
                    let own = taken
                        .as_mut()
                        .map(|(rig, ways, _)| (*rig, &mut **ways, &mut left));
                    self.play_on(at, from, seconds * rate, clips, own, |_, _| ());
                    way = left.mix(way, (fade.elapsed / fade.seconds).min(1.0));
                }
                if fade.elapsed < fade.seconds {
                    self.runs[at].fade = Some(fade);
                }
            }
            if let Some((.., all)) = taken {
                **all = way;
            }
            let Some(next) = self.due(at).cloned() else {
                continue;
            };
            fired.extend(next.when.iter().filter_map(|condition| {
                let at = self.graph.parameter(&condition.parameter)?;
                (self.graph.parameters[at].kind == ParameterKind::Trigger).then_some(at)
            }));
            if let Some(to) = self.graph.layers[at].state(&next.to) {
                self.go(at, to, next.seconds, next.interrupt, clips);
            }
        }
        for trigger in fired {
            self.values[trigger] = 0.0;
        }
        changed
    }

    fn go(&mut self, layer: usize, state: usize, seconds: f32, interrupt: bool, clips: &Clips) {
        let next = self.begin(layer, state, clips);
        let run = &mut self.runs[layer];
        let was = run.fade.take();
        let from = run.playing.replace(next);
        if seconds <= 0.0 {
            return;
        }
        // One that is interrupted goes on from the pose there was.
        let from = from.filter(|_| was.is_none());
        if from.is_none() {
            run.left.copy_from(&run.pose);
        }
        run.fade = Some(Fade {
            from,
            elapsed: 0.0,
            seconds,
            interrupt,
        });
    }

    fn layer(&self, name: Option<&str>) -> Option<usize> {
        match name {
            None => Some(0),
            Some(name) => self.graph.layers.iter().position(|own| own.name == name),
        }
    }

    pub fn has_layer(&self, name: &str) -> bool {
        self.layer(Some(name)).is_some()
    }

    /// Go to a state by its name, as a script asked. False: there is none.
    /// The one it is in stays as it is, unless it is to begin again.
    pub fn play(
        &mut self,
        (layer, state): (Option<&str>, &str),
        seconds: f32,
        restart: bool,
        time: Option<f32>,
        clips: &Clips,
    ) -> bool {
        let Some(layer) = self.layer(layer) else {
            return false;
        };
        let Some(state) = self.graph.layers[layer].state(state) else {
            return false;
        };
        let now = self.runs[layer].playing.as_ref();
        if restart || now.is_none_or(|playing| playing.state != state) {
            self.go(
                layer,
                state,
                seconds.clamp(0.0, MAX_ANIMATION_FADE),
                true,
                clips,
            );
            let playing = self.runs[layer].playing.as_mut();
            if let (Some(playing), Some(time)) = (playing, time) {
                let part = time / playing.duration.max(1e-6);
                playing.clock.time = part.clamp(0.0, 1.0);
                playing.total = playing.clock.time;
            }
        }
        true
    }

    /// Set a parameter; false: there is none of that name.
    pub fn set(&mut self, name: &str, value: f32) -> bool {
        let at = self.graph.parameter(name);
        if let Some(at) = at {
            self.values[at] = value;
        }
        at.is_some()
    }

    pub fn get(&self, name: &str) -> Option<(ParameterKind, f32)> {
        let at = self.graph.parameter(name)?;
        Some((self.graph.parameters[at].kind, self.values[at]))
    }

    pub fn parameters(&self) -> Vec<String> {
        let all = self.graph.parameters.iter();
        all.map(|parameter| parameter.name.clone()).collect()
    }

    pub fn states(&self) -> Vec<String> {
        let all = self.graph.layers.iter().flat_map(|layer| &layer.states);
        all.map(|state| state.name.clone()).collect()
    }

    /// The first layer but the lowest that has a state.
    pub fn layer_of(&self, state: &str) -> Option<&str> {
        let mut layers = self.graph.layers.iter();
        if layers.next()?.state(state).is_some() {
            return None;
        }
        let layer = layers.find(|layer| layer.state(state).is_some())?;
        Some(&layer.name)
    }

    pub fn set_weight(&mut self, layer: &str, weight: f32) {
        if let Some(at) = self.layer(Some(layer)).filter(|at| *at > 0) {
            self.runs[at].weight = weight;
        }
    }

    pub fn weight(&self, layer: &str) -> Option<f32> {
        Some(self.runs[self.layer(Some(layer))?].weight)
    }

    pub fn now(&self, layer: Option<&str>) -> Option<Now<'_>> {
        let at = self.layer(layer)?;
        let run = &self.runs[at];
        let playing = run.playing.as_ref()?;
        Some(Now {
            state: &self.graph.layers[at].states[playing.state].name,
            clip: self.main(at, playing),
            time: playing.clock.time * playing.duration,
            duration: playing.duration,
            playing: playing.clock.playing,
            fading: run.fade.is_some(),
        })
    }

    pub fn view(&self) -> MachineView {
        let layers = self.runs.iter().zip(&self.graph.layers);
        let layers = layers.map(|(run, own)| {
            let name = |playing: &Playing| own.states[playing.state].name.clone();
            let fade = run.fade.as_ref();
            MachineLayerView {
                state: run.playing.as_ref().map(name),
                from: fade.and_then(|fade| fade.from.as_ref()).map(name),
                share: fade.map_or(1.0, |fade| fade.elapsed / fade.seconds),
                phase: run.playing.as_ref().map_or(0.0, |own| own.clock.time),
            }
        });
        MachineView {
            values: self.values.clone(),
            layers: layers.collect(),
        }
    }

    /// The pose of a state at a part of its pass.
    fn pose(
        &self,
        layer: usize,
        (playing, part): (&Playing, f32),
        (rig, clips, ways): (&Rig, &Clips, Option<&Ways>),
        (pose, one): (&mut Pose, &mut Pose),
    ) {
        let own = self.clips[layer][playing.state].iter();
        let mut all = 0.0;
        for (clip, share) in own.zip(&playing.shares).filter(|(_, share)| **share > 0.0) {
            let bound = clip.map(|clip| &*clips[clip]);
            let time = bound.map_or(0.0, |clip| clip.duration() * part);
            all += share;
            let first = all == *share;
            let to = if first { &mut *pose } else { &mut *one };
            to.evaluate(rig, bound, time);
            if let (Some(ways), Some(clip)) = (ways, clip) {
                ways.hold(rig, *clip, to);
            }
            if !first {
                pose.blend(rig, one, share / all);
            }
        }
        if all == 0.0 {
            pose.evaluate(rig, None, 0.0);
        }
    }

    /// The pose of all layers together, into `out`.
    pub fn evaluate(&mut self, rig: &Rig, clips: &Clips, ways: Option<&Ways>, out: &mut Pose) {
        out.evaluate(rig, None, 0.0);
        let mut runs = std::mem::take(&mut self.runs);
        for (at, run) in runs.iter_mut().enumerate() {
            let ways = ways.filter(|_| at == 0);
            let share = self.evaluate_run(at, run, (rig, clips, ways));
            let amount = share * run.weight;
            if at == 0 {
                if run.playing.is_some() {
                    out.copy_from(&run.pose);
                }
            } else if amount > 0.0 {
                if self.graph.layers[at].additive {
                    out.add(rig, &run.pose, &run.begin, &run.moves, amount);
                } else {
                    out.overlay(rig, &run.pose, &run.moves, amount);
                }
            }
        }
        self.runs = runs;
    }

    /// Whether a state has clips. One without does nothing on its layer: what
    /// is below shows.
    fn acts(&self, layer: usize, playing: &Playing) -> bool {
        layer == 0 || self.clips[layer][playing.state].iter().any(Option::is_some)
    }

    /// Work the pose of a layer out; how much of it there is to see.
    fn evaluate_run(&self, at: usize, run: &mut Run, of: (&Rig, &Clips, Option<&Ways>)) -> f32 {
        let (rig, clips, _) = of;
        let Some(playing) = &run.playing else {
            return 0.0;
        };
        let additive = self.graph.layers[at].additive;
        let acts = self.acts(at, playing);
        if acts {
            let part = playing.clock.time;
            self.pose(at, (playing, part), of, (&mut run.pose, &mut run.one));
            if additive {
                self.pose(at, (playing, 0.0), of, (&mut run.begin, &mut run.one));
            }
        }
        let leaving = run.fade.as_ref().and_then(|fade| fade.from.as_ref());
        // Frozen on the way, it moves what it moved.
        if run.fade.is_none() || leaving.is_some() {
            run.moves.fill(false);
        }
        for playing in [Some(playing), leaving].into_iter().flatten() {
            for clip in self.clips[at][playing.state].iter().flatten() {
                for (moves, drives) in run.moves.iter_mut().zip(clips[*clip].drives()) {
                    *moves |= drives;
                }
            }
        }
        for (moves, mask) in run.moves.iter_mut().zip(&run.mask) {
            *moves &= mask;
        }
        let Some(fade) = &run.fade else {
            return if acts { 1.0 } else { 0.0 };
        };
        let left = 1.0 - fade.elapsed / fade.seconds;
        if let Some(leaving) = leaving {
            if !self.acts(at, leaving) {
                return if acts { 1.0 - left } else { 0.0 };
            }
            if additive {
                let begins = (&mut run.left, &mut run.one);
                self.pose(at, (leaving, 0.0), of, begins);
                if acts {
                    run.begin.blend(rig, &run.left, left);
                } else {
                    run.begin.copy_from(&run.left);
                }
            }
            let part = leaving.clock.time;
            self.pose(at, (leaving, part), of, (&mut run.left, &mut run.one));
        }
        if acts {
            run.pose.blend(rig, &run.left, left);
            1.0
        } else {
            run.pose.copy_from(&run.left);
            left
        }
    }

    /// The clips each layer plays: where they are and the share of each, the
    /// bones of the layer, and how much of it counts.
    pub fn parts(&self, clips: &Clips) -> Vec<Parts<'_>> {
        let runs = self.runs.iter().enumerate();
        runs.filter_map(|(at, run)| {
            let playing = run.playing.as_ref()?;
            let fade = run.fade.as_ref();
            let from = fade.and_then(|fade| fade.from.as_ref());
            let left = match (fade, from) {
                (Some(fade), Some(_)) => 1.0 - fade.elapsed / fade.seconds,
                _ => 0.0,
            };
            let mut parts = Vec::new();
            let both = [(Some(playing), 1.0 - left), (from, left)];
            for (playing, share) in both {
                let Some(playing) = playing else {
                    continue;
                };
                let own = self.clips[at][playing.state].iter().zip(&playing.shares);
                parts.extend(own.filter_map(|(clip, part)| {
                    let clip = (*clip)?;
                    let time = clips[clip].duration() * playing.clock.time;
                    Some((clip, time, part * share))
                }));
            }
            let mask = (at > 0).then_some(run.mask.as_slice());
            Some((parts, mask, run.weight))
        })
        .collect()
    }

    /// Whether a clip that plays has keys for a node of the rig.
    pub fn drives(&self, rig: usize) -> bool {
        self.runs.iter().any(|run| run.moves[rig])
    }
}
