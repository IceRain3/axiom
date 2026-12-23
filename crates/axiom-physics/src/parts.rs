//! More colliders of one object (Unity's several Collider components, or a
//! compound collider): a part is an entity with its own [`Body3d`] shape,
//! material and layers that belongs to another entity's body. Under a
//! dynamic body it moves and turns with it, and its contacts push that
//! body at their point; parts never collide with their own body or with
//! each other. Mass and inertia stay those of the owner's own shape.
use crate::shapes::{self, Shapes};
use crate::{Body3d, ColliderShape, BODY_COMPONENT};
use axiom_core::{Error, Result};
use axiom_runtime::{Column, Components, World};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const PART_COMPONENT: &str = "collider_part";

/// The body a collider belongs to, and its pose relative to it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColliderPart {
    pub owner: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
}

impl ColliderPart {
    fn validate(&self) -> Result<()> {
        let rotation = Quat::from_array(self.rotation);
        if !Vec3::from_array(self.position).is_finite()
            || !rotation.is_finite()
            || !rotation.is_normalized()
        {
            return Err(Error("invalid collider part".into()));
        }
        Ok(())
    }
}

/// Make the collider of `part` belong to `owner` where both are now. The
/// owner may have no body: then the part only remembers whose it is.
pub fn attach(world: &mut World, part: u32, owner: u32) -> Result<()> {
    if part == owner {
        return Err(Error("a collider cannot be a part of itself".into()));
    }
    world.get(owner)?;
    if world
        .components()
        .column::<ColliderPart>(PART_COMPONENT)
        .is_err()
    {
        world.components_mut().register(
            PART_COMPONENT,
            json!({"type":"object","description":"The body this collider belongs to; see axiom_physics::parts."}),
            ColliderPart::validate,
        )?;
    }
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
    let mut shape = *bodies
        .get(part)
        .ok_or_else(|| Error("a collider part needs a body".into()))?;
    if shape.inverse_mass != 0.0 {
        return Err(Error("a collider part cannot be dynamic".into()));
    }
    let (origin, turn) = bodies
        .get(owner)
        .map_or((Vec3::ZERO, Quat::IDENTITY), |body| {
            (Vec3::from_array(body.position), body.orientation())
        });
    let moving = bodies
        .get(owner)
        .is_some_and(|body| body.inverse_mass > 0.0);
    let link = ColliderPart {
        owner,
        position: (turn.conjugate() * (Vec3::from_array(shape.position) - origin)).to_array(),
        rotation: (turn.conjugate() * shape.orientation())
            .normalize()
            .to_array(),
    };
    let turns = matches!(shape.shape, ColliderShape::Box | ColliderShape::Capsule);
    if moving && turns && shape.angular.is_none() {
        // Holds the orientation the owner gives it (a sphere needs none).
        shape.angular = Some(Default::default());
        world.insert_component(part, BODY_COMPONENT, shape)?;
    }
    world.insert_component(part, PART_COMPONENT, link)
}

/// Whose collider each entity's is.
pub(crate) struct Owners<'a>(Option<&'a Column<ColliderPart>>);

impl<'a> Owners<'a> {
    pub(crate) fn of(components: &'a Components) -> Self {
        Self(components.column::<ColliderPart>(PART_COMPONENT).ok())
    }

    pub(crate) fn owner(&self, entity: u32) -> u32 {
        self.0
            .and_then(|parts| parts.get(entity))
            .map_or(entity, |part| part.owner)
    }

    /// Whether the collider, or the body it belongs to, is kinematic.
    pub(crate) fn kinematic(&self, entity: u32, body: &Body3d, bodies: &Column<Body3d>) -> bool {
        let owner = self.owner(entity);
        body.kinematic || (owner != entity && bodies.get(owner).is_some_and(|body| body.kinematic))
    }

    /// Everything that belongs to another body: (the part, its owner).
    pub(crate) fn parts(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let parts = self.0.into_iter().flat_map(Column::iter);
        parts.map(|(id, part)| (id, part.owner))
    }

    /// Whether the collider moves with a dynamic body (its own or its
    /// owner's).
    pub(crate) fn dynamic(&self, entity: u32, body: &Body3d, bodies: &Column<Body3d>) -> bool {
        let owner = self.owner(entity);
        body.inverse_mass > 0.0
            || (owner != entity
                && bodies
                    .get(owner)
                    .is_some_and(|body| body.inverse_mass > 0.0))
    }
}

/// A part by dense body index, resolved for one step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Compiled {
    index: usize,
    pub(crate) owner: usize,
    position: Vec3,
    rotation: Quat,
}

