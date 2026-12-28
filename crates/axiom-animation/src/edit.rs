//! Editing of model clips: keys of a bone at a time, a change of a whole
//! clip that leaves its movement as it is, and limbs that reach for a place.
//! Pure functions on [`ModelClip`]; who calls them checks the clip with
//! [`ModelClip::validate`] and keeps what is to be undone.
use crate::model::{
    BoundClip, Channel, ModelClip, Pose, Property, RestBone, Rig, Value, ValueChannel,
};
use crate::Interpolation;
use glam::{Mat4, Quat, Vec3};

/// Keys closer than this are one, in seconds.
pub const SAME_TIME: f32 = 1e-3;

fn same(a: f32, b: f32) -> bool {
    (a - b).abs() < SAME_TIME
}

/// Another value for a bone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Translation(Vec3),
    Rotation(Quat),
    Scale(Vec3),
}

impl Change {
    pub fn property(&self) -> Property {
        match self {
            Self::Translation(_) => Property::Translation,
            Self::Rotation(_) => Property::Rotation,
            Self::Scale(_) => Property::Scale,
        }
    }

    fn value(&self) -> [f32; 4] {
        match self {
            Self::Translation(value) | Self::Scale(value) => value.extend(0.0).to_array(),
            Self::Rotation(value) => value.normalize().to_array(),
        }
    }
}

/// The channel of `path`, made with one key when there is none.
fn channel<'a>(clip: &'a mut ModelClip, path: &str, first: &Change, time: f32) -> &'a mut Channel {
    let property = first.property();
    let mut channels = clip.channels.iter();
    let known = channels.position(|own| own.path == path && own.property == property);
    let index = known.unwrap_or_else(|| {
        clip.channels.push(Channel {
            path: path.to_owned(),
            property,
            interpolation: Interpolation::default(),
            times: vec![time],
            values: vec![first.value()],
        });
        clip.channels.len() - 1
    });
    &mut clip.channels[index]
}

/// A list of keys: of a bone or of a value of an object.
struct Keys<'a> {
    path: &'a str,
    times: &'a mut Vec<f32>,
    values: &'a mut Vec<[f32; 4]>,
}

impl Keys<'_> {
    fn put(&mut self, time: f32, value: [f32; 4]) {
        if let Some(at) = self.times.iter().position(|key| same(*key, time)) {
            self.values[at] = value;
            return;
        }
        let at = self.times.partition_point(|key| *key < time);
        self.times.insert(at, time);
        self.values.insert(at, value);
    }

    /// Take the chosen keys out.
    fn take(&mut self, keys: &[Key<'_>]) -> Vec<(f32, [f32; 4])> {
        let all = self.times.iter().copied().zip(self.values.iter().copied());
        let chosen = |time: f32| {
            let mut keys = keys.iter();
            keys.any(|(path, key)| *path == self.path && same(*key, time))
        };
        let (taken, stays): (Vec<_>, Vec<_>) = all.partition(|(time, _)| chosen(*time));
        if !taken.is_empty() {
            (*self.times, *self.values) = stays.into_iter().unzip();
        }
        taken
    }
}

fn keys_of(clip: &mut ModelClip) -> impl Iterator<Item = Keys<'_>> {
    let bones = clip.channels.iter_mut().map(|own| Keys {
        path: &own.path,
        times: &mut own.times,
        values: &mut own.values,
    });
    let values = clip.values.iter_mut().map(|own| Keys {
        path: &own.path,
        times: &mut own.times,
        values: &mut own.values,
    });
    bones.chain(values)
}

fn put(channel: &mut Channel, time: f32, value: [f32; 4]) {
    let keys = &mut Keys {
        path: &channel.path,
        times: &mut channel.times,
        values: &mut channel.values,
    };
    keys.put(time, value);
}

