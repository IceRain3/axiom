//! Character Controller movement: a capsule moved by a displacement that
//! collides and slides along everything else, climbs steps up to a height,
//! cannot walk up slopes steeper than a limit and reports where it touched.
//! It does not push other bodies; they see it as a static capsule.
use crate::index::Bounds;
use crate::shapes::{self, Shapes};
use crate::{Body3d, BODY_COMPONENT};
use axiom_core::{Error, Result};
use axiom_runtime::World;
use glam::Vec3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveSettings {
    /// Steepest walkable slope, degrees.
    pub slope_limit: f32,
    /// Highest step climbed without jumping, metres.
    pub step_offset: f32,
    /// Contact offset kept between the capsule and other colliders.
    pub skin_width: f32,
    /// Shorter moves are ignored.
    pub min_move_distance: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MoveResult {
    pub position: [f32; 3],
    /// Standing on a walkable surface after the move.
    pub grounded: bool,
    /// Touched something at the sides / above.
    pub sides: bool,
    pub above: bool,
    /// Entities touched during the move (sorted, unique).
    pub hits: Vec<u32>,
}

struct Mover<'a> {
    capsule: Body3d,
    others: Vec<(u32, Body3d)>,
    shapes: &'a Shapes,
    settings: MoveSettings,
    walkable: f32,
    /// Coming down from a step: step edges carry the capsule.
    stepping: bool,
    result: MoveResult,
}

impl Mover<'_> {
    fn at(&self, position: Vec3) -> Body3d {
        Body3d {
            position: position.to_array(),
            ..self.capsule
        }
    }

    /// Push the capsule out of everything it overlaps (a few passes).
    fn depenetrate(&mut self, mut position: Vec3, record: bool) -> Vec3 {
        for _ in 0..4 {
            let mut moved = false;
            for index in 0..self.others.len() {
                let (id, other) = self.others[index];
                let capsule = self.at(position);
                let Some(contact) =
                    shapes::contact(&other, &capsule, self.shapes, self.settings.skin_width)
                else {
                    continue;
                };
                let depth = contact.depth + self.settings.skin_width;
                if depth <= 1e-5 {
                    continue;
                }
                let n = contact.normal;
                let push = if n.y >= self.walkable || (self.stepping && n.y > 0.2) {
                    if record {
                        self.result.grounded = true;
                    }
                    // Straight up on walkable ground: no sliding downhill.
                    Vec3::Y * (depth / n.y.max(0.2)).min(depth * 2.0)
                } else if n.y < -0.3 {
                    if record {
                        self.result.above = true;
                    }
                    n * depth
                } else {
                    if record {
                        self.result.sides = true;
                    }
                    // Walls and too-steep slopes push sideways only.
                    let flat = Vec3::new(n.x, 0.0, n.z);
                    let length = flat.length();
                    if length < 1e-4 {
                        n * depth
                    } else {
                        flat / length * depth / length.max(0.3)
                    }
                };
                position += push;
                moved = true;
                if record {
                    self.result.hits.push(id);
                }
            }
            if !moved {
                break;
            }
        }
        position
    }

    fn slide(&mut self, start: Vec3, displacement: Vec3, record: bool) -> Vec3 {
        let radius = self.capsule.half_extents[0];
        let steps = ((displacement.length() / (radius * 0.5)).ceil() as usize).clamp(1, 64);
        let step = displacement / steps as f32;
        let mut position = start;
        for _ in 0..steps {
            position = self.depenetrate(position + step, record);
        }
        position
    }

    fn touches_ground(&self, position: Vec3) -> bool {
        let probe = self.at(position - Vec3::Y * (self.settings.skin_width * 2.0 + 0.01));
        self.others.iter().any(|(_, other)| {
            shapes::contact(other, &probe, self.shapes, self.settings.skin_width * 2.0).is_some_and(
                |contact| {
                    contact.normal.y >= self.walkable || (self.stepping && contact.normal.y > 0.2)
                },
            )
        })
    }
}

