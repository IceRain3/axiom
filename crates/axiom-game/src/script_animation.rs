//! What scripts do with Animators besides `play_animation(clip, seconds)`:
//! layers over the main clip, clips added while the game runs, speed.
use crate::animators::{
    AnimationAction, AnimatorLayer, Goal, Hold, Play, MAX_ANIMATION_SPEED, MAX_CLIP_BYTES,
};
use crate::jobs::Job;
use crate::script_host::{lock, want, Cell, Host};
use crate::script_math::{fail, number, rotation, vector, Outcome};
use axiom_animation::controller::ParameterKind;
use axiom_animation::ik::Part;
use axiom_animation::model::ModelClip;
use rhai::{Array, Dynamic, Engine, ImmutableString, Map, INT};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Clips read while the game runs.
#[derive(Default)]
pub(crate) struct ClipLoads {
    known: BTreeMap<String, Load>,
    /// What to play once a clip is there, by Animator and layer.
    plays: Vec<(u32, Play)>,
}

enum Load {
    Loading(Job<Arc<ModelClip>>, BTreeSet<u32>),
    Ready(Arc<ModelClip>),
    Broken,
}

impl ClipLoads {
    /// Another state of a clip, for those who get it later.
    pub fn replace(&mut self, path: &str, clip: &Arc<ModelClip>) {
        if let Some(load @ Load::Ready(_)) = self.known.get_mut(path) {
            *load = Load::Ready(clip.clone());
        }
    }

    pub fn settle(&self) {
        for load in self.known.values() {
            if let Load::Loading(job, _) = load {
                job.settle();
            }
        }
    }

    /// The files read for an Animator now.
    fn coming(&self, node: u32) -> impl Iterator<Item = &str> {
        self.known
            .iter()
            .filter_map(move |(path, load)| match load {
                Load::Loading(_, nodes) if nodes.contains(&node) => Some(path.as_str()),
                _ => None,
            })
    }

    fn awaited(&self, node: u32) -> bool {
        self.known
            .values()
            .any(|load| matches!(load, Load::Loading(_, nodes) if nodes.contains(&node)))
    }
}

impl Host {
    /// `ctx.add_animation("Weapons/Rifle/Reload.aanim")`: whether the
    /// Animator has the clip now; else it is read in the background.
    fn add_animation(&mut self, node: u32, path: &str) -> Outcome<bool> {
        let mut path = path.trim().to_owned();
        if !path.ends_with(".aanim") {
            path.push_str(".aanim");
        }
        if !crate::animators::valid_clip_path(&path) {
            return fail(format!(
                "add_animation: {path} is not a file of the project"
            ));
        }
        if !self.stage.animators.moves(node) {
            return fail("add_animation: the object has no Animator");
        }
        if self.stage.animators.has_clip(node, &path) {
            return Ok(true);
        }
        match self.clips.known.get_mut(&path) {
            Some(Load::Ready(clip)) => {
                let clip = clip.clone();
                self.take_clip(node, &path, clip)?;
                return Ok(true);
            }
            Some(Load::Loading(_, nodes)) => {
                nodes.insert(node);
                return Ok(false);
            }
            Some(Load::Broken) => return Ok(false),
            None => {}
        }
        let Some(supplier) = self.supplier.clone() else {
            return fail("add_animation: files cannot be read here");
        };
        let wanted = path.clone();
        let job = Job::start(move || supplier.clip(&wanted));
        let load = Load::Loading(job, BTreeSet::from([node]));
        self.clips.known.insert(path, load);
        Ok(false)
    }

    fn take_clip(&mut self, node: u32, path: &str, clip: Arc<ModelClip>) -> Outcome<()> {
        let bytes = self.stage.animators.clip_bytes(&clip);
        if bytes > MAX_CLIP_BYTES {
            return fail(format!(
                "{path} is not added: the clips of the game would take {} MiB of at most {}; use shorter clips or fewer of them",
                bytes.div_ceil(1 << 20),
                MAX_CLIP_BYTES >> 20
            ));
        }
        let added = self.stage.animators.add_clip(node, path, clip);
        added.or_else(|error| fail(error.0))
    }

