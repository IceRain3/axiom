//! A body whose numbers broke down (not finite, or out of range) must not
//! take the rest of the simulation with it.
use crate::{Body3d, BODY_COMPONENT};
use axiom_core::Result;
use axiom_runtime::World;

/// Remembers where every body was last all right.
#[derive(Debug, Default)]
pub struct BodyGuard {
    /// Entity, position and orientation, of the last good step.
    poses: Vec<(u32, [f32; 3], Option<[f32; 4]>)>,
    next: Vec<(u32, [f32; 3], Option<[f32; 4]>)>,
}

impl BodyGuard {
    /// Check every body after a step. A broken one goes back to where it was
    /// last all right and stands still there; returns those entities.
    /// Parameters a simulation never changes (mass, size) stay an error.
    pub fn mend(&mut self, world: &mut World) -> Result<Vec<u32>> {
        let bodies = world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?;
        let mut broken = Vec::new();
        self.next.clear();
        for (id, body) in bodies.iter_mut() {
            if body.validate().is_err() {
                let (position, orientation) = self
                    .poses
                    .iter()
                    .find(|(known, ..)| *known == id)
                    .map_or(([0.0; 3], None), |(_, position, turn)| (*position, *turn));
                body.position = position;
                body.velocity = [0.0; 3];
                if let Some(angular) = &mut body.angular {
                    *angular = Default::default();
                    if let Some(orientation) = orientation {
                        angular.orientation = orientation;
                    }
                }
                body.validate()?;
                broken.push(id);
            }
            let turn = body.angular.map(|angular| angular.orientation);
            self.next.push((id, body.position, turn));
        }
        std::mem::swap(&mut self.poses, &mut self.next);
        Ok(broken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_bodies_stop_where_they_were_and_the_rest_goes_on() {
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        let mut add = |x: f32| {
            let id = world.spawn("box".into(), [0.0; 2], [0.0; 2]).unwrap();
            let body = Body3d::rotating_box([x, 5.0, 0.0], [0.5; 3]);
            world.insert_component(id, BODY_COMPONENT, body).unwrap();
            id
        };
        let (bad, good) = (add(0.0), add(4.0));
        let mut guard = BodyGuard::default();
        world.step(1).unwrap();
        assert!(guard.mend(&mut world).unwrap().is_empty());
        let body = |world: &World, id| {
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
            *bodies.unwrap().get(id).unwrap()
        };
        let before = body(&world, bad).position;
        let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
        let broken = bodies.unwrap().get_mut(bad).unwrap();
        broken.velocity = [f32::NAN, 1e9, 0.0];
        broken.angular.as_mut().unwrap().orientation = [f32::NAN; 4];
        world.step(1).unwrap();
        assert_eq!(guard.mend(&mut world).unwrap(), [bad]);
        assert_eq!(body(&world, bad).position, before);
        assert_eq!(body(&world, bad).velocity, [0.0; 3]);
        assert!(body(&world, good).velocity[1] < -0.3, "still falls");
        world.step(1).unwrap();
        assert!(guard.mend(&mut world).unwrap().is_empty());
        // A wrong mass is a mistake of the caller, not of the simulation.
        let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
        bodies.unwrap().get_mut(bad).unwrap().inverse_mass = -1.0;
        assert!(guard.mend(&mut world).is_err());
    }
}