/// Move the capsule body of `own` by `displacement`; returns where it ends.
/// The body is not changed: the caller writes the position back.
pub fn move_capsule(
    world: &World,
    own: u32,
    displacement: Vec3,
    settings: MoveSettings,
) -> Result<MoveResult> {
    move_capsule_past(world, own, displacement, settings, &|_| false)
}

/// The bodies near a capsule that stand in its way, in the order of the
/// component: the pushes depend on it. `passes` are not in it: the
/// character's own parts.
fn in_the_way(
    world: &World,
    own: u32,
    capsule: &Body3d,
    reach: Vec3,
    passes: &dyn Fn(u32) -> bool,
) -> Result<Vec<(u32, Body3d)>> {
    let start = Vec3::from_array(capsule.position);
    let owners = crate::parts::Owners::of(world.components());
    crate::index::with(world, |index, bodies| {
        let mut near = Vec::new();
        index.near(&Bounds::around(start, reach).grown(1e-3), &mut near);
        near.into_iter()
            .map(|at| (bodies.ids()[at], bodies.values()[at]))
            .filter(|(id, body)| {
                owners.owner(*id) != own
                    && !body.trigger
                    && body.collision.allows(capsule.collision)
                    && {
                        let delta = (Vec3::from_array(body.position) - start).abs();
                        let extent = crate::geometry::world_extents(body);
                        (delta - extent).cmple(reach).all()
                    }
                    && !passes(*id)
            })
            .collect()
    })
}

/// Whether a capsule in the place of that of `own` touches nothing that it
/// could not be moved out of by a hair.
pub fn capsule_fits(
    world: &World,
    own: u32,
    capsule: &Body3d,
    passes: &dyn Fn(u32) -> bool,
) -> Result<bool> {
    const HAIR: f32 = 0.02;
    let shapes = Shapes::from_components(world.components());
    let reach = crate::geometry::world_extents(capsule) + Vec3::splat(0.1);
    let others = in_the_way(world, own, capsule, reach, passes)?;
    Ok(!others.iter().any(|(_, other)| {
        shapes::contact(other, capsule, &shapes, 0.0).is_some_and(|contact| contact.depth > HAIR)
    }))
}