    /// Between two ticks: give the Animators the clips that were read.
    pub fn finish_clips(&mut self) {
        let mut there = Vec::new();
        for (path, load) in &mut self.clips.known {
            let Load::Loading(job, nodes) = load else {
                continue;
            };
            let Some(result) = job.take() else {
                continue;
            };
            let nodes = std::mem::take(nodes);
            *load = match result {
                Ok(clip) => {
                    there.push((path.clone(), nodes, clip.clone()));
                    Load::Ready(clip)
                }
                Err(error) => {
                    self.log.push(None, &format!("add_animation: {}", error.0));
                    Load::Broken
                }
            };
        }
        if there.is_empty() {
            return;
        }
        for (path, nodes, clip) in there {
            for node in nodes {
                // An Animator may have gone in the meantime.
                if !self.stage.animators.moves(node) {
                    continue;
                }
                if let Err(error) = self.take_clip(node, &path, clip.clone()) {
                    self.log.push(None, &error.to_string());
                }
            }
        }
        for (node, play) in std::mem::take(&mut self.clips.plays) {
            let action = AnimationAction::With(play.clone());
            if self.animate(node, action) {
                continue;
            }
            if self.clips.awaited(node) {
                self.clips.plays.push((node, play));
            } else {
                // It was none of those that were read.
                self.unknown_clip(node, &play.clip);
            }
        }
    }

    /// `ctx.set_animation("speed", 2.0)`: a parameter of the controller.
    fn set_parameter(&mut self, node: u32, name: &str, value: &Dynamic) -> Outcome<()> {
        let Some((kind, _)) = self.stage.animators.parameter(node, name) else {
            return self.unknown_parameter(node, name);
        };
        let value = match kind {
            ParameterKind::Number => {
                let found = number(value).filter(|value| value.is_finite());
                want(name, "a number", value, found)?
            }
            ParameterKind::Integer => {
                let found = number(value).filter(|value| value.fract() == 0.0);
                want(name, "an integer", value, found)?
            }
            ParameterKind::Flag | ParameterKind::Trigger => f32::from(u8::from(flag(name, value)?)),
        };
        self.stage.animators.set_parameter(node, name, value);
        Ok(())
    }

    /// `ctx.set_ik("left_hand", #{ target: grip })`: where a part of the body
    /// is until that is changed; `()` lets it go.
    fn set_ik(&mut self, node: u32, name: &str, value: &Dynamic) -> Outcome<()> {
        let Some(part) = Part::named(name) else {
            let names = Part::NAMES.map(|(name, _)| name).join(", ");
            return fail(format!("set_ik knows {names}, not {name}"));
        };
        let hold = if value.is_unit() {
            None
        } else {
            Some(self.ik_goal(value)?)
        };
        let held = self.stage.animators.hold(node, part, hold);
        held.or_else(|error| fail(format!("set_ik: {}", error.0)))
    }

    fn ik_goal(&self, value: &Dynamic) -> Outcome<Hold> {
        let options = value.read_lock::<Map>();
        let options = want("set_ik", "a map or ()", value, options.as_deref().cloned())?;
        let (mut goal, mut turn, mut weight) = (None, None, 1.0);
        for (key, value) in &options {
            match key.as_str() {
                "position" => {
                    let place = vector(value).filter(|place| place.is_finite());
                    goal = Some(Goal::At(want("position", "vec3", value, place)?));
                }
                "target" => {
                    let id = want("target", "an object", value, value.as_int().ok())?;
                    goal = Some(Goal::Object(self.at(id).map(|at| self.node(at))?));
                }
                "rotation" => {
                    let found = rotation(value).filter(|turn| turn.is_finite());
                    turn = Some(want(
                        "rotation",
                        "angles vec3(x, y, z) or a quat",
                        value,
                        found,
                    )?);
                }
                "weight" => {
                    let found = number(value).filter(|weight| (0.0..=1.0).contains(weight));
                    weight = want("weight", "0..1", value, found)?;
                }
                other => {
                    return fail(format!(
                        "set_ik knows position, target, rotation and weight, not {other}"
                    ))
                }
            }
        }
        let goal = goal.map_or_else(|| fail("set_ik needs a position or a target"), Ok)?;
        Ok(Hold { goal, turn, weight })
    }

