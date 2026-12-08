use axiom::prelude::*;
use serde_json::json;

fn main() -> Result<()> {
    let mut engine = Engine::new();
    engine
        .add(CorePlugin)?
        .add(RuntimePlugin)?
        .add(InputPlugin)?;
    let id = engine
        .services_mut()
        .get_mut::<World>()
        .expect("world")
        .spawn("Mover".into(), [0.0, 0.0], [6.0, 0.0])?;
    let mut app = Application::new(engine);
    app.start()?;
    let result = (|| -> Result<()> {
        for (elapsed, pause, resume) in [
            (0.05, false, false),
            (1.0, false, false),
            (0.5, true, false),
            (0.05, false, true),
        ] {
            if pause {
                app.pause()?;
            }
            if resume {
                app.resume()?;
            }
            let report = app.advance(elapsed)?;
            let services = app.engine().services();
            let world = services.get::<World>().expect("world");
            let input = services.get::<InputState>().expect("input");
            println!(
                "{}",
                json!({"frame":report,"world_tick":world.tick(),"input_tick":input.tick(),"position":world.get(id)?.position})
            );
        }
        Ok(())
    })();
    let shutdown = app.shutdown();
    result?;
    shutdown?;
    println!("{}", json!({"state":app.state()}));
    Ok(())
}