/// The parts of dynamic bodies.
pub(crate) fn compile(components: &Components) -> Vec<Compiled> {
    let (Ok(parts), Ok(bodies)) = (
        components.column::<ColliderPart>(PART_COMPONENT),
        components.column::<Body3d>(BODY_COMPONENT),
    ) else {
        return Vec::new();
    };
    parts
        .iter()
        .filter(|(_, part)| {
            bodies
                .get(part.owner)
                .is_some_and(|body| body.inverse_mass > 0.0)
        })
        .filter_map(|(id, part)| {
            Some(Compiled {
                index: bodies.dense_index(id)?,
                owner: bodies.dense_index(part.owner)?,
                position: Vec3::from_array(part.position),
                rotation: Quat::from_array(part.rotation),
            })
        })
        .collect()
}

/// Which body answers for each body's contacts, and its part.
pub(crate) struct Links {
    parts: Vec<Compiled>,
    /// Index into `parts` by body, when it is one.
    part_of: Vec<Option<usize>>,
}

impl Links {
    pub(crate) fn new(parts: Vec<Compiled>, bodies: usize) -> Self {
        let mut part_of = Vec::new();
        if !parts.is_empty() {
            part_of.resize(bodies, None);
            for (at, part) in parts.iter().enumerate() {
                part_of[part.index] = Some(at);
            }
        }
        Self { parts, part_of }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub(crate) fn owners(&self) -> impl Iterator<Item = usize> + '_ {
        self.parts.iter().map(|part| part.owner)
    }

    /// The bodies that are parts.
    pub(crate) fn bodies(&self) -> impl Iterator<Item = usize> + '_ {
        self.parts.iter().map(|part| part.index)
    }

    pub(crate) fn owner(&self, body: usize) -> usize {
        match self.part_of.get(body) {
            Some(Some(part)) => self.parts[*part].owner,
            _ => body,
        }
    }

    /// The body's shape where its owner has it now.
    fn shape(&self, body: usize, own: &Body3d, owner: &Body3d) -> Body3d {
        match self.part_of[body] {
            Some(part) => self.parts[part].posed(own, owner),
            None => *owner,
        }
    }

    /// Put every part where its owner is.
    pub(crate) fn pose(&self, bodies: &mut [Body3d]) {
        for part in &self.parts {
            bodies[part.index] = part.posed(&bodies[part.index], &bodies[part.owner]);
        }
    }

    /// Contacts of a pair with at least one part: found on the shapes,
    /// answered by the owners, with the shapes' own materials.
    pub(crate) fn resolve(
        &self,
        bodies: &mut [Body3d],
        (left, right): (usize, usize),
        shapes: &Shapes,
        scratch: &mut Vec<u32>,
    ) {
        let (left_owner, right_owner) = (self.owner(left), self.owner(right));
        let mut a = bodies[left_owner];
        let mut b = bodies[right_owner];
        let (own_a, own_b) = (bodies[left], bodies[right]);
        let mass = a.inverse_mass + b.inverse_mass;
        if mass == 0.0 || own_a.trigger || own_b.trigger || !own_a.collision.allows(own_b.collision)
        {
            return;
        }
        let materials = (a.friction, a.restitution, b.friction, b.restitution);
        (a.friction, a.restitution) = (own_a.friction, own_a.restitution);
        (b.friction, b.restitution) = (own_b.friction, own_b.restitution);
        let (mesh_a, mesh_b) = (shapes::is_mesh(own_a.shape), shapes::is_mesh(own_b.shape));
        if mesh_a != mesh_b {
            let mesh_body = if mesh_a { own_a } else { own_b };
            if let Some(mesh) = shapes.get(mesh_body.mesh) {
                let shape = if mesh_a {
                    self.shape(right, &own_b, &b)
                } else {
                    self.shape(left, &own_a, &a)
                };
                shapes::mesh_candidates(&shape, &mesh_body, mesh, 0.0, scratch);
                for &triangle in scratch.iter() {
                    // At the current positions, like single bodies.
                    let shape = if mesh_a {
                        self.shape(right, &own_b, &b)
                    } else {
                        self.shape(left, &own_a, &a)
                    };
                    let Some(contact) =
                        shapes::mesh_triangle_contact(&shape, &mesh_body, mesh, triangle, 0.0)
                            .filter(|contact| contact.depth > 0.0)
                    else {
                        continue;
                    };
                    // The normal points from the mesh toward the shape.
                    if mesh_a {
                        crate::solver::apply_contact(&mut a, &mut b, contact, mass);
                    } else {
                        crate::solver::apply_contact(&mut b, &mut a, contact, mass);
                    }
                }
            }
        } else if !mesh_a {
            let (shape_a, shape_b) = (self.shape(left, &own_a, &a), self.shape(right, &own_b, &b));
            if let Some(contact) = shapes::contact(&shape_a, &shape_b, shapes, 0.0)
                .filter(|contact| contact.depth > 0.0)
            {
                if (shape_a.shape, shape_b.shape) == (ColliderShape::Box, ColliderShape::Box) {
                    let correction = contact.normal * contact.depth;
                    crate::solver::move_apart(&mut a, &mut b, correction, mass);
                } else {
                    crate::solver::apply_contact(&mut a, &mut b, contact, mass);
                }
            }
        }
        (a.friction, a.restitution, b.friction, b.restitution) = materials;
        bodies[left_owner] = a;
        bodies[right_owner] = b;
    }
}