    /// Told once, like a clip there is none of.
    fn unknown_parameter(&mut self, node: u32, name: &str) -> Outcome<()> {
        let Some(names) = self.stage.animators.parameters(node) else {
            return fail(format!(
                "{name}: the object has no Animator with a controller"
            ));
        };
        if self.unknown_clips.insert((node, format!("={name}"))) {
            let alike = alike(name, names);
            let have = match alike.is_empty() {
                true => "it has none".to_owned(),
                false => format!("it has {}", alike.join(", ")),
            };
            let text = format!("the controller has no parameter {name}; {have}");
            self.log
                .push_as(crate::behaviors::LogKind::Warning, None, &text);
        }
        Ok(())
    }

    /// Tell once of the objects clips change and that are not there.
    pub(crate) fn tell_lost_values(&mut self) {
        for (node, path) in std::mem::take(&mut self.stage.lost_values) {
            let Some(&index) = self.stage.index.get(&node) else {
                continue;
            };
            // Prepared copies are nobody's business, and one of many
            // instances speaks for all.
            let name = self.stage.objects[index].name.clone();
            if self.stage.in_stock(index)
                || self.lost_values.len() >= 256
                || !self.lost_values.insert((name.clone(), path.clone()))
            {
                continue;
            }
            let text = format!(
                "a clip of {name} changes {path}, but there is no such object under it, or it lacks what the clip changes"
            );
            let kind = crate::behaviors::LogKind::Warning;
            self.log.push_as(kind, None, &text);
        }
    }

    /// Tell once that a clip may be on its way: it plays when it is there.
    fn still_read(&mut self, node: u32, clip: &str) {
        if self.awaited_clips.insert((node, clip.to_owned())) {
            let paths: Vec<&str> = self.clips.coming(node).collect();
            let text = format!(
                "play_animation: the Animator has no clip {clip} yet, {} is still being read; it plays as soon as it is there",
                paths.join(", ")
            );
            self.log
                .push_as(crate::behaviors::LogKind::Info, None, &text);
        }
    }

    /// Whether the clip plays now. One that is being read plays when it is
    /// there.
    pub(crate) fn play_with(&mut self, node: u32, play: Play) -> bool {
        self.clips
            .plays
            .retain(|(other, known)| *other != node || known.layer != play.layer);
        if self.animate(node, AnimationAction::With(play.clone())) {
            return true;
        }
        self.play_later(node, play);
        false
    }

    /// The Animator has no such clip: it plays once it is read, if it is one
    /// of those that are being read.
    pub(crate) fn play_later(&mut self, node: u32, play: Play) {
        if self.clips.awaited(node) {
            self.still_read(node, &play.clip);
            let same = |(other, known): &(u32, Play)| *other == node && known.layer == play.layer;
            self.clips.plays.retain(|own| !same(own));
            self.clips.plays.push((node, play));
        } else {
            self.unknown_clip(node, &play.clip);
        }
    }
}

/// Up to five of `names`, those most like `wanted` first.
pub(crate) fn alike(wanted: &str, mut names: Vec<String>) -> Vec<String> {
    let distance = |name: &str| {
        let (a, b) = (wanted.to_lowercase(), name.to_lowercase());
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        // How many letters are to be changed (Levenshtein).
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (at, left) in a.iter().enumerate() {
            let mut before = std::mem::replace(&mut row[0], at + 1);
            for (to, right) in b.iter().enumerate() {
                let change = before + usize::from(left != right);
                before = row[to + 1];
                row[to + 1] = change.min(before + 1).min(row[to] + 1);
            }
        }
        let part = !a.is_empty() && name.to_lowercase().contains(&wanted.to_lowercase());
        (!part, row[b.len()])
    };
    names.sort_by_cached_key(|name| distance(name));
    names.dedup();
    names.truncate(5);
    names
}

