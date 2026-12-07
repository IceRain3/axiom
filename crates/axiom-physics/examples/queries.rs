use axiom_core::{Engine, Result};
use axiom_physics::{Body3d, PhysicsPlugin, BODY_COMPONENT};
use axiom_runtime::{RuntimePlugin, World};
use serde_json::json;

fn main() -> Result<()> {
    let mut engine = Engine::new();
    engine.add(RuntimePlugin)?.add(PhysicsPlugin)?;
    engine.invoke("physics.initialize", json!({}))?;
    let world = engine.services_mut().get_mut::<World>().expect("world");
    for (name, body) in [
        ("Wall", Body3d::fixed([3.0, 0.0, 0.0], [0.5; 3])),
        ("Sphere", Body3d::dynamic_sphere([6.0, 0.0, 0.0], 0.5)),
    ] {
        let id = world.spawn(name.into(), [0.0; 2], [0.0; 2])?;
        world.insert_component(id, BODY_COMPONENT, body)?;
        println!("{name}: entity {id}");
    }
    for (command, input) in [
        (
            "physics.raycast",
            json!({"origin":[0,0,0],"direction":[1,0,0],"distance":10}),
        ),
        (
            "physics.sphere_cast",
            json!({"origin":[0,0,0],"direction":[1,0,0],"distance":10,"radius":0.5}),
        ),
        (
            "physics.overlap_sphere",
            json!({"center":[3,0,0],"radius":1}),
        ),
        (
            "physics.raycast",
            json!({"origin":[0,0,0],"direction":[1,0,0],"distance":10,"filter":{"kind":"dynamic"}}),
        ),
    ] {
        println!("{command}: {}", engine.invoke(command, input)?);
    }
    println!(
        "World tick: {}",
        engine.services().get::<World>().expect("world").tick()
    );
    Ok(())
}
