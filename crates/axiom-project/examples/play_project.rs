use axiom_core::{Error, Result};
use axiom_game::Rules;
use axiom_project::Project;
use axiom_scene::Scene;
use std::path::Path;

fn play_skinned_gate(with_audio: bool) -> Result<()> {
    use axiom_animation::{
        skin::{Influence, SkinDefinition},
        Clip, Interpolation, Keyframe, Track,
    };
    use axiom_assets::AssetStore;
    use axiom_game::desktop::DesktopGame;
    use axiom_scene::{Document, Node, Transform};

    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
    let scene = Scene::load(&root.join("scenes/gate.json"))?;
    let rules = Rules::load(&root.join("games/gate.json"))?;
    let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
    project.view.distance = 27.0;
    project.view.elevation = 0.7;
    let rig = Scene::new(Document {
        version: 1,
        nodes: vec![
            Node {
                id: 1,
                name: "Root".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            },
            Node {
                id: 2,
                name: "Tip".into(),
                parent: Some(1),
                transform: Transform::default(),
                asset: None,
            },
        ],
    })?;
    let clip = Clip {
        version: 1,
        name: "Key sway".into(),
        duration: 2.0,
        tracks: vec![Track {
            node: 2,
            interpolation: Interpolation::Linear,
            keys: [0.0, 1.0, 2.0]
                .into_iter()
                .zip([-0.6, 0.6, -0.6])
                .map(|(time, angle)| Keyframe {
                    time,
                    transform: Transform {
                        rotation: [0.0, 0.0, angle],
                        ..Default::default()
                    },
                })
                .collect(),
        }],
    };
    let mut store = AssetStore::default();
    let id = store.load(root, Path::new("demo-alt.json"))?;
    let asset = store.get(id)?;
    let influences = asset
        .mesh
        .vertices
        .iter()
        .map(|vertex| {
            let weight = ((vertex.position[1] + 1.0) * 0.5).clamp(0.0, 1.0);
            Influence {
                joints: [0, 1, 0, 0],
                weights: [1.0 - weight, weight, 0.0, 0.0],
            }
        })
        .collect();
    let runtime = project.start_game(root)?;
    let desktop = DesktopGame::new(root, runtime, project.desktop_settings())?.with_skin(
        "demo-alt.json",
        &rig,
        clip,
        SkinDefinition {
            joints: vec![1, 2],
            influences,
        },
    )?;
    if with_audio {
        #[cfg(feature = "desktop-audio")]
        {
            let audio = axiom_game::audio::AudioDefinition::load(&root.join("audio/gate.json"))?;
            return desktop.with_audio(root, &audio)?.run();
        }
        #[cfg(not(feature = "desktop-audio"))]
        return Err(Error("enable the desktop-audio feature".into()));
    }
    desktop.run()
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
            let scene = Scene::load(&root.join("scenes/gate.json"))?;
            let rules = Rules::load(&root.join("games/gate.json"))?;
            let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
            // A wide overview for the built-in Gate game.
            project.view.distance = 27.0;
            project.view.elevation = 0.7;
            project.play_desktop(root)
        }
        #[cfg(feature = "desktop-gamepad")]
        [flag] if flag == "--gamepad" => {
            use axiom_game::{desktop::{DesktopGame, GamepadControls}, runtime::gamepad_movement_map};
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
            let scene = Scene::load(&root.join("scenes/gate.json"))?;
            let rules = Rules::load(&root.join("games/gate.json"))?;
            let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
            project.view.distance = 27.0;
            project.view.elevation = 0.7;
            let runtime = project.start_game_with(root, gamepad_movement_map(), |_| Ok(()))?;
            DesktopGame::new(root, runtime, project.desktop_settings())?
                .with_gamepad(GamepadControls::default())?.run()
        }
        [flag] if flag == "--skin" => play_skinned_gate(false),
        [flag] if flag == "--audio-skin" => play_skinned_gate(true),
        #[cfg(feature = "desktop-gltf-skin")]
        [flag, file, node, animation] if flag == "--gltf-skin" => {
            use axiom_game::desktop::DesktopGame;
            let index = |value: &std::ffi::OsStr| -> Result<usize> {
                value.to_str().and_then(|value| value.parse().ok()).ok_or_else(|| Error("invalid glTF index".into()))
            };
            let imported = axiom_animation::gltf_skin::load(Path::new(file), index(node)?, index(animation)?)?;
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
            let scene = Scene::load(&root.join("scenes/gate.json"))?;
            let rules = Rules::load(&root.join("games/gate.json"))?;
            let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
            project.view.distance = 27.0;
            project.view.elevation = 0.7;
            let runtime = project.start_game(root)?;
            DesktopGame::new(root, runtime, project.desktop_settings())?
                .with_imported_skin("demo-alt.json", imported)?.run()
        }
        [root, project] => Project::load(Path::new(project))?.play_desktop(Path::new(root)),
        #[cfg(feature = "desktop-audio")]
        [flag] if flag == "--audio" => {
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
            let scene = Scene::load(&root.join("scenes/gate.json"))?;
            let rules = Rules::load(&root.join("games/gate.json"))?;
            let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
            project.view.distance = 27.0;
            project.view.elevation = 0.7;
            let audio = axiom_game::audio::AudioDefinition::load(&root.join("audio/gate.json"))?;
            project.play_desktop_with_audio(root, &audio)
        }
        #[cfg(feature = "desktop-audio")]
        [root, project, audio] => {
            let audio = axiom_game::audio::AudioDefinition::load(Path::new(audio))?;
            Project::load(Path::new(project))?.play_desktop_with_audio(Path::new(root), &audio)
        }
        _ => Err(Error(
            "usage: play_project [--gltf-skin file node animation | --gamepad | --audio | --skin | --audio-skin | asset-root project.axiom.json [audio.json]]".into(),
        )),
    }
}