const PLAY: &str = "play_animation";

fn flag(key: &str, value: &Dynamic) -> Outcome<bool> {
    want(key, "true or false", value, value.as_bool().ok())
}

fn text(key: &str, value: &Dynamic) -> Outcome<String> {
    want(key, "a text", value, value.clone().into_string().ok())
}

pub(crate) fn seconds(key: &str, value: &Dynamic) -> Outcome<f32> {
    let most = crate::animators::MAX_ANIMATION_FADE;
    let found = number(value).filter(|time| (0.0..=most).contains(time));
    want(key, "a time of 0..10 seconds", value, found)
}

fn play(clip: &str, fade: &Dynamic, options: &Map) -> Outcome<Play> {
    let mut play = Play::new(clip.to_owned(), seconds(PLAY, fade)?);
    for (key, value) in options {
        match key.as_str() {
            "layer" => play.layer = Some(text("layer", value)?),
            "looping" => play.looping = Some(flag("looping", value)?),
            "restart" => play.restart = flag("restart", value)?,
            "hold" => play.hold = flag("hold", value)?,
            "speed" => play.speed = speed("speed", value)?,
            "time" => {
                let time = number(value).filter(|time| *time >= 0.0);
                play.time = Some(want("time", "seconds from the start", value, time)?);
            }
            other => {
                return fail(format!(
                "play_animation knows layer, speed, looping, time, restart and hold, not {other}"
            ))
            }
        }
    }
    Ok(play)
}

pub(crate) fn speed(key: &str, value: &Dynamic) -> Outcome<f32> {
    let found = number(value).filter(|speed| speed.abs() <= MAX_ANIMATION_SPEED);
    want(key, "a speed of -10..10", value, found)
}

fn change(layer: &mut AnimatorLayer, settings: &Map) -> Outcome<()> {
    for (key, value) in settings {
        match key.as_str() {
            "weight" => {
                let weight = number(value).filter(|weight| (0.0..=1.0).contains(weight));
                layer.weight = want("weight", "0..1", value, weight)?;
            }
            "additive" => layer.additive = flag("additive", value)?,
            "looping" => layer.looping = flag("looping", value)?,
            "bones" => {
                let names = value.read_lock::<Array>();
                let names = names.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                let one = std::slice::from_ref(value);
                let names = if value.is::<ImmutableString>() {
                    one
                } else {
                    names
                };
                let names = names.iter().map(|name| text("bones", name));
                layer.bones = names.collect::<Outcome<_>>()?;
            }
            other => {
                return fail(format!(
                    "a layer has bones, weight, additive and looping, not {other}"
                ))
            }
        }
    }
    Ok(())
}

