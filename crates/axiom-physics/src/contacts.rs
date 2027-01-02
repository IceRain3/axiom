//! Bounded post-step touching-pair transitions for native gameplay.
//! These are observations of collider poses, not solver impulse callbacks.
use crate::index::Bounds;
use crate::{Body3d, ColliderShape, BODY_COMPONENT};
use axiom_core::{Error, Result};
use axiom_runtime::{Column, World};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

pub const MAX_CONTACT_PAIRS: usize = 16384;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContactConfig {
    pub max_pairs: usize,
    /// Both colliders must belong to at least one selected layer.
    pub layers: u32,
    /// Include overlaps which are excluded from physical response.
    pub include_nonresponding: bool,
    /// Additional world-space contact distance, including resting touch.
    pub tolerance: f32,
}

impl Default for ContactConfig {
    fn default() -> Self {
        Self {
            max_pairs: 4096,
            layers: u32::MAX,
            include_nonresponding: false,
            tolerance: 0.0002,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ContactPair {
    pub a: u32,
    pub b: u32,
}

impl ContactPair {
    fn new(a: u32, b: u32) -> Self {
        Self {
            a: a.min(b),
            b: a.max(b),
        }
    }

    pub fn contains(self, entity: u32) -> bool {
        self.a == entity || self.b == entity
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactPhase {
    Begin,
    Stay,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ContactEvent {
    pub pair: ContactPair,
    pub phase: ContactPhase,
}

/// Where two colliders touch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactPoint {
    pub point: [f32; 3],
    /// Out of `b`, toward `a`.
    pub normal: [f32; 3],
    pub depth: f32,
}

/// Where the colliders of `a` and `b` touch now (None when apart).
pub fn contact_point(world: &World, a: u32, b: u32) -> Option<ContactPoint> {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT).ok()?;
    let shapes = crate::shapes::Shapes::from_components(world.components());
    let contact = crate::shapes::contact(bodies.get(a)?, bodies.get(b)?, &shapes, 0.02)?;
    Some(ContactPoint {
        point: contact.point.to_array(),
        normal: (-contact.normal).to_array(),
        depth: contact.depth,
    })
}

pub struct ContactTracker {
    config: ContactConfig,
    /// The bodies that move and what is near one, by dense index.
    moving: Vec<usize>,
    near: Vec<usize>,
    /// Those that slept, by entity.
    slept: Vec<u32>,
    previous: Vec<ContactPair>,
    candidate: Vec<ContactPair>,
    events: Vec<ContactEvent>,
    tick: Option<u64>,
}

impl ContactTracker {
    pub fn new(config: ContactConfig) -> Result<Self> {
        if !(1..=MAX_CONTACT_PAIRS).contains(&config.max_pairs)
            || !(0.0..=0.1).contains(&config.tolerance)
        {
            return Err(Error("invalid contact tracking configuration".into()));
        }
        Ok(Self {
            config,
            moving: Vec::new(),
            near: Vec::new(),
            slept: Vec::new(),
            previous: Vec::with_capacity(config.max_pairs),
            candidate: Vec::with_capacity(config.max_pairs),
            events: Vec::with_capacity(config.max_pairs * 2),
            tick: None,
        })
    }

    pub fn config(&self) -> ContactConfig {
        self.config
    }

    /// Establish a fresh observation baseline after loading a session.
    /// No historical Begin/End events are delivered to the host.
    pub fn rebase(&mut self, world: &World) -> Result<()> {
        let mut candidate = Self::new(self.config)?;
        if world.tick() > 0 {
            candidate.sample(world)?;
            candidate.events.clear();
        }
        *self = candidate;
        Ok(())
    }

    pub fn tick(&self) -> Option<u64> {
        self.tick
    }

    pub fn pairs(&self) -> &[ContactPair] {
        &self.previous
    }

    pub fn events(&self) -> &[ContactEvent] {
        &self.events
    }

    /// Reset at a rollback or new world boundary. No synthetic End events.
    pub fn clear(&mut self) {
        self.previous.clear();
        self.candidate.clear();
        self.events.clear();
        self.slept.clear();
        self.tick = None;
    }

    /// Collect touching pairs from the current body column and diff against
    /// the previous successful sample. Pairs without a dynamic body are
    /// excluded, except a trigger with a kinematic body.
    /// Capacity failure retains the previous published pairs, tick and events.
    pub fn sample(&mut self, world: &World) -> Result<()> {
        let tick = world.tick();
        if self.tick.is_some_and(|previous| tick < previous) {
            return Err(Error("clear contact tracker after rollback".into()));
        }
        self.candidate.clear();
        // Everything is asked again after more than one step.
        let known = self.tick.is_some_and(|previous| previous + 1 == tick);
        let slept = std::mem::take(&mut self.slept);
        let slept = if known { slept } else { Vec::new() };
        crate::index::with(world, |index, bodies| {
            self.collect(world, index, bodies, &slept)
        })??;
        self.candidate.sort_unstable();
        self.events.clear();
        let mut old = self.previous.iter().peekable();
        let mut next = self.candidate.iter().peekable();
        loop {
            let event = match (old.peek(), next.peek()) {
                (Some(a), Some(b)) => match a.cmp(b) {
                    Ordering::Less => ContactEvent {
                        pair: *old.next().expect("peeked pair"),
                        phase: ContactPhase::End,
                    },
                    Ordering::Equal => {
                        let _ = old.next();
                        ContactEvent {
                            pair: *next.next().expect("peeked pair"),
                            phase: ContactPhase::Stay,
                        }
                    }
                    Ordering::Greater => ContactEvent {
                        pair: *next.next().expect("peeked pair"),
                        phase: ContactPhase::Begin,
                    },
                },
                (Some(_), None) => ContactEvent {
                    pair: *old.next().expect("peeked pair"),
                    phase: ContactPhase::End,
                },
                (None, Some(_)) => ContactEvent {
                    pair: *next.next().expect("peeked pair"),
                    phase: ContactPhase::Begin,
                },
                (None, None) => break,
            };
            self.events.push(event);
        }
        std::mem::swap(&mut self.previous, &mut self.candidate);
        self.tick = Some(tick);
        Ok(())
    }

    /// Find the touching pairs from the bodies that move: with mass or
    /// kinematic, and the parts of such.
    fn collect(
        &mut self,
        world: &World,
        index: &crate::index::BodyIndex,
        bodies: &Column<Body3d>,
        slept: &[u32],
    ) -> Result<()> {
        let shapes = crate::shapes::Shapes::from_components(world.components());
        let owners = crate::parts::Owners::of(world.components());
        let (ids, values) = (bodies.ids(), bodies.values());
        let tolerance = f64::from(self.config.tolerance);
        self.moving.clear();
        self.moving.extend(&index.movers);
        let parts = owners.parts().filter(|(_, owner)| {
            let owner = bodies.get(*owner);
            owner.is_some_and(|owner| owner.inverse_mass > 0.0 || owner.kinematic)
        });
        let parts = parts.filter_map(|(part, _)| bodies.dense_index(part));
        self.moving.extend(parts);
        self.moving.sort_unstable();
        self.moving.dedup();
        let asleep = |at: usize| {
            let body = bodies.dense_index(owners.owner(ids[at])).unwrap_or(at);
            values[body].rest > crate::ASLEEP
        };
        let now = self.moving.iter().filter(|at| asleep(**at));
        self.slept.extend(now.map(|at| ids[*at]));
        self.slept.sort_unstable();
        if !slept.is_empty() {
            // Nothing happened to bodies that slept then and now: they touch
            // what they touched. A pair with one that moves is found from
            // that one.
            let sleeps = |at: usize| slept.binary_search(&ids[at]).is_ok() && asleep(at);
            self.moving.retain(|at| !sleeps(*at));
            let moving = &self.moving;
            let same = |id: u32| {
                let at = bodies.dense_index(id)?;
                Some((moving.binary_search(&at).is_err(), sleeps(at)))
            };
            let kept = self.previous.iter().filter(|pair| {
                let (Some(a), Some(b)) = (same(pair.a), same(pair.b)) else {
                    return false;
                };
                a.0 && b.0 && (a.1 || b.1)
            });
            self.candidate.extend(kept);
        }
        for &at in &self.moving {
            let (a, left) = (ids[at], &values[at]);
            if left.collision.layers & self.config.layers == 0 || left.shape == ColliderShape::None
            {
                continue;
            }
            left.validate()?;
            let half = index.extents[at] + Vec3::splat(self.config.tolerance + 1e-3);
            let around = Bounds::around(Vec3::from_array(left.position), half).grown(0.0);
            self.near.clear();
            index.each(&around, |other| self.near.push(other));
            for &other in &self.near {
                // A pair of two that move is found from both.
                if other == at || (other < at && self.moving.binary_search(&other).is_ok()) {
                    continue;
                }
                let (b, right) = (ids[other], &values[other]);
                // The box it has in the index is larger.
                let away = Vec3::from_array(left.position) - Vec3::from_array(right.position);
                if away
                    .abs()
                    .cmpgt(half + index.extents[other] + Vec3::splat(1e-3))
                    .any()
                {
                    continue;
                }
                if right.collision.layers & self.config.layers == 0 {
                    continue;
                }
                let moved = owners.dynamic(a, left, bodies)
                    || owners.dynamic(b, right, bodies)
                    || ((left.trigger || right.trigger)
                        && (owners.kinematic(a, left, bodies)
                            || owners.kinematic(b, right, bodies)));
                if !moved || owners.owner(a) == owners.owner(b) {
                    continue;
                }
                if !self.config.include_nonresponding && !left.collision.allows(right.collision) {
                    continue;
                }
                if !touching(left, right, tolerance, &shapes) {
                    continue;
                }
                if self.candidate.len() == self.config.max_pairs {
                    return Err(Error("contact pair capacity exceeded".into()));
                }
                self.candidate.push(ContactPair::new(a, b));
            }
        }
        Ok(())
    }
}

fn touching(a: &Body3d, b: &Body3d, tolerance: f64, shapes: &crate::shapes::Shapes) -> bool {
    if crate::shapes::general(a, b) {
        return crate::shapes::contact(a, b, shapes, tolerance as f32).is_some();
    }
    if a.oriented_box() || b.oriented_box() {
        return crate::geometry::oriented_contact(a, b, tolerance as f32).is_some();
    }
    let relative =
        Vec3::from_array(a.position).as_dvec3() - Vec3::from_array(b.position).as_dvec3();
    let ea = Vec3::from_array(a.half_extents).as_dvec3();
    let eb = Vec3::from_array(b.half_extents).as_dvec3();
    match (a.shape, b.shape) {
        (ColliderShape::Box, ColliderShape::Box) => {
            (relative.abs() - ea - eb)
                .max(glam::DVec3::ZERO)
                .length_squared()
                <= tolerance * tolerance
        }
        (ColliderShape::Sphere, ColliderShape::Sphere) => {
            relative.length_squared() <= (ea.x + eb.x + tolerance).powi(2)
        }
        (ColliderShape::Sphere, ColliderShape::Box) => {
            (relative - relative.clamp(-eb, eb)).length_squared() <= (ea.x + tolerance).powi(2)
        }
        (ColliderShape::Box, ColliderShape::Sphere) => {
            (relative - relative.clamp(-ea, ea)).length_squared() <= (eb.x + tolerance).powi(2)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::initialize;

    fn add(world: &mut World, body: Body3d) -> u32 {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    }

    #[test]
    fn resting_contact_begin_stay_end_and_clear() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let floor = add(&mut world, Body3d::fixed([0.0, -0.5, 0.0], [5.0, 0.5, 5.0]));
        let body = add(&mut world, Body3d::dynamic_sphere([0.0, 0.5, 0.0], 0.5));
        let pair = ContactPair::new(floor, body);
        let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
        world.step(1).unwrap();
        tracker.sample(&world).unwrap();
        assert_eq!(tracker.pairs(), &[pair]);
        assert_eq!(
            tracker.events(),
            &[ContactEvent {
                pair,
                phase: ContactPhase::Begin
            }]
        );
        world.step(1).unwrap();
        tracker.sample(&world).unwrap();
        assert_eq!(
            tracker.events(),
            &[ContactEvent {
                pair,
                phase: ContactPhase::Stay
            }]
        );
        world.despawn(body).unwrap();
        tracker.sample(&world).unwrap();
        assert!(tracker.pairs().is_empty());
        assert_eq!(
            tracker.events(),
            &[ContactEvent {
                pair,
                phase: ContactPhase::End
            }]
        );
        tracker.clear();
        assert_eq!(tracker.tick(), None);
        assert!(tracker.events().is_empty());
    }

    #[test]
    fn triggers_report_kinematic_bodies_and_nothing_else_without_mass() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let fixed = Body3d::fixed([0.0; 3], [0.5; 3]);
        let zone = Body3d {
            trigger: true,
            ..fixed
        };
        let lift = Body3d {
            kinematic: true,
            ..fixed
        };
        let zone_id = add(&mut world, zone);
        add(&mut world, zone);
        add(&mut world, fixed);
        let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
        tracker.sample(&world).unwrap();
        assert!(tracker.pairs().is_empty(), "fixed ones do not meet");
        let first = add(&mut world, lift);
        let second = add(&mut world, lift);
        tracker.sample(&world).unwrap();
        // Each lift with each zone, not with the wall or the other lift.
        assert_eq!(tracker.pairs().len(), 4);
        assert!(tracker.pairs().contains(&ContactPair::new(zone_id, first)));
        assert!(!tracker.pairs().contains(&ContactPair::new(first, second)));
    }

    #[test]
    fn exact_shape_filters_and_capacity_keep_previous_publication() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let mut sensor = Body3d::fixed([0.0; 3], [0.5; 3]);
        sensor.collision.mask = 0;
        let sensor_id = add(&mut world, sensor);
        let first = add(&mut world, Body3d::dynamic_sphere([0.9, 0.9, 0.0], 0.5));
        let mut tracker = ContactTracker::new(ContactConfig {
            max_pairs: 1,
            include_nonresponding: true,
            ..Default::default()
        })
        .unwrap();
        tracker.sample(&world).unwrap();
        assert!(tracker.pairs().is_empty());
        world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)
            .unwrap()
            .get_mut(first)
            .unwrap()
            .position = [0.9, 0.0, 0.0];
        tracker.sample(&world).unwrap();
        let previous = tracker.events().to_vec();
        assert_eq!(tracker.pairs(), &[ContactPair::new(sensor_id, first)]);
        add(&mut world, Body3d::dynamic_sphere([-0.9, 0.0, 0.0], 0.5));
        assert!(tracker.sample(&world).is_err());
        assert_eq!(tracker.events(), previous);
        assert_eq!(tracker.pairs(), &[ContactPair::new(sensor_id, first)]);
        let mut solid_only = ContactTracker::new(ContactConfig::default()).unwrap();
        solid_only.sample(&world).unwrap();
        assert!(solid_only.pairs().is_empty());
    }
}
