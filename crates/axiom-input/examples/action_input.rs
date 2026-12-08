use axiom_core::{Engine, Result};
use axiom_input::InputPlugin;
use serde_json::json;

fn main() -> Result<()> {
    let mut engine = Engine::new();
    engine.add(InputPlugin)?;
    engine.invoke(
        "input.set_map",
        json!({
            "version":1,"actions":[
                {"name":"move_x","bindings":[{"control":0,"scale":-1},{"control":1,"scale":1}]},
                {"name":"jump","bindings":[{"control":2,"scale":1}]}
            ]
        }),
    )?;
    engine.invoke(
        "input.set_controls",
        json!({"controls":[{"control":1,"value":0.5},{"control":2,"value":1}]}),
    )?;
    println!("{}", engine.invoke("input.sample", json!({}))?);
    println!("{}", engine.invoke("input.sample", json!({}))?);
    engine.invoke("input.clear_controls", json!({}))?;
    println!("{}", engine.invoke("input.sample", json!({}))?);
    Ok(())
}
