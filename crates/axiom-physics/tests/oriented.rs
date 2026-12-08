use axiom_physics::{
    contacts::{ContactConfig, ContactTracker},
    initialize,
    queries::{overlap_sphere, raycast, sphere_cast, Filter, Ray, SphereCast, SphereOverlap},
    Body3d, BODY_COMPONENT,
};
use axiom_runtime::World;
use glam::{Quat, Vec3};

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

#[test]
fn oriented_queries_and_ccd_share_the_same_box_space() {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
    let id = add(
        &mut world,
        Body3d::fixed_oriented_box([0.0; 3], [2.0, 0.2, 0.2], rotation.to_array()).unwrap(),
    );
    let normal = rotation * Vec3::Y;
    let origin = normal * 2.0;
    let filter = Filter::default();
    let ray = raycast(
        &world,
        Ray {
            origin: origin.to_array(),
            direction: (-normal).to_array(),
            distance: 4.0,
            filter,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(ray.id, id);
    assert!((ray.distance - 1.8).abs() < 1e-5);
    assert!((glam::DVec3::from_array(ray.normal) - normal.as_dvec3()).length() < 1e-5);
    let sphere = sphere_cast(
        &world,
        SphereCast {
            origin: origin.to_array(),
            direction: (-normal).to_array(),
            distance: 4.0,
            radius: 0.1,
            filter,
        },
    )
    .unwrap()
    .unwrap();
    assert!((sphere.distance - 1.7).abs() < 1e-5);
    assert!(overlap_sphere(
        &world,
        SphereOverlap {
            center: [1.0, -1.0, 0.0],
            radius: 0.1,
            filter,
            limit: 64
        }
    )
    .unwrap()
    .ids
    .is_empty());
    let mut moving = Body3d::dynamic_sphere(origin.to_array(), 0.1);
    moving.ccd = true;
    moving.velocity = (-normal * 180.0).to_array();
    moving.restitution = 0.0;
    let moving = add(&mut world, moving);
    world.step(1).unwrap();
    let body = world
        .components()
        .column::<Body3d>(BODY_COMPONENT)
        .unwrap()
        .get(moving)
        .unwrap();
    assert!(Vec3::from_array(body.position).dot(normal) >= 0.299);
}

#[test]
fn box_inertia_rotation_and_replay() {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    let mut body = Body3d::rotating_box([0.0, 20.0, 0.0], [1.0, 2.0, 3.0]);
    let response = body.inverse_inertia_vector(Vec3::X);
    assert!((response.x - 3.0 / 13.0).abs() < 1e-6);
    body.apply_angular_impulse([0.0, 0.0, 1.0]).unwrap();
    let id = add(&mut world, body);
    let checkpoint = world.checkpoint().unwrap();
    world.step(60).unwrap();
    let state = *world
        .components()
        .column::<Body3d>(BODY_COMPONENT)
        .unwrap()
        .get(id)
        .unwrap();
    assert!(state.orientation().dot(Quat::from_rotation_z(0.6)).abs() > 0.99999);
    assert!(state.validate().is_ok());
    world.rollback(checkpoint).unwrap();
    world.step(60).unwrap();
    assert_eq!(
        world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .unwrap()
            .get(id),
        Some(&state)
    );
}

#[test]
fn sampled_contacts_use_oriented_narrowphase() {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
    let fixed = add(
        &mut world,
        Body3d::fixed_oriented_box([0.0; 3], [2.0, 0.2, 0.2], rotation.to_array()).unwrap(),
    );
    let sphere = add(&mut world, Body3d::dynamic_sphere([1.0, -1.0, 0.0], 0.1));
    let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
    tracker.sample(&world).unwrap();
    assert!(tracker.pairs().is_empty());
    world
        .components_mut()
        .column_mut::<Body3d>(BODY_COMPONENT)
        .unwrap()
        .get_mut(sphere)
        .unwrap()
        .position = [1.0, 1.0, 0.0];
    tracker.sample(&world).unwrap();
    assert_eq!(tracker.pairs().len(), 1);
    assert!(tracker.pairs()[0].contains(fixed));
}
