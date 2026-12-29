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
    /// How far below it the capsule finds the ground again when it walks
    /// off it, for one that stood on it; 0: it falls.
    pub snap: f32,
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
        // In long strides it would sink past the edge of a step.
        let stride = radius * if self.stepping { 0.15 } else { 0.5 };
        let steps = ((displacement.length() / stride).ceil() as usize).clamp(1, 64);
        let step = displacement / steps as f32;
        let mut position = start;
        for _ in 0..steps {
            position = self.depenetrate(position + step, record);
        }
        position
    }

    /// Whether nothing is in the way of the capsule there but the ground.
    fn free(&self, position: Vec3) -> bool {
        let capsule = self.at(position);
        !self.others.iter().any(|(_, other)| {
            shapes::contact(other, &capsule, self.shapes, 0.0)
                .is_some_and(|contact| contact.depth > 1e-3 && contact.normal.y < self.walkable)
        })
    }

    /// A round capsule that grazes the corner of something loses way while it
    /// is pushed aside. Where the way ahead is free beside it the capsule goes
    /// on as fast as it came.
    fn round_corner(&mut self, start: Vec3, end: Vec3, flat: Vec3) -> Vec3 {
        let wanted = flat.length();
        let ahead = flat / wanted;
        let radius = self.capsule.half_extents[0];
        let mut end = end;
        for _ in 0..3 {
            let made = Vec3::new(end.x - start.x, 0.0, end.z - start.z);
            let lost = wanted - made.length();
            let aside = made - ahead * made.dot(ahead);
            if lost < wanted * 1e-3 || made.dot(ahead) <= 0.0 || aside.length() < wanted * 1e-3 {
                break;
            }
            // Half a radius to the side it is pushed to, and past the corner.
            let beside = start + aside.normalize() * (radius * 0.5) + Vec3::Y * (end.y - start.y);
            let past = [0.5, 1.0, 1.5].map(|times| beside + ahead * (radius * times));
            if !past.into_iter().all(|place| self.free(place)) {
                break;
            }
            let next = self.slide(end, made.normalize() * lost, true);
            let farther = (next - start).dot(ahead) > made.dot(ahead) + 1e-5;
            if !farther {
                break;
            }
            end = next;
        }
        end
    }

    fn touches_ground(&self, position: Vec3) -> bool {
        let reach = self.settings.skin_width * 2.0;
        let probe = self.at(position - Vec3::Y * (reach + 0.01));
        self.others.iter().any(|(_, other)| {
            shapes::contact(other, &probe, self.shapes, reach)
                .is_some_and(|contact| contact.normal.y >= self.walkable)
        })
    }

    /// Whether the capsule, taken over what was in its way, came to stand on
    /// a step: on ground it could walk on, or on the edge of such ground, no
    /// higher over its feet at `start` than a step may be.
    fn stands_on_step(&self, start: Vec3, position: Vec3) -> bool {
        const NEAR: f32 = 0.03;
        // The skin is under its feet, wherever it stands.
        let feet = start.y - self.capsule.half_extents[1] - self.settings.skin_width;
        let highest = feet + self.settings.step_offset + 0.015;
        // What carries it is what it meets first on its way down, by a hair:
        // it is pushed up a little too far, and the floor may be near below.
        let reach = self.settings.skin_width + 0.002;
        for down in 0..16 {
            let capsule = self.at(position - Vec3::Y * (down as f32 * 0.005));
            let mut carried = false;
            for (_, other) in &self.others {
                let contact = shapes::contact(other, &capsule, self.shapes, reach);
                let Some(contact) = contact.filter(|contact| contact.normal.y > 0.2) else {
                    continue;
                };
                carried = true;
                let (normal, touched) = (contact.normal, contact.point);
                if touched.y > highest {
                    continue;
                }
                if normal.y >= self.walkable {
                    return true;
                }
                // The round end hangs on an edge, or lies on a steep slope:
                // what is just behind that place tells.
                let away = Vec3::new(-normal.x, 0.0, -normal.z).normalize_or_zero();
                let above = touched + away * NEAR + Vec3::Y * NEAR * 4.0;
                let below = glam::DVec3::NEG_Y;
                let behind = crate::queries::cast_at(
                    self.shapes,
                    other,
                    above.as_dvec3(),
                    below,
                    NEAR * 8.0,
                    0.0,
                );
                if behind.is_some_and(|(_, normal)| normal.y as f32 >= self.walkable) {
                    return true;
                }
            }
            if carried {
                return false;
            }
        }
        false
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
        + Vec3::splat(
            displacement.length()
                + settings.step_offset
                + settings.skin_width
                + capsule.half_extents[0] * 2.0
                + 0.1,
        )
        + Vec3::Y * settings.snap;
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
        let landed = mover.stands_on_step(start, down);
        mover.stepping = false;
        if progress.dot(flat) > made.dot(flat) + 1e-3 && landed && down.y >= end.y - 1e-3 {
            end = down;
            mover.result = saved;
            mover.result.grounded = true;
        } else {
            mover.result = saved;
        }
    }
    if mover.result.sides && flat.length() > 1e-4 {
        end = mover.round_corner(start, end, flat);
    }
    if !mover.result.grounded && displacement.y <= 0.0 {
        mover.result.grounded = mover.touches_ground(end);
        if !mover.result.grounded && settings.snap > 0.0 {
            // It walked off a slope or a step: down to the ground, if that
            // is near.
            let sides = mover.result.sides;
            let down = mover.slide(end, Vec3::NEG_Y * settings.snap, false);
            if mover.touches_ground(down) {
                end = down;
                mover.result.grounded = true;
            }
            mover.result.sides = sides;
        }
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
            snap: 0.0,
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

    fn put(world: &mut World, body: Body3d) {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
    }

    fn capsule(world: &mut World, at: [f32; 3], radius: f32, half: f32) -> u32 {
        let mut capsule = Body3d::fixed(at, [radius, half, radius]);
        capsule.shape = ColliderShape::Capsule;
        let id = world.spawn("own".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, capsule).unwrap();
        id
    }

    fn go(world: &mut World, own: u32, step: Vec3, settings: MoveSettings) -> (Vec3, MoveResult) {
        let place = |world: &World| {
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
            Vec3::from_array(bodies.get(own).unwrap().position)
        };
        let before = place(world);
        let result = move_capsule(world, own, step, settings).unwrap();
        let bodies = world.components_mut();
        let bodies = bodies.column_mut::<Body3d>(BODY_COMPONENT).unwrap();
        bodies.get_mut(own).unwrap().position = result.position;
        (place(world) - before, result)
    }

    /// Down slopes of all kinds without leaving them, and off a ledge that
    /// is higher than the snap.
    #[test]
    fn it_stays_on_the_ground_when_it_walks_down() {
        for degrees in [10.0f32, 17.0, 30.0, 40.0] {
            for snap in [0.0, 0.3] {
                let mut world = World::default();
                crate::initialize(&mut world).unwrap();
                let turn = glam::Quat::from_rotation_z(-degrees.to_radians());
                let mut slope = Body3d::fixed([0.0, 0.0, 0.0], [40.0, 0.5, 5.0]);
                slope.angular = Some(crate::AngularMotion {
                    orientation: turn.to_array(),
                    velocity: [0.0; 3],
                });
                put(&mut world, slope);
                let top = turn * Vec3::new(-20.0, 0.5, 0.0) + Vec3::Y * 1.2;
                let own = capsule(&mut world, top.to_array(), 0.35, 0.9);
                let settings = MoveSettings { snap, ..settings() };
                let still = MoveSettings {
                    snap: 0.0,
                    ..settings
                };
                (0..60).for_each(|_| drop(go(&mut world, own, Vec3::NEG_Y * 0.03, still)));
                let step = Vec3::new(4.8, -1.0, 0.0) / 60.0;
                let mut off = 0;
                for _ in 0..239 {
                    let (moved, result) = go(&mut world, own, step, settings);
                    off += usize::from(!result.grounded);
                    assert!((moved.x - step.x).abs() < 1e-3, "{degrees}: {moved}");
                }
                if snap > 0.0 {
                    assert_eq!(off, 0, "{degrees} degrees");
                } else {
                    assert!(degrees < 15.0 || off > 100, "{degrees} degrees: {off}");
                }
                // A jump leaves the ground.
                let (up, result) = go(&mut world, own, Vec3::Y * 0.1, settings);
                assert!(up.y > 0.05 && !result.grounded);
            }
        }
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        put(&mut world, Body3d::fixed([0.0, 1.5, 0.0], [1.0, 0.5, 5.0]));
        put(&mut world, Body3d::fixed([0.0, 0.0, 0.0], [9.0, 0.5, 5.0]));
        let own = capsule(&mut world, [0.0, 2.92, 0.0], 0.35, 0.9);
        let settings = MoveSettings {
            snap: 0.5,
            ..settings()
        };
        let falls = (0..30).any(|_| {
            !go(&mut world, own, Vec3::new(0.08, -0.01, 0.0), settings)
                .1
                .grounded
        });
        assert!(falls, "a metre is more than the snap");
    }

    /// Up a ramp of a box for 200 ticks at 4 m/s: how high it came.
    fn climb(degrees: f32, step_offset: f32, falls: bool) -> f32 {
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        put(
            &mut world,
            Body3d::fixed([0.0, -0.5, 0.0], [50.0, 0.5, 50.0]),
        );
        let turn = glam::Quat::from_rotation_z(degrees.to_radians());
        // The lower edge of its top is in the ground at x = 1.
        let middle = Vec3::X - turn * Vec3::new(-10.0, 0.5, 0.0);
        let mut ramp = Body3d::fixed(middle.to_array(), [10.0, 0.5, 5.0]);
        ramp.angular = Some(crate::AngularMotion {
            orientation: turn.to_array(),
            velocity: [0.0; 3],
        });
        put(&mut world, ramp);
        let own = capsule(&mut world, [0.0, 0.98, 0.0], 0.35, 0.9);
        let settings = MoveSettings {
            step_offset,
            snap: 0.3,
            skin_width: 0.08,
            ..settings()
        };
        // As `simple_move` falls, and `move` along the ground.
        let step = Vec3::new(4.0, if falls { -1.16 } else { 0.0 }, 0.0) / 60.0;
        let mut high = 0.0f32;
        for _ in 0..200 {
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
            high = high.max(bodies.get(own).unwrap().position[1] - 0.98);
            go(&mut world, own, step, settings);
        }
        high
    }

    #[test]
    fn slopes_over_the_limit_are_not_climbed_by_steps() {
        for falls in [false, true] {
            for step in [0.0, 0.3] {
                assert!(climb(30.0, step, falls) > 3.0, "30 degrees, {step}");
                assert!(climb(40.0, step, falls) > 3.5, "40 degrees, {step}");
                for degrees in [47.0, 55.0, 60.0, 70.0, 80.0] {
                    let high = climb(degrees, step, falls);
                    assert!(
                        high < 0.1,
                        "{degrees} degrees, step {step}, {falls}: {high}"
                    );
                }
            }
        }
    }

    /// Stairs and kerbs up to the limit are climbed, higher ones are not,
    /// whatever the size of the capsule.
    #[test]
    fn steps_are_as_high_as_they_may_be() {
        for (radius, half, skin_width) in [
            (0.35, 0.9, 0.02),
            (0.35, 0.9, 0.08),
            (0.5, 1.0, 0.08),
            (0.2, 0.6, 0.02),
            (0.3, 0.9, 0.0001),
        ] {
            for falls in [0.0, -0.02] {
                for (high, climbs) in [
                    (0.1, true),
                    (0.2, true),
                    (0.29, true),
                    (0.3, true),
                    (0.33, false),
                    (0.38, false),
                    (0.45, false),
                    (0.6, false),
                ] {
                    let mut world = World::default();
                    crate::initialize(&mut world).unwrap();
                    put(
                        &mut world,
                        Body3d::fixed([0.0, -0.5, 0.0], [50.0, 0.5, 50.0]),
                    );
                    // Three steps of a stair, each as deep as a foot.
                    for at in 0..3 {
                        let top = high * (at + 1) as f32;
                        let from = 1.0 + at as f32 * 0.35;
                        let half = [10.0, top * 0.5, 5.0];
                        put(
                            &mut world,
                            Body3d::fixed([from + 10.0, top * 0.5, 0.0], half),
                        );
                    }
                    let own = capsule(&mut world, [0.0, half + skin_width, 0.0], radius, half);
                    let step = Vec3::new(4.0 / 60.0, falls, 0.0);
                    let snapping = MoveSettings {
                        snap: 0.3,
                        skin_width,
                        ..settings()
                    };
                    (0..120).for_each(|_| drop(go(&mut world, own, step, snapping)));
                    let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
                    let feet = bodies.get(own).unwrap().position[1] - half - skin_width;
                    let want = if climbs { high * 3.0 } else { 0.0 };
                    assert!(
                        (feet - want).abs() < 0.05,
                        "{high} by {radius}, skin {skin_width}, {falls}: {feet}"
                    );
                }
            }
        }
    }

    /// Along a row of boxes, the edge of the first one in the way.
    #[test]
    fn a_grazed_corner_does_not_slow_it_down() {
        for graze in [0.02, 0.06, 0.12] {
            let mut world = World::default();
            crate::initialize(&mut world).unwrap();
            put(
                &mut world,
                Body3d::fixed([0.0, -0.5, 0.0], [30.0, 0.5, 30.0]),
            );
            for at in 0..6 {
                put(
                    &mut world,
                    Body3d::fixed([3.0 + at as f32 * 2.0, 0.5, 0.0], [0.5; 3]),
                );
            }
            let own = capsule(&mut world, [0.0, 0.92, 0.85 - graze], 0.35, 0.9);
            let step = Vec3::new(4.8, -0.5, 0.0) / 60.0;
            let mut touched = false;
            for tick in 0..150 {
                let (moved, result) = go(&mut world, own, step, settings());
                touched |= result.sides;
                let speed = Vec3::new(moved.x, 0.0, moved.z).length() * 60.0;
                assert!(
                    (4.75..4.85).contains(&speed),
                    "{graze}, tick {tick}: {speed}"
                );
            }
            assert!(touched);
        }
    }

    /// A wall is no corner: what goes into it is lost, as before.
    #[test]
    fn a_wall_takes_the_way_into_it() {
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        put(&mut world, Body3d::fixed([0.0, 0.0, 5.0], [90.0, 5.0, 0.5]));
        let own = capsule(&mut world, [0.0, 0.0, 4.12], 0.35, 0.9);
        let step = Vec3::new(0.08, 0.0, 0.08) * std::f32::consts::FRAC_1_SQRT_2;
        for _ in 0..60 {
            let (moved, _) = go(&mut world, own, step, settings());
            assert!((moved.x - step.x).abs() < 1e-3, "{moved}");
        }
    }
}