/// A key of something else of an object: a colour, a lamp, a shape.
pub fn set_value(clip: &mut ModelClip, path: &str, property: &Value, time: f32, value: [f32; 4]) {
    let time = time.max(0.0);
    clip.duration = clip.duration.max(time);
    let mut values = clip.values.iter();
    let known = values.position(|own| own.path == path && own.property == *property);
    let at = known.unwrap_or_else(|| {
        clip.values.push(ValueChannel {
            path: path.to_owned(),
            property: property.clone(),
            interpolation: Interpolation::default(),
            times: Vec::new(),
            values: Vec::new(),
        });
        clip.values.len() - 1
    });
    let own = &mut clip.values[at];
    let keys = &mut Keys {
        path: &own.path,
        times: &mut own.times,
        values: &mut own.values,
    };
    keys.put(time, value);
}

/// Take away the key of a value at a time, or all of them. Whether there
/// was one.
pub fn delete_value(clip: &mut ModelClip, path: &str, property: &Value, at: Option<f32>) -> bool {
    let mut gone = false;
    clip.values.retain_mut(|own| {
        if own.path != path || own.property != *property {
            return true;
        }
        let Some(at) = at else {
            gone = true;
            return false;
        };
        if let Some(key) = own.times.iter().position(|time| same(*time, at)) {
            own.times.remove(key);
            own.values.remove(key);
            gone = true;
        }
        !own.times.is_empty()
    });
    gone
}

/// A key of the bone `path` at `time`; a clip that ends before gets longer.
pub fn set_key(clip: &mut ModelClip, path: &str, time: f32, change: &Change) {
    let time = time.max(0.0);
    clip.duration = clip.duration.max(time);
    put(channel(clip, path, change, time), time, change.value());
}

/// Add the way from one value to another to every key of a bone: what it does
/// from key to key stays the same. A bone the clip does not move gets one key
/// with `to`.
pub fn shift(clip: &mut ModelClip, path: &str, from: &Change, to: &Change) {
    let property = to.property();
    let mut channels = clip.channels.iter_mut();
    let known = channels.find(|own| own.path == path && own.property == property);
    let Some(channel) = known else {
        channel(clip, path, to, 0.0);
        return;
    };
    for value in &mut channel.values {
        *value = match (from, to) {
            (Change::Translation(from), Change::Translation(to)) => (Vec3::from_slice(value)
                + (*to - *from))
                .extend(0.0)
                .to_array(),
            (Change::Rotation(from), Change::Rotation(to)) => {
                // In the space of the bone: a hand turned on its arm is
                // turned the same however the arm goes.
                let turn = from.inverse() * *to;
                (Quat::from_array(*value) * turn).normalize().to_array()
            }
            (Change::Scale(from), Change::Scale(to)) => {
                let flat = from.abs().cmplt(Vec3::splat(1e-6));
                let grown = Vec3::select(flat, Vec3::ONE, *to / *from);
                (Vec3::from_slice(value) * grown).extend(0.0).to_array()
            }
            _ => *value,
        };
    }
}

/// A key as people see it: everything a bone does at one time.
pub type Key<'a> = (&'a str, f32);

