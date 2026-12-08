use axiom_game::{
    desktop::{DesktopGame, DesktopSettings},
    runtime::{movement_map, GameRuntime},
    Rules,
};
use axiom_scene::Scene;
use std::path::Path;

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (root, scene, rules) = match args.as_slice() {
        [] => (
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/scenes/collect.json"
            )),
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/games/collect.json"
            )),
        ),
        [root, scene, rules] => (Path::new(root), Path::new(scene), Path::new(rules)),
        _ => return Err("usage: collect [asset-root scene.json rules.json]".into()),
    };
    let scene = Scene::load(scene)?;
    let runtime = GameRuntime::new(&scene, &Rules::load(rules)?, movement_map())?;
    DesktopGame::new(root, runtime, DesktopSettings::default())?.run()?;
    Ok(())
}