/// Like [`move_capsule`], through the bodies `passes` accepts.
pub fn move_capsule_past(
    world: &World,
    own: u32,
    displacement: Vec3,
    settings: MoveSettings,
    passes: &dyn Fn(u32) -> bool,
) -> Result<MoveResult> {
    if !displacement.is_finite() || displacement.length() > 1000.0 {
        return Err(Error("invalid character movement".into()));
    }
    let capsule = *world
        .components()
        .column::<Body3d>(BODY_COMPONENT)?
        .get(own)
        .ok_or_else(|| Error("the character has no capsule".into()))?;
    let start = Vec3::from_array(capsule.position);
    let shapes = Shapes::from_components(world.components());
    let reach = crate::geometry::world_extents(&capsule)
        + Vec3::splat(displacement.length() + settings.step_offset + settings.skin_width + 0.1);
    let others = in_the_way(world, own, &capsule, reach, passes)?;
    let mut mover = Mover {
        capsule,
        others,
        shapes: &shapes,
        settings,
        walkable: settings.slope_limit.clamp(0.0, 89.0).to_radians().cos(),
        stepping: false,
        result: MoveResult::default(),
    };
    if displacement.length() < settings.min_move_distance {
        mover.result.position = start.to_array();
        mover.result.grounded = mover.touches_ground(start);
        return Ok(mover.result);
    }
    let mut end = mover.slide(start, displacement, true);
    // Blocked sideways while walking: try stepping up and over.
    let flat = Vec3::new(displacement.x, 0.0, displacement.z);
    let made = Vec3::new(end.x - start.x, 0.0, end.z - start.z);
    if settings.step_offset > 0.0
        && mover.result.sides
        && flat.length() > 1e-4
        && made.dot(flat) < flat.length_squared() * 0.6
    {
        let saved = mover.result.clone();
        let lifted = mover.slide(start, Vec3::Y * settings.step_offset, false);
        let across = mover.slide(lifted, flat, false);
        mover.stepping = true;
        let down = mover.slide(
            across,
            Vec3::new(0.0, displacement.y.min(0.0), 0.0) - Vec3::Y * settings.step_offset,
            false,
        );
        let progress = Vec3::new(down.x - start.x, 0.0, down.z - start.z);
        let landed = mover.touches_ground(down);
        mover.stepping = false;
        if progress.dot(flat) > made.dot(flat) + 1e-3 && landed && down.y >= end.y - 1e-3 {
            end = down;
            mover.result = saved;
            mover.result.grounded = true;
        } else {
            mover.result = saved;
        }
    }
    if !mover.result.grounded && displacement.y <= 0.0 {
        mover.result.grounded = mover.touches_ground(end);
    }
    mover.result.position = end.to_array();
    mover.result.hits.sort_unstable();
    mover.result.hits.dedup();
    Ok(mover.result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColliderShape;

    fn world() -> (World, u32) {
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        let mut add = |body: Body3d| {
            let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
            world.insert_component(id, BODY_COMPONENT, body).unwrap();
            id
        };
        add(Body3d::fixed([0.0, -0.5, 0.0], [20.0, 0.5, 20.0]));
        // A 0.25 m step and a 1 m wall.
        add(Body3d::fixed([3.0, 0.125, 0.0], [1.0, 0.125, 5.0]));
        add(Body3d::fixed([0.0, 0.5, 4.0], [5.0, 0.5, 0.2]));
        let mut capsule = Body3d::fixed([0.0, 1.0, 0.0], [0.4, 1.0, 0.4]);
        capsule.shape = ColliderShape::Capsule;
        let own = add(capsule);
        (world, own)
    }

    fn settings() -> MoveSettings {
        MoveSettings {
            slope_limit: 45.0,
            step_offset: 0.3,
            skin_width: 0.02,
            min_move_distance: 0.001,
        }
    }

    fn walk(world: &mut World, own: u32, step: Vec3, ticks: usize) -> MoveResult {
        let mut last = MoveResult::default();
        for _ in 0..ticks {
            last = move_capsule(world, own, step, settings()).unwrap();
            let column = world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT)
                .unwrap();
            column.get_mut(own).unwrap().position = last.position;
        }
        last
    }

    #[test]
    fn walks_on_ground_climbs_steps_and_stops_at_walls() {
        let (mut world, own) = world();
        let result = walk(&mut world, own, Vec3::new(0.0, -0.1, 0.0), 3);
        assert!(result.grounded);
        assert!(
            (result.position[1] - 1.0).abs() < 0.05,
            "{:?}",
            result.position
        );
        // Onto the 0.25 m step.
        let result = walk(&mut world, own, Vec3::new(0.1, -0.1, 0.0), 40);
        assert!(result.position[0] > 3.0, "{:?}", result.position);
        assert!(
            (result.position[1] - 1.25).abs() < 0.06,
            "{:?}",
            result.position
        );
        // Back off the step and into the 1 m wall: stopped by it.
        let result = walk(&mut world, own, Vec3::new(-0.1, -0.1, 0.0), 40);
        assert!(result.position[0] < 0.0);
        let result = walk(&mut world, own, Vec3::new(0.0, -0.1, 0.1), 60);
        assert!(result.sides || result.position[2] < 3.8, "{result:?}");
        assert!(result.position[2] < 3.8 - 0.35, "{:?}", result.position);
        assert!(
            (result.position[1] - 1.0).abs() < 0.06,
            "{:?}",
            result.position
        );
    }
}
