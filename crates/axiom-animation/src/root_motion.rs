//! The way a clip takes its character: taken out of the pose, so that the
//! object can be moved by it (Unity's root motion). It is what the topmost
//! bone that travels does over the ground, forwards, sideways and around the
//! vertical; heights and leaning stay in the pose.
use crate::model::{BoundClip, Pose, Rig};
use glam::{Mat4, Quat, Vec3};

/// A movement over the ground, in the space of the object.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Way {
    pub shift: Vec3,
    /// Radians around Y, after the shift.
    pub turn: f32,
}

impl Way {
    pub fn is_none(&self) -> bool {
        self.shift.length_squared() < 1e-14 && self.turn.abs() < 1e-7
    }

    /// This one, and then another.
    pub fn then(self, next: Self) -> Self {
        Self {
            shift: self.shift + Quat::from_rotation_y(self.turn) * next.shift,
            turn: self.turn + next.turn,
        }
    }

    pub fn mix(self, other: Self, share: f32) -> Self {
        Self {
            shift: self.shift.lerp(other.shift, share),
            turn: self.turn + (other.turn - self.turn) * share,
        }
    }

    fn matrix(self) -> Mat4 {
        Mat4::from_rotation_translation(Quat::from_rotation_y(self.turn), self.shift)
    }
}

/// Bones sway while a character stands or runs: less than this over the
/// ground (m) is no way.
const SWAY: f32 = 0.05;
/// The same for turns that lead back (radians), and for those that do not.
const SWAY_TURN: f32 = 0.8;
const TURN: f32 = 0.09;
/// Places of a clip that are looked at to find out.
const LOOKS: usize = 24;

/// What a clip has to give.
#[derive(Debug, Clone)]
pub struct RootMotion {
    node: usize,
    start: Mat4,
    shifts: bool,
    turns: bool,
}

fn heading(turn: Quat) -> f32 {
    let angle = 2.0 * turn.y.atan2(turn.w);
    wrapped(angle)
}

fn wrapped(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

fn rotation(matrix: Mat4) -> Quat {
    matrix.to_scale_rotation_translation().1
}

impl RootMotion {
    /// None: the clip stays where it is.
    pub fn of(rig: &Rig, clip: &BoundClip) -> Option<Self> {
        let mut pose = Pose::new(rig);
        let mut looks: Vec<Vec<Mat4>> = Vec::with_capacity(LOOKS + 1);
        for look in 0..=LOOKS {
            let time = clip.duration() * look as f32 / LOOKS as f32;
            pose.evaluate(rig, Some(clip), time);
            looks.push(pose.matrices().to_vec());
        }
        // Parents come first: the first bone that travels takes the others.
        (1..rig.len())
            .filter(|node| clip.drives()[*node])
            .find_map(|node| {
                let start = looks[0][node];
                let away = |matrix: &Mat4| {
                    let way = (matrix.w_axis - start.w_axis).truncate();
                    Vec3::new(way.x, 0.0, way.z).length()
                };
                let turned = |matrix: &Mat4| heading(rotation(*matrix) * rotation(start).inverse());
                let far = looks.iter().map(|look| away(&look[node]));
                let shifts = far.fold(0.0, f32::max) > SWAY;
                // Only a bone that carries the body turns it: the head may look
                // around.
                let carries = clip.places().get(node).copied().unwrap_or(false);
                let around = looks.iter().map(|look| turned(&look[node]).abs());
                let turns = carries
                    && (around.fold(0.0, f32::max) > SWAY_TURN
                        || turned(&looks[LOOKS][node]).abs() > TURN);
                (shifts || turns).then_some(Self {
                    node,
                    start,
                    shifts,
                    turns,
                })
            })
    }

    /// Where the character is in a pose of the clip, seen from its start.
    fn at(&self, pose: &Pose) -> Way {
        let now = pose.matrices()[self.node];
        let way = (now.w_axis - self.start.w_axis).truncate();
        Way {
            shift: if self.shifts {
                Vec3::new(way.x, 0.0, way.z)
            } else {
                Vec3::ZERO
            },
            turn: if self.turns {
                heading(rotation(now) * rotation(self.start).inverse())
            } else {
                0.0
            },
        }
    }

    /// The movement around the place the bone starts at, as one of the
    /// object.
    fn seen(&self, way: Way) -> Mat4 {
        let place = self.start.w_axis.truncate() * Vec3::new(1.0, 0.0, 1.0);
        Mat4::from_translation(place) * way.matrix() * Mat4::from_translation(-place)
    }

    /// The way from one time of the clip to another.
    pub fn way(
        &self,
        rig: &Rig,
        clip: &BoundClip,
        [from, to]: [f32; 2],
        scratch: &mut Pose,
    ) -> Way {
        scratch.evaluate(rig, Some(clip), from);
        let from = self.at(scratch);
        scratch.evaluate(rig, Some(clip), to);
        let to = self.at(scratch);
        let step = self.seen(from).inverse() * self.seen(to);
        Way {
            shift: step.w_axis.truncate(),
            turn: wrapped(to.turn - from.turn),
        }
    }

    /// Leave a pose of the clip where the clip began.
    pub fn hold(&self, rig: &Rig, pose: &mut Pose) {
        let back = self.seen(self.at(pose)).inverse();
        let now = back * pose.matrices()[self.node];
        pose.put(rig, self.node, now);
    }
}