impl Compiled {
    fn posed(&self, own: &Body3d, owner: &Body3d) -> Body3d {
        let turn = owner.orientation();
        let mut body = *own;
        body.position = (Vec3::from_array(owner.position) + turn * self.position).to_array();
        if let Some(angular) = &mut body.angular {
            angular.orientation = (turn * self.rotation).normalize().to_array();
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contacts::{ContactConfig, ContactTracker};
    use crate::initialize;
    use crate::queries::{raycast, Filter, Ray};

    fn add(world: &mut World, body: Body3d) -> u32 {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    }

    fn body(world: &World, id: u32) -> Body3d {
        *world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .unwrap()
            .get(id)
            .unwrap()
    }

    #[test]
    fn a_part_carries_its_body_and_follows_it() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let floor = add(
            &mut world,
            Body3d::fixed([0.0, -0.5, 0.0], [20.0, 0.5, 20.0]),
        );
        // A small box whose second collider is a sphere 1 m below it.
        let owner = add(&mut world, Body3d::dynamic([0.0, 3.0, 0.0], [0.2; 3]));
        let foot = add(&mut world, Body3d::fixed_sphere([0.0, 2.0, 0.0], 0.25));
        attach(&mut world, foot, owner).unwrap();
        let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
        for _ in 0..180 {
            world.step(1).unwrap();
        }
        tracker.sample(&world).unwrap();
        let (own, part) = (body(&world, owner), body(&world, foot));
        assert!(
            (own.position[1] - 1.25).abs() < 0.02,
            "stands on its foot: {:?}",
            own.position
        );
        assert!((part.position[1] - 0.25).abs() < 0.02);
        assert_eq!(part.inverse_mass, 0.0);
        // The part's contact is reported although both shapes are fixed;
        // the body and its part never touch each other.
        assert_eq!(tracker.pairs().len(), 1);
        assert!(tracker.pairs()[0].contains(floor) && tracker.pairs()[0].contains(foot));
        // A query that leaves the body out leaves its parts out too.
        let ray = |exclude| Ray {
            origin: [0.0, 5.0, 0.0],
            direction: [0.0, -1.0, 0.0],
            distance: 10.0,
            filter: Filter {
                exclude,
                ..Default::default()
            },
        };
        let hit = raycast(&world, ray(Some(owner))).unwrap().unwrap();
        assert_eq!(hit.id, floor);
        assert_eq!(raycast(&world, ray(None)).unwrap().unwrap().id, owner);
    }

    #[test]
    fn an_offset_part_turns_a_rotating_body() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        add(
            &mut world,
            Body3d::fixed([0.0, -0.5, 0.0], [20.0, 0.5, 20.0]),
        );
        let owner = add(&mut world, Body3d::rotating_box([0.0, 2.0, 0.0], [0.25; 3]));
        let mut arm = Body3d::fixed([1.0, 1.7, 0.0], [0.25; 3]);
        arm.shape = ColliderShape::Box;
        let arm = add(&mut world, arm);
        attach(&mut world, arm, owner).unwrap();
        for _ in 0..40 {
            world.step(1).unwrap();
        }
        // The arm lands first and lifts its side.
        let own = body(&world, owner);
        let tilt = (own.orientation() * Vec3::X).y;
        assert!(tilt > 0.05, "tilt {tilt}");
        let expected =
            Vec3::from_array(own.position) + own.orientation() * Vec3::new(1.0, -0.3, 0.0);
        assert!((Vec3::from_array(body(&world, arm).position) - expected).length() < 1e-3);
        // Not a part of itself, and only a fixed collider.
        assert!(attach(&mut world, owner, owner).is_err());
        assert!(attach(&mut world, owner, arm).is_err());
    }
}