/// Take keys away; a bone without any is not moved by the clip any more.
/// Returns how many values went.
pub fn delete_keys(clip: &mut ModelClip, keys: &[Key<'_>]) -> usize {
    let gone = keys_of(clip).map(|mut own| own.take(keys).len()).sum();
    clip.channels.retain(|channel| !channel.times.is_empty());
    clip.values.retain(|channel| !channel.times.is_empty());
    gone
}

/// Copy keys `by` seconds on, over what is there.
pub fn copy_keys(clip: &mut ModelClip, keys: &[Key<'_>], by: f32) -> usize {
    place_keys(clip, keys, by, true)
}

/// Move keys `by` seconds; they take the place of keys that are there. None
/// goes before the start: they move less then, together.
pub fn move_keys(clip: &mut ModelClip, keys: &[Key<'_>], by: f32) -> usize {
    let first = keys.iter().map(|(_, time)| *time).fold(f32::MAX, f32::min);
    place_keys(clip, keys, by.max(-first), false)
}

fn place_keys(clip: &mut ModelClip, keys: &[Key<'_>], by: f32, stay: bool) -> usize {
    let mut placed = 0;
    let mut last = clip.duration;
    for mut own in keys_of(clip) {
        let taken = own.take(keys);
        if stay {
            taken
                .iter()
                .for_each(|(time, value)| own.put(*time, *value));
        }
        for (time, value) in taken {
            let time = (time + by).max(0.0);
            own.put(time, value);
            last = last.max(time);
            placed += 1;
        }
    }
    clip.duration = last;
    placed
}

/// Make a clip end at `seconds`; keys after that go, and the pose of the new
/// end stays where a movement is cut.
pub fn set_duration(clip: &mut ModelClip, seconds: f32) {
    for channel in &mut clip.channels {
        let keep = channel
            .times
            .partition_point(|time| *time <= seconds + SAME_TIME * 0.5);
        if keep < channel.times.len() {
            let end = crate::model::sample(channel, seconds);
            channel.times.truncate(keep);
            channel.values.truncate(keep);
            put(channel, seconds, end);
        }
    }
    for own in &mut clip.values {
        let keep = own
            .times
            .partition_point(|time| *time <= seconds + SAME_TIME * 0.5);
        if keep < own.times.len() {
            let end = own.at(seconds);
            own.times.truncate(keep);
            own.values.truncate(keep);
            let keys = &mut Keys {
                path: &own.path,
                times: &mut own.times,
                values: &mut own.values,
            };
            keys.put(seconds, end);
        }
    }
    clip.events
        .retain(|event| event.time <= seconds + SAME_TIME * 0.5);
    clip.events
        .iter_mut()
        .for_each(|event| event.time = event.time.min(seconds));
    clip.duration = seconds;
}

/// Every time a clip has a key at.
pub fn key_times(clip: &ModelClip) -> Vec<f32> {
    let channels = clip.channels.iter();
    let mut times: Vec<f32> = channels
        .flat_map(|channel| &channel.times)
        .chain(clip.values.iter().flat_map(|own| &own.times))
        .copied()
        .collect();
    times.sort_by(f32::total_cmp);
    times.dedup_by(|a, b| same(*a, *b));
    times
}

/// How two bones turn so that their end comes to `goal`, as far as they
/// reach: the turns of the upper and of the lower one in the space the places
/// are in. The joint between them stays on its side; that of a straight limb
/// goes towards `pole`.
pub fn bend([upper, joint, end]: [Vec3; 3], goal: Vec3, pole: Vec3) -> Option<[Quat; 2]> {
    let line = (goal - upper).try_normalize()?;
    let (first, second) = (upper.distance(joint), joint.distance(end));
    if first < 1e-6 || second < 1e-6 || !goal.is_finite() {
        return None;
    }
    let most = (first + second) * 0.9999;
    let least = ((first - second).abs() * 1.0001).min(most);
    let reach = upper.distance(goal).clamp(least, most);
    let goal = upper + line * reach;
    let swing = match (end - upper).try_normalize() {
        Some(now) => Quat::from_rotation_arc(now, line),
        None => Quat::IDENTITY,
    };
    let side = swing * (joint - upper);
    let across = |way: Vec3| way - line * way.dot(line);
    // What is left of a straight limb is only rounding.
    let least = if pole == Vec3::ZERO { 1e-5 } else { 1e-3 };
    let straight = across(side).length() < first * least;
    let side = if straight { across(pole) } else { across(side) };
    let side = Some(side).filter(|side| side.length() > 1e-6);
    let side = side.map_or_else(|| line.any_orthonormal_vector(), Vec3::normalize);
    let along = (first * first + reach * reach - second * second) / (2.0 * reach);
    let out = (first * first - along * along).max(0.0).sqrt();
    let bent = upper + line * along + side * out;
    let turn = |from: Vec3, to: Vec3| {
        Quat::from_rotation_arc(from.normalize_or(line), to.normalize_or(line))
    };
    let above = turn(joint - upper, bent - upper);
    let below = turn(above * (end - joint), goal - bent) * above;
    Some([above, below])
}

/// Local rotations of `limb` (upper bone, lower bone and end, each under the
/// one before) that bring the end to `goal`, a matrix from the root of the
/// rig, and turn it like that.
pub fn reach(rig: &Rig, pose: &Pose, limb: [usize; 3], goal: Mat4) -> Option<[Quat; 3]> {
    reach_by(rig, pose, limb, goal, Vec3::ZERO)
}

/// [`reach`], with a way for the joint of a straight limb to go.
pub fn reach_by(
    rig: &Rig,
    pose: &Pose,
    limb: [usize; 3],
    goal: Mat4,
    pole: Vec3,
) -> Option<[Quat; 3]> {
    let matrices = pose.matrices();
    let place = |bone: usize| matrices[bone].w_axis.truncate();
    let turned = |bone: usize| matrices[bone].to_scale_rotation_translation().1;
    let above = |bone: usize| turned(rig.nodes()[bone].parent.unwrap_or(0));
    let [upper, lower, end] = limb;
    let (_, look, to) = goal.to_scale_rotation_translation();
    let [first, second] = bend(limb.map(place), to, pole)?;
    let turns = [
        above(upper).inverse() * first * turned(upper),
        (first * above(lower)).inverse() * second * turned(lower),
        (second * above(end)).inverse() * look,
    ];
    let turns = turns.map(|turn| turn.normalize());
    turns.iter().all(|turn| turn.is_finite()).then_some(turns)
}

/// What an end of a limb is held at: a matrix from the root of the rig.
pub enum Anchor {
    /// With a node of the rig, wherever the clip has that.
    Node {
        node: usize,
        offset: Mat4,
    },
    Fixed(Mat4),
}

impl Anchor {
    pub fn place(&self, pose: &Pose) -> Mat4 {
        match self {
            Self::Node { node, offset } => pose.matrices()[*node] * *offset,
            Self::Fixed(place) => *place,
        }
    }
}

/// The turns that hold the end of a limb at its anchor at each of `times`,
/// for the three bones of the limb.
pub fn hold(
    rig: &Rig,
    clip: &BoundClip,
    limb: [usize; 3],
    anchor: &Anchor,
    times: &[f32],
) -> Vec<(f32, [Quat; 3])> {
    let mut pose = Pose::new(rig);
    let mut out = Vec::with_capacity(times.len());
    for time in times {
        pose.evaluate(rig, Some(clip), *time);
        let goal = anchor.place(&pose);
        if let Some(turns) = reach(rig, &pose, limb, goal) {
            out.push((*time, turns));
        }
    }
    out
}

/// The bones of a rig as they stand in the scene, for a new clip.
pub fn skeleton(rig: &Rig) -> Vec<RestBone> {
    let nodes = rig.nodes().iter().enumerate().skip(1);
    nodes
        .map(|(index, node)| RestBone {
            path: rig.path(index),
            // The root is not among them.
            parent: node.parent.filter(|parent| *parent > 0).map(|at| at - 1),
            translation: node.translation.to_array(),
            rotation: node.rotation.to_array(),
            scale: node.scale.to_array(),
        })
        .collect()
}

/// A clip of another skeleton as it plays on `rig`, with keys of its own at
/// `rate` a second.
pub fn bake(rig: &Rig, clip: &BoundClip, rate: f32) -> ModelClip {
    let duration = clip.duration();
    let steps = (duration * rate).ceil().max(1.0) as usize;
    let mut baked = ModelClip {
        version: crate::model::MODEL_CLIP_VERSION,
        name: clip.name().to_owned(),
        duration,
        looping: clip.clip().looping,
        values: clip.clip().values.clone(),
        events: clip.clip().events.clone(),
        channels: Vec::new(),
        skeleton: skeleton(rig),
        avatar: None,
    };
    let driven: Vec<usize> = (1..rig.len()).filter(|node| clip.drives()[*node]).collect();
    let mut pose = Pose::new(rig);
    let mut tracks = vec![(Vec::new(), Vec::new()); driven.len()];
    let mut times = Vec::new();
    for step in 0..=steps {
        let time = duration * step as f32 / steps as f32;
        if times.last().is_some_and(|last| time <= *last) {
            break;
        }
        pose.evaluate(rig, Some(clip), time);
        times.push(time);
        for (node, (places, turns)) in driven.iter().zip(&mut tracks) {
            let local = pose.local(*node).unwrap_or(Mat4::IDENTITY);
            let (_, turn, place) = local.to_scale_rotation_translation();
            places.push(place.extend(0.0).to_array());
            turns.push(turn.normalize().to_array());
        }
    }
    for (node, (places, turns)) in driven.into_iter().zip(tracks) {
        let mut add = |property: Property, values: Vec<[f32; 4]>, rest: [f32; 4]| {
            let far = |value: &[f32; 4]| value.iter().zip(&rest).any(|(a, b)| (a - b).abs() > 1e-5);
            if values.iter().any(far) || property == Property::Rotation {
                baked.channels.push(Channel {
                    path: rig.path(node),
                    property,
                    interpolation: Interpolation::default(),
                    times: times.clone(),
                    values,
                });
            }
        };
        let rest = rig.nodes()[node].translation.extend(0.0).to_array();
        add(Property::Translation, places, rest);
        add(Property::Rotation, turns, [0.0; 4]);
    }
    baked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RigNode;
    use std::sync::Arc;

    /// An arm: shoulder, elbow, hand with a weapon in it and its magazine.
    fn rig() -> Rig {
        let node = |name: &str, parent, place: [f32; 3]| RigNode {
            name: name.into(),
            parent,
            translation: Vec3::from(place),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        Rig::new(vec![
            node("Man", None, [0.0; 3]),
            node("Upper", Some(0), [0.2, 1.4, 0.0]),
            node("Lower", Some(1), [0.3, 0.0, 0.05]),
            node("Hand", Some(2), [0.25, 0.0, -0.05]),
            node("Gun", Some(3), [0.1, 0.0, 0.0]),
            node("Magazine", Some(4), [0.0, -0.1, 0.0]),
        ])
        .unwrap()
    }

    fn turn(angle: f32) -> Quat {
        Quat::from_euler(glam::EulerRot::XYZ, angle, angle * 0.5, -angle)
    }

    fn clip() -> ModelClip {
        let times = vec![0.0, 0.25, 0.5, 1.0];
        let spin = |path: &str, by: f32| Channel {
            path: path.into(),
            property: Property::Rotation,
            interpolation: Interpolation::Linear,
            values: times
                .iter()
                .map(|time| turn(time * by).to_array())
                .collect(),
            times: times.clone(),
        };
        ModelClip {
            version: 1,
            name: "Reload".into(),
            duration: 1.0,
            channels: vec![
                spin("Upper", 0.4),
                spin("Upper/Lower/Hand", 1.1),
                Channel {
                    path: "Upper/Lower/Hand/Gun/Magazine".into(),
                    property: Property::Translation,
                    interpolation: Interpolation::Linear,
                    times: times.clone(),
                    values: times.iter().map(|t| [0.0, -0.1 - t, *t, 0.0]).collect(),
                },
            ],
            skeleton: Vec::new(),
            avatar: None,
            ..Default::default()
        }
    }

    const HAND: &str = "Upper/Lower/Hand";
    const MAGAZINE: &str = "Upper/Lower/Hand/Gun/Magazine";

    /// The way from key to key is the same after the whole clip is shifted.
    #[test]
    fn a_shifted_clip_moves_as_before() {
        let before = clip();
        let mut after = before.clone();
        let from = turn(0.25 * 1.1);
        let to = from * Quat::from_rotation_y(0.7);
        shift(
            &mut after,
            HAND,
            &Change::Rotation(from),
            &Change::Rotation(to),
        );
        let [from, to] = [Vec3::ZERO, Vec3::new(0.05, 0.1, 0.0)].map(Change::Translation);
        shift(&mut after, MAGAZINE, &from, &to);
        after.validate().unwrap();
        let (a, b) = (&before.channels, &after.channels);
        assert_eq!(a[0], b[0], "others stay");
        for (key, (old, new)) in a[1].values.iter().zip(&b[1].values).enumerate() {
            let wanted = Quat::from_array(*old) * Quat::from_rotation_y(0.7);
            assert!(wanted.dot(Quat::from_array(*new)).abs() > 0.99999);
            if key > 0 {
                let way = |values: &[[f32; 4]]| {
                    let [one, two] = [key - 1, key].map(|at| Quat::from_array(values[at]));
                    two * one.inverse()
                };
                assert!(way(&a[1].values).dot(way(&b[1].values)).abs() > 0.99999);
                let step = |values: &[[f32; 4]]| {
                    Vec3::from_slice(&values[key]) - Vec3::from_slice(&values[key - 1])
                };
                assert!(step(&a[2].values).distance(step(&b[2].values)) < 1e-5);
            }
        }
        assert_eq!(a[1].times, b[1].times);
        // A bone that the clip did not move stands as it was put.
        let [from, to] = [Vec3::ZERO, Vec3::X].map(Change::Translation);
        shift(&mut after, "Upper/Lower", &from, &to);
        let made = after.channels.last().unwrap();
        assert_eq!(
            (made.times.len(), made.values[0]),
            (1, [1.0, 0.0, 0.0, 0.0])
        );
        // Sizes grow by the same share.
        let [from, to] = [Vec3::splat(2.0), Vec3::splat(3.0)].map(Change::Scale);
        set_key(&mut after, HAND, 0.0, &Change::Scale(Vec3::ONE));
        shift(&mut after, HAND, &from, &to);
        assert_eq!(after.channels.last().unwrap().values[0][0], 1.5);
    }

    #[test]
    fn keys_are_set_moved_copied_and_deleted() {
        let mut clip = clip();
        let times = |clip: &ModelClip, at: usize| clip.channels[at].times.clone();
        let rotation = Change::Rotation(turn(2.0));
        set_key(&mut clip, HAND, 0.75, &rotation);
        set_key(&mut clip, HAND, 0.7504, &rotation);
        assert_eq!(times(&clip, 1), [0.0, 0.25, 0.5, 0.75, 1.0]);
        // Longer by a key after the end.
        set_key(&mut clip, HAND, 1.5, &rotation);
        assert_eq!(clip.duration, 1.5);
        // Only the chosen bone, over what is there.
        assert_eq!(move_keys(&mut clip, &[(HAND, 0.25)], 0.25), 1);
        assert_eq!(times(&clip, 1), [0.0, 0.5, 0.75, 1.0, 1.5]);
        let moved = Quat::from_array(clip.channels[1].values[1]);
        assert!(moved.dot(turn(0.25 * 1.1)).abs() > 0.99999);
        assert_eq!(times(&clip, 0), [0.0, 0.25, 0.5, 1.0]);
        // Two keys keep their distance at the start.
        move_keys(&mut clip, &[("Upper", 0.25), ("Upper", 0.5)], -9.0);
        assert_eq!(times(&clip, 0), [0.0, 0.25, 1.0]);
        assert_eq!(copy_keys(&mut clip, &[(MAGAZINE, 0.5)], 1.5), 1);
        assert_eq!((times(&clip, 2).last(), clip.duration), (Some(&2.0), 2.0));
        assert_eq!(delete_keys(&mut clip, &[(MAGAZINE, 0.5), (HAND, 0.1)]), 1);
        assert_eq!(times(&clip, 2), [0.0, 0.25, 1.0, 2.0]);
        clip.validate().unwrap();
        // Cut in the middle of a movement: its end is where it was then.
        set_duration(&mut clip, 0.5);
        assert_eq!(times(&clip, 2), [0.0, 0.25, 0.5]);
        assert!((clip.channels[2].values[2][2] - 0.5).abs() < 1e-5);
        clip.validate().unwrap();
        let all: Vec<Key<'_>> = [0.0, 0.25, 0.5].map(|time| (MAGAZINE, time)).into();
        delete_keys(&mut clip, &all);
        assert_eq!(clip.channels.len(), 2);
        assert_eq!(key_times(&clip), [0.0, 0.25, 0.5]);
    }

    #[test]
    fn a_hand_reaches_and_is_held() {
        let rig = rig();
        let bound = BoundClip::bind(clip(), &rig).unwrap();
        let mut pose = Pose::new(&rig);
        pose.evaluate(&rig, Some(&bound), 0.5);
        let goal = Mat4::from_rotation_translation(turn(0.9), Vec3::new(0.4, 1.2, 0.3));
        let turns = reach(&rig, &pose, [1, 2, 3], goal).unwrap();
        let mut edited = clip();
        for (path, turn) in ["Upper", "Upper/Lower", HAND].into_iter().zip(turns) {
            set_key(&mut edited, path, 0.5, &Change::Rotation(turn));
        }
        let edited = BoundClip::bind(edited, &rig).unwrap();
        pose.evaluate(&rig, Some(&edited), 0.5);
        assert!(
            pose.matrices()[3].abs_diff_eq(goal, 1e-3),
            "{}",
            pose.matrices()[3]
        );
        // Too far: the arm is straight towards it and not longer.
        let far = Mat4::from_translation(Vec3::new(9.0, 1.4, 0.0));
        let turns = reach(&rig, &pose, [1, 2, 3], far).unwrap();
        assert!(turns.iter().all(|turn| turn.is_finite()));
        // Held to a place by every key, and to a thing that moves.
        for anchor in [
            Anchor::Fixed(goal),
            Anchor::Node {
                node: 0,
                offset: goal,
            },
        ] {
            let mut held = clip();
            let times = key_times(&held);
            let turns = hold(&rig, &bound, [1, 2, 3], &anchor, &times);
            assert_eq!(turns.len(), 4);
            for (time, turns) in turns {
                for (path, turn) in ["Upper", "Upper/Lower", HAND].into_iter().zip(turns) {
                    set_key(&mut held, path, time, &Change::Rotation(turn));
                }
            }
            let held = BoundClip::bind(held, &rig).unwrap();
            for time in times {
                pose.evaluate(&rig, Some(&held), time);
                assert!(pose.matrices()[3].abs_diff_eq(goal, 1e-3), "{time}");
            }
        }
    }

    #[test]
    fn a_baked_clip_plays_the_same() {
        let rig = rig();
        let bound = BoundClip::bind(Arc::new(clip()), &rig).unwrap();
        let baked = bake(&rig, &bound, 60.0);
        baked.validate().unwrap();
        assert_eq!(baked.skeleton.len(), 5);
        let baked = BoundClip::bind(baked, &rig).unwrap();
        let (mut a, mut b) = (Pose::new(&rig), Pose::new(&rig));
        for time in [0.0, 0.3, 0.77, 1.0] {
            a.evaluate(&rig, Some(&bound), time);
            b.evaluate(&rig, Some(&baked), time);
            for (a, b) in a.matrices().iter().zip(b.matrices()) {
                assert!(a.abs_diff_eq(*b, 2e-3), "{time}");
            }
        }
    }

    #[test]
    fn values_have_keys_like_bones() {
        let smile = Value::Shape("Smile".into());
        let mut clip = ModelClip {
            version: crate::model::MODEL_CLIP_VERSION,
            name: "Face".into(),
            duration: 1.0,
            ..Default::default()
        };
        let one = |value: f32| [value, 0.0, 0.0, 0.0];
        set_value(&mut clip, "Head", &smile, 0.0, one(0.0));
        set_value(&mut clip, "Head", &smile, 1.0, one(1.0));
        set_value(&mut clip, "", &Value::Active, 0.5, one(1.0));
        set_value(&mut clip, "", &Value::Active, 1.5, one(0.0));
        assert_eq!((clip.duration, clip.values.len()), (1.5, 2));
        assert_eq!(key_times(&clip), [0.0, 0.5, 1.0, 1.5]);
        assert_eq!(clip.values[0].at(0.25)[0], 0.25);
        // Being on goes from key to key at once.
        assert_eq!(clip.values[1].at(1.4)[0], 1.0);
        assert_eq!(copy_keys(&mut clip, &[("Head", 1.0)], -0.5), 1);
        assert_eq!(clip.values[0].at(0.5)[0], 1.0);
        assert_eq!(move_keys(&mut clip, &[("Head", 0.5)], 0.25), 1);
        assert_eq!(clip.values[0].times, [0.0, 0.75, 1.0]);
        set_duration(&mut clip, 0.375);
        assert_eq!(clip.values[0].at(0.375)[0], 0.5);
        assert_eq!(clip.values[1].times, [0.375]);
        clip.validate().unwrap();
        assert!(delete_value(&mut clip, "Head", &smile, Some(0.0)));
        assert!(!delete_value(&mut clip, "Head", &smile, Some(0.2)));
        assert!(delete_value(&mut clip, "Head", &smile, None));
        assert!(!clip.values.iter().any(|own| own.property == smile));
        let text = serde_json::to_string(&clip).unwrap();
        assert_eq!(serde_json::from_str::<ModelClip>(&text).unwrap(), clip);
    }
}