pub(crate) fn register<T: crate::script_api::Target>(engine: &mut Engine, cell: &Cell) {
    let shared = cell.clone();
    engine.register_fn(
        PLAY,
        move |target: &mut T,
              clip: ImmutableString,
              fade: Dynamic,
              options: Map|
              -> Outcome<bool> {
            let play = play(&clip, &fade, &options)?;
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            if let Some(layer) = &play.layer {
                if host.stage.animators.layer_status(node, layer).is_none() {
                    return fail(format!(
                        "the Animator has no layer {layer}; make it with set_animation_layer"
                    ));
                }
            }
            Ok(host.play_with(node, play))
        },
    );
    for timed in [false, true] {
        let stop = |cell: &Cell, target: INT, layer: &str, fade: f32| -> Outcome<()> {
            let mut host = lock(cell);
            let node = host.at(target).map(|at| host.node(at))?;
            host.clips
                .plays
                .retain(|(other, play)| *other != node || play.layer.as_deref() != Some(layer));
            host.animate(node, AnimationAction::StopLayer(layer.to_owned(), fade));
            Ok(())
        };
        let shared = cell.clone();
        if timed {
            engine.register_fn(
                "stop_animation",
                move |target: &mut T, layer: ImmutableString, fade: Dynamic| -> Outcome<()> {
                    let fade = seconds("stop_animation", &fade)?;
                    stop(&shared, target.node(), &layer, fade)
                },
            );
        } else {
            engine.register_fn(
                "stop_animation",
                move |target: &mut T, layer: ImmutableString| -> Outcome<()> {
                    stop(&shared, target.node(), &layer, 0.0)
                },
            );
        }
    }
    let shared = cell.clone();
    engine.register_fn(
        "set_animation_layer",
        move |target: &mut T, name: ImmutableString, settings: Map| -> Outcome<()> {
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            let mut wrong = None;
            let made = host.stage.animators.set_layer(node, &name, |layer| {
                change(layer, &settings).map_err(|error| {
                    let text = error.to_string();
                    wrong = Some(error);
                    axiom_core::Error(text)
                })
            });
            if let Some(error) = wrong {
                return Err(error);
            }
            made.or_else(|error| fail(format!("set_animation_layer: {}", error.0)))?;
            host.stage.refresh_animated();
            Ok(())
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "animation_layer",
        move |target: &mut T, name: ImmutableString| -> Outcome<Dynamic> {
            let host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            let Some(layer) = host.stage.animators.layer_status(node, &name) else {
                return Ok(Dynamic::UNIT);
            };
            let clip = layer.clip.map_or(Dynamic::UNIT, Dynamic::from);
            let entries = [
                ("clip", clip),
                ("state", layer.state.map_or(Dynamic::UNIT, Dynamic::from)),
                ("time", Dynamic::from(layer.time)),
                ("duration", Dynamic::from(layer.duration)),
                ("playing", Dynamic::from(layer.playing)),
                ("weight", Dynamic::from(layer.weight)),
                ("share", Dynamic::from(layer.share)),
            ];
            let entries = entries.into_iter().map(|(key, value)| (key.into(), value));
            Ok(Dynamic::from(entries.collect::<Map>()))
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "set_animation",
        move |target: &mut T, name: ImmutableString, value: Dynamic| -> Outcome<()> {
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            host.set_parameter(node, &name, &value)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "set_shape",
        move |target: &mut T, name: ImmutableString, weight: Dynamic| -> Outcome<()> {
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            let weight = want("set_shape", "a number", &weight, number(&weight))?;
            if !weight.is_finite() || weight.abs() > 10.0 {
                return fail("set_shape: how much is from -10 to 10, 1 is the whole shape");
            }
            let look = host.stage.looks.entry(node).or_default();
            // What another model has is known once it is drawn.
            let other = look.model.is_some();
            let shapes = look.shapes.get_or_insert_with(Default::default);
            if shapes.put(&name, weight) {
                return Ok(());
            }
            if other {
                shapes.set.insert(name.to_string(), weight);
                return Ok(());
            }
            fail(format!("set_shape: {}", shapes.missing(&name)))
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "shape",
        move |target: &mut T, name: ImmutableString| -> Outcome<Dynamic> {
            let host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            let look = host.stage.looks.get(&node);
            let shapes = look.and_then(|look| look.shapes.as_ref());
            let set = shapes.and_then(|own| own.get(&name).or(own.set.get(&*name).copied()));
            Ok(set.map_or(Dynamic::UNIT, Dynamic::from))
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "animation_value",
        move |target: &mut T, name: ImmutableString| -> Outcome<Dynamic> {
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            let Some((kind, value)) = host.stage.animators.parameter(node, &name) else {
                host.unknown_parameter(node, &name)?;
                return Ok(Dynamic::UNIT);
            };
            Ok(match kind {
                ParameterKind::Number => Dynamic::from(value),
                ParameterKind::Integer => Dynamic::from(value as INT),
                ParameterKind::Flag | ParameterKind::Trigger => Dynamic::from(value != 0.0),
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "set_ik",
        move |target: &mut T, part: ImmutableString, hold: Dynamic| -> Outcome<()> {
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            host.set_ik(node, &part, &hold)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "add_animation",
        move |target: &mut T, path: ImmutableString| -> Outcome<bool> {
            let mut host = lock(&shared);
            let node = host.at(target.node()).map(|at| host.node(at))?;
            host.add_animation(node, &path)
        },
    );
}
