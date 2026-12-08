//! End-to-end CPU acceptance and timing for the actual saved-project runtime.
use axiom_animation::{
    skin::{Influence, SkinDefinition, SkinPlayer},
    Clip, Interpolation, Keyframe, Track,
};
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use axiom_game::{
    audio::{AudioDefinition, GameAudio},
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_physics::contacts::{ContactConfig, ContactPhase};
use axiom_project::Project;
use axiom_runtime::{Components, Entity};
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::json;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn check(condition: bool, message: &str) -> Result<()> {
    if !condition {
        return Err(Error(message.into()));
    }
    Ok(())
}

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| Error(error.to_string()))?
            .as_nanos();
        let path = std::env::temp_dir().join(format!("axiom-core-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).map_err(|error| Error(error.to_string()))?;
        Ok(Self(path))
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn count_ticks(_: &[Entity], components: &mut Components, _: f64) {
    for value in components
        .column_mut::<i64>("verification_ticks")
        .expect("registered counter")
        .values_mut()
    {
        *value += 1;
    }
}

fn clip(node: u32, local: Transform, angle: f32) -> Clip {
    Clip {
        version: 1,
        name: "Verification sway".into(),
        duration: 2.0,
        tracks: vec![Track {
            node,
            interpolation: Interpolation::Linear,
            keys: vec![
                Keyframe {
                    time: 0.0,
                    transform: local,
                },
                Keyframe {
                    time: 1.0,
                    transform: Transform {
                        rotation: [0.0, 0.0, angle],
                        ..local
                    },
                },
                Keyframe {
                    time: 2.0,
                    transform: local,
                },
            ],
        }],
    }
}

fn key_skin(root: &Path) -> Result<SkinPlayer> {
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
    SkinPlayer::new(
        &asset.mesh,
        &rig,
        clip(2, Transform::default(), 0.6),
        SkinDefinition {
            joints: vec![1, 2],
            influences,
        },
    )
}

#[derive(Debug, PartialEq)]
struct Trace {
    tick: u64,
    score: usize,
    player: [f32; 3],
    native_ticks: i64,
    cues: usize,
    begin_contacts: usize,
    sound_hash: u64,
    skin_hash: u64,
}

fn hash_sample(hash: &mut u64, sample: f32) {
    *hash = (*hash ^ u64::from(sample.to_bits())).wrapping_mul(1099511628211);
}

fn play(
    runtime: &mut GameRuntime,
    audio: &mut GameAudio,
    skin: &mut SkinPlayer,
) -> Result<(Trace, Vec<f64>)> {
    audio.sync(runtime.game())?;
    skin.reset()?;
    runtime.set_control(1, 1.0)?;
    let mut samples = Vec::with_capacity(180);
    let mut cues = 0;
    let mut begin_contacts = 0;
    let mut sound_hash = 14695981039346656037;
    let mut skin_hash = sound_hash;
    let mut audible = false;
    let initial_skin: Vec<_> = skin
        .vertices()
        .iter()
        .map(|vertex| vertex.position)
        .collect();
    let mut changed_skin = false;
    let mut frames = [[0.0; 2]; 800];
    for _ in 0..180 {
        let start = Instant::now();
        let frame = runtime.advance(FIXED_DT)?;
        check(frame.fixed_steps == 1, "expected one fixed step")?;
        let game = runtime.game();
        let report = audio.sync(game)?;
        audio.render(&mut frames);
        skin.seek(
            (game.world().tick() as f64 * FIXED_DT).rem_euclid(f64::from(skin.duration())) as f32,
        )?;
        for object in game.render_objects() {
            black_box(object.matrix);
        }
        let contacts = game
            .contacts()
            .ok_or_else(|| Error("missing contact tracker".into()))?;
        begin_contacts += contacts
            .events()
            .iter()
            .filter(|event| event.phase == ContactPhase::Begin)
            .count();
        samples.push(start.elapsed().as_secs_f64() * 1e6);
        cues += report.played_cues;
        for &sample in frames.iter().flatten() {
            audible |= sample.abs() > 0.001;
            hash_sample(&mut sound_hash, sample);
        }
        for vertex in skin.vertices() {
            for sample in vertex.position {
                hash_sample(&mut skin_hash, sample);
            }
        }
        changed_skin |= skin
            .vertices()
            .iter()
            .zip(&initial_skin)
            .any(|(vertex, initial)| vertex.position != *initial);
        if game.won() {
            break;
        }
    }
    let game = runtime.game();
    check(game.won() && game.score() == 2, "Gate did not complete")?;
    check(cues == 2 && audible, "game audio cues or PCM missing")?;
    check(begin_contacts > 0, "missing physics contact transitions")?;
    check(changed_skin, "skin did not deform")?;
    let entity = game
        .entity_for_node(1)
        .ok_or_else(|| Error("missing player entity".into()))?;
    let counter = *game
        .world()
        .components()
        .column::<i64>("verification_ticks")?
        .get(entity)
        .ok_or_else(|| Error("missing native counter".into()))?;
    check(
        counter == game.world().tick() as i64,
        "native system tick mismatch",
    )?;
    Ok((
        Trace {
            tick: game.world().tick(),
            score: game.score(),
            player: game.player_position(),
            native_ticks: counter,
            cues,
            begin_contacts,
            sound_hash,
            skin_hash,
        },
        samples,
    ))
}

fn verify() -> Result<()> {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
    let scene = Scene::load(&root.join("scenes/gate.json"))?;
    let rules = Rules::load(&root.join("games/gate.json"))?;
    let key = scene
        .document()
        .nodes
        .iter()
        .find(|node| node.id == 8)
        .ok_or_else(|| Error("missing key".into()))?;
    let project =
        Project::from_scene(root, &scene, Some(rules), Some(clip(8, key.transform, 0.2)))?;
    let temp = TempProject::new()?;
    let path = temp.0.join("gate.axiom.json");
    let assets = project.validate_assets(root)?;
    project.save_new(&path, &assets)?;
    check(
        project.save_new(&path, &assets).is_err(),
        "save overwrote an existing project",
    )?;
    let project = Project::load(&path)?;
    let mut runtime = project.start_game_with(root, movement_map(), |setup| {
        setup.register_component(
            "verification_ticks",
            json!({"type":"integer"}),
            |_: &i64| Ok(()),
        )?;
        setup.insert_component(1, "verification_ticks", 0_i64)?;
        setup.register_system("verification_counter", count_ticks)?;
        setup.enable_contacts(ContactConfig::default())
    })?;
    check(
        runtime.game().animation().is_some(),
        "saved animation missing",
    )?;
    let audio_definition = AudioDefinition::load(&root.join("audio/gate.json"))?;
    let mut audio = audio_definition.headless(root, runtime.game())?;
    let mut skin = key_skin(root)?;
    let result: Result<()> = (|| {
        let (first, mut samples) = play(&mut runtime, &mut audio, &mut skin)?;
        runtime.reset()?;
        check(runtime.game().world().tick() == 0, "reset tick mismatch")?;
        check(
            runtime
                .game()
                .animation()
                .is_some_and(|pose| pose.time() == 0.0),
            "animation reset failed",
        )?;
        let (second, more) = play(&mut runtime, &mut audio, &mut skin)?;
        check(
            first == second,
            "reset replay is not deterministic in this process",
        )?;
        samples.extend(more);
        samples.sort_unstable_by(f64::total_cmp);
        let percentile = |p| samples[(samples.len() - 1) * p / 100];
        println!(
            "Core acceptance: ticks={} score={} cues={} begin_contacts={} deterministic_reset=true",
            first.tick, first.score, first.cues, first.begin_contacts
        );
        println!(
            "CPU fixed-tick microseconds: samples={} p50={:.3} p95={:.3} p99={:.3} max={:.3}",
            samples.len(),
            percentile(50),
            percentile(95),
            percentile(99),
            samples[samples.len() - 1]
        );
        Ok(())
    })();
    let shutdown = runtime.shutdown();
    result?;
    shutdown
}

fn main() -> Result<()> {
    verify()
}

#[test]
fn saved_project_integrated_runtime_acceptance() {
    verify().unwrap();
}
