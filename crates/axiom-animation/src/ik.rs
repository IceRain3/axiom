//! Hands and feet that reach for a place over whatever a clip does, and a
//! head that looks at one.
use crate::avatar::Avatar;
use crate::edit;
use crate::model::{Pose, Rig};
use glam::{Mat4, Quat, Vec3};

/// How far a head turns from where the chest looks (radians).
const FAR: f32 = 1.4;
/// What a neck takes of the turn.
const NECK: f32 = 0.4;

/// A part of a body that reaches or looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    LeftHand,
    RightHand,
    LeftFoot,
    RightFoot,
    Head,
}

impl Part {
    pub const NAMES: [(&'static str, Self); 5] = [
        ("left_hand", Self::LeftHand),
        ("right_hand", Self::RightHand),
        ("left_foot", Self::LeftFoot),
        ("right_foot", Self::RightFoot),
        ("head", Self::Head),
    ];

    pub fn named(name: &str) -> Option<Self> {
        let mut all = Self::NAMES.iter();
        all.find(|(own, _)| *own == name).map(|(_, part)| *part)
    }
}

/// The bones of a rig that take part, by its avatar or their names.
#[derive(Debug, Clone, Default)]
pub struct Body {
    /// Upper bone, lower bone and end of each arm and leg.
    limbs: Vec<(Part, [usize; 3])>,
    head: Option<usize>,
    neck: Option<usize>,
    /// The way the head looks, in its own space.
    look: Vec3,
    /// The way the body looks in rest, and what carries the head.
    front: Vec3,
    /// The same from the root of the rig.
    ahead: Vec3,
    chest: usize,
}

/// Where a part is to be, from the root of the rig.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    At(Vec3),
    /// At another node of the rig, wherever that is in the pose.
    Node(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reach {
    pub part: Part,
    pub place: Place,
    /// How the end is turned; None: as the clip has it.
    pub turn: Option<Quat>,
    /// 0 to 1.
    pub weight: f32,
}

fn rotation(matrix: Mat4) -> Quat {
    matrix.to_scale_rotation_translation().1
}

impl Body {
    pub fn of(rig: &Rig, avatar: Option<&Avatar>) -> Self {
        let named;
        let parts = match avatar {
            Some(avatar) => &avatar.parts,
            None => {
                named = Avatar::of(edit::skeleton(rig));
                &named.parts
            }
        };
        let of = |part: &str| rig.find_loose(parts.get(part)?);
        let under = |node: usize, of: usize| {
            let up = |node: &usize| rig.nodes()[*node].parent;
            std::iter::successors(up(&node), up).any(|node| node == of)
        };
        let mut body = Self::default();
        for (part, side, limb) in [
            (Part::LeftHand, "L", ["upper_arm", "lower_arm", "hand"]),
            (Part::LeftFoot, "L", ["upper_leg", "lower_leg", "foot"]),
            (Part::RightHand, "R", ["upper_arm", "lower_arm", "hand"]),
            (Part::RightFoot, "R", ["upper_leg", "lower_leg", "foot"]),
        ] {
            let [upper, lower, end] = limb.map(|name| of(&format!("{side}.{name}")));
            if let (Some(upper), Some(lower), Some(end)) = (upper, lower, end) {
                if under(lower, upper) && under(end, lower) {
                    body.limbs.push((part, [upper, lower, end]));
                }
            }
        }
        // From the right to the left, and up: forwards is across both.
        let mut rest = Pose::new(rig);
        rest.evaluate(rig, None, 0.0);
        let place = |node: usize| rest.matrices()[node].w_axis.truncate();
        let sides = ["upper_leg", "upper_arm"].into_iter();
        let across = sides.filter_map(|name| {
            let (left, right) = (of(&format!("L.{name}"))?, of(&format!("R.{name}"))?);
            let across = (place(left) - place(right)).cross(Vec3::Y);
            across.try_normalize()
        });
        body.front = across.into_iter().next().unwrap_or(Vec3::Z);
        body.ahead = body.front;
        body.head = of("head");
        if let Some(head) = body.head {
            body.neck = of("neck").filter(|neck| under(head, *neck));
            body.chest = rig.nodes()[body.neck.unwrap_or(head)].parent.unwrap_or(0);
            body.look = rotation(rest.matrices()[head]).inverse() * body.front;
            body.front = rotation(rest.matrices()[body.chest]).inverse() * body.front;
        }
        body
    }

    pub fn limbs(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.limbs.iter().map(|(_, limb)| *limb)
    }

    pub fn has(&self, part: Part) -> bool {
        match part {
            Part::Head => self.head.is_some(),
            limb => self.limbs.iter().any(|(own, _)| *own == limb),
        }
    }

    /// Bring a part to its place in a pose.
    pub fn reach(&self, rig: &Rig, pose: &mut Pose, reach: &Reach) {
        let weight = reach.weight.clamp(0.0, 1.0);
        let goal = match reach.place {
            Place::At(place) => place,
            Place::Node(node) => pose.matrices()[node].w_axis.truncate(),
        };
        if weight <= 0.0 || !goal.is_finite() {
            return;
        }
        if reach.part == Part::Head {
            self.look_at(rig, pose, goal, weight);
            return;
        }
        let mut limbs = self.limbs.iter();
        let Some((_, limb)) = limbs.find(|(own, _)| *own == reach.part) else {
            return;
        };
        let now = pose.matrices()[limb[2]];
        let (scale, turn, place) = now.to_scale_rotation_translation();
        let wanted = reach.turn.map_or(turn, |wanted| turn.slerp(wanted, weight));
        let goal = Mat4::from_scale_rotation_translation(
            scale,
            wanted.normalize(),
            place.lerp(goal, weight),
        );
        // Knees go forwards, elbows back and down.
        let pole = match reach.part {
            Part::LeftFoot | Part::RightFoot => self.ahead,
            _ => Vec3::NEG_Y - self.ahead,
        };
        if let Some(turns) = edit::reach_by(rig, pose, *limb, goal, pole) {
            for (node, turn) in limb.iter().zip(turns) {
                pose.turn(*node, turn);
            }
            pose.place(rig);
        }
    }

    fn look_at(&self, rig: &Rig, pose: &mut Pose, goal: Vec3, weight: f32) {
        let Some(head) = self.head else {
            return;
        };
        let at = pose.matrices()[head].w_axis.truncate();
        let Some(way) = (goal - at).try_normalize() else {
            return;
        };
        // No farther around than a neck lets it.
        let front = rotation(pose.matrices()[self.chest]) * self.front;
        let away = Quat::from_rotation_arc(front, way);
        let angle = away.to_axis_angle().1;
        let way = if angle > FAR {
            Quat::IDENTITY.slerp(away, FAR / angle) * front
        } else {
            way
        };
        let both = [(self.neck, NECK), (Some(head), 1.0)];
        for (node, share) in both {
            let Some(node) = node else {
                continue;
            };
            let look = rotation(pose.matrices()[head]) * self.look;
            let turn = Quat::from_rotation_arc(look, way);
            let turn = Quat::IDENTITY.slerp(turn, share * weight);
            let parent = rig.nodes()[node].parent.unwrap_or(0);
            let above = rotation(pose.matrices()[parent]);
            let now = rotation(pose.matrices()[node]);
            pose.turn(node, above.inverse() * turn * now);
            pose.place(rig);
        }
    }
}
