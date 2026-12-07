use axiom::prelude::*;
use serde_json::json;

struct HelloPlugin;

impl Plugin for HelloPlugin {
    fn name(&self) -> &'static str {
        "hello"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.command(
            "greet",
            "Greet a person by name.",
            json!({"type": "string"}),
            json!({"type": "string"}),
            |_, input| {
                let name = input
                    .as_str()
                    .ok_or_else(|| Error("expected a name".into()))?;
                Ok(json!(format!("Hello, {name}!")))
            },
        )
    }
}

fn main() -> Result<()> {
    let mut engine = Engine::new();
    engine.add(CorePlugin)?.add(HelloPlugin)?;
    println!("{}", engine.invoke("hello.greet", json!("Axiom"))?);
    Ok(())
}
