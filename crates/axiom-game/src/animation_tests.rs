//! What scripts do with Animators and hear of them.
use crate::animators::AnimatorSettings;
use crate::script_tests::*;
use crate::*;
use axiom_animation::controller::Controller;
use axiom_animation::model::Value as ClipValue;
use axiom_animation::model::{Channel, ClipEvent, EventValue, ModelClip, Property};
use axiom_animation::Interpolation;
use std::sync::Arc;

/// "Bone" goes from 0 to `far` along Z within `seconds`.
pub(crate) fn clip(name: &str, seconds: f32, far: f32) -> ModelClip {
    ModelClip {
        version: 1,
        name: name.into(),
        duration: seconds,
        channels: vec![Channel {
            path: "Bone".into(),
            property: Property::Translation,
            interpolation: Interpolation::Linear,
            times: vec![0.0, seconds],
            values: vec![[0.0; 4], [0.0, 0.0, far, 0.0]],
        }],
        skeleton: Vec::new(),
        avatar: None,
        ..Default::default()
    }
}

/// An object 1 with the bone 2, an Animator with these clips and a script.
pub(crate) fn animated(clips: Vec<ModelClip>, settings: AnimatorSettings, code: &str) -> Game {
    let files: Vec<String> = (0..clips.len()).map(|at| format!("{at}.aanim")).collect();
    let settings = AnimatorSettings {
        clips: files.clone(),
        ..settings
    };
    let loaded = files.into_iter().zip(clips.into_iter().map(Arc::new));
    let loaded: BTreeMap<_, _> = loaded.collect();
    let scene = scene(&[(1, "Hero", None, [0.0; 3]), (2, "Bone", Some(1), [0.0; 3])]);
    Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
        setup.set_animators(&BTreeMap::from([(1, settings)]), &loaded)?;
        setup.set_behaviors(&[script(1, "Hero", code)])
    })
    .unwrap()
}

/// A number of the state of the script of the Hero.
pub(crate) fn told(game: &Game, key: &str) -> f64 {
    let state = state(game, 1, key);
    let number = crate::script_math::number(&state).map(f64::from);
    number.unwrap_or_else(|| panic!("{key}: {state}"))
}

#[test]
fn an_ended_clip_stays_though_it_is_asked_for_every_tick() {
    let clips = || vec![clip("Idle", 1.0, 0.0), clip("Death", 0.5, 2.0)];
    let code = r#"
fn update(ctx) {
    ctx.state.time = -1.0;
    let now = ctx.animation;
    if ctx.frame > 1 && now.clip == "Death" {
        ctx.state.time = now.time;
        ctx.state.duration = now.duration;
        ctx.state.playing = now.playing;
        if now.fading { ctx.state.faded = ctx.frame; }
    }
    if ctx.frame == 90 {
        ctx.play_animation("Death", 0.0, #{ looping: false, restart: true });
    } else {
        ctx.play_animation("Death", 0.1, #{ looping: false });
    }
}"#;
    let mut game = animated(clips(), AnimatorSettings::default(), code);
    steps(&mut game, 20);
    assert!(told(&game, "time") > 0.2 && told(&game, "time") < 0.4);
    assert_eq!(text(&game, 1, "playing"), "true");
    for _ in 0..60 {
        steps(&mut game, 1);
        assert!(told(&game, "time") > 0.0);
    }
    assert_eq!(told(&game, "time"), 0.5);
    assert_eq!(told(&game, "duration"), 0.5);
    assert_eq!(text(&game, 1, "playing"), "false");
    assert!((5.0..9.0).contains(&told(&game, "faded")));
    assert!((at(&game, 2).z - 2.0).abs() < 1e-4);
    // Again only when that is said.
    steps(&mut game, 15);
    assert!(told(&game, "time") < 0.3);
    // To repeat is something else than to end.
    let code = r#"
fn update(ctx) {
    ctx.play_animation("Death", 0.0, #{ looping: ctx.frame > 60 });
    ctx.state.playing = ctx.animation.playing;
}"#;
    let mut game = animated(clips(), AnimatorSettings::default(), code);
    steps(&mut game, 50);
    assert_eq!(text(&game, 1, "playing"), "false");
    steps(&mut game, 100);
    assert_eq!(text(&game, 1, "playing"), "true");
}

#[test]
fn an_unknown_clip_is_told_once_with_those_there_are() {
    let clips = vec![
        clip("Idle", 1.0, 0.0),
        clip("Death_A", 1.0, 1.0),
        clip("Death_B", 1.0, 1.0),
    ];
    let code = r#"
fn update(ctx) {
    ctx.play_animation("Deaht_B");
    ctx.play_animation("Deaht_B", 0.2);
    ctx.state.known = ctx.play_animation("Death", 0.2, #{ looping: false });
    ctx.state.none = ctx.child("Bone").animation == ();
}"#;
    let mut game = animated(clips, AnimatorSettings::default(), code);
    steps(&mut game, 10);
    let logs = game.drain_script_logs();
    let texts: Vec<&str> = logs.iter().map(|log| log.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "play_animation: the Animator has no clip Deaht_B; it has Death_B, Death_A, Idle",
            "play_animation: the Animator has no clip Death; it has Death_A, Death_B, Idle",
        ]
    );
    assert_eq!(text(&game, 1, "known"), "false");
    assert_eq!(game.animator_status(1).unwrap().clip.unwrap(), "Idle");
    // A bone tells of the Animator that moves it.
    assert_eq!(text(&game, 1, "none"), "false");
}

#[test]
fn a_clip_repeats_as_it_is_set() {
    let once = ModelClip {
        looping: Some(false),
        ..clip("Hit", 0.5, 1.0)
    };
    let round = ModelClip {
        looping: Some(true),
        ..clip("Run", 0.5, 1.0)
    };
    let plain = clip("Idle", 0.5, 1.0);
    let playing = |clip: &ModelClip, animator: bool, options: &str| {
        let settings = AnimatorSettings {
            looping: animator,
            ..Default::default()
        };
        let code = format!("fn start(ctx) {{ {options} }}");
        let mut game = animated(vec![clip.clone()], settings, &code);
        steps(&mut game, 60);
        game.animator_status(1).unwrap().playing
    };
    for (clip, animator, options, wanted) in [
        // One that is not set does as the Animator says, like all before.
        (&plain, true, "", true),
        (&plain, false, "", false),
        (&once, true, "", false),
        (&round, false, "", true),
        // What a script says goes before the clip.
        (
            &once,
            true,
            "ctx.play_animation(\"Hit\", 0, #{ looping: true });",
            true,
        ),
        (
            &round,
            false,
            "ctx.play_animation(\"Run\", 0, #{ looping: false });",
            false,
        ),
    ] {
        let name = &clip.name;
        assert_eq!(playing(clip, animator, options), wanted, "{name} {options}");
    }
    // From one to the other, and on a layer, each as it is.
    let code = r#"
fn start(ctx) { ctx.set_animation_layer("Over", #{ bones: ["Bone"] }); }
fn update(ctx) {
    if ctx.frame == 5 {
        ctx.play_animation("Hit");
        ctx.play_animation("Run", 0, #{ layer: "Over" });
    }
    if ctx.frame == 60 { ctx.state.hit = ctx.animation.playing; ctx.play_animation("Run"); }
    if ctx.frame == 120 {
        ctx.state.run = ctx.animation.playing;
        ctx.state.over = ctx.animation_layer("Over").playing;
    }
}"#;
    let mut game = animated(vec![round, once], AnimatorSettings::default(), code);
    steps(&mut game, 130);
    for (key, wanted) in [("hit", "false"), ("run", "true"), ("over", "true")] {
        assert_eq!(text(&game, 1, key), wanted, "{key}");
    }
}

fn event(time: f32, name: &str) -> ClipEvent {
    ClipEvent {
        time,
        name: name.into(),
        value: None,
    }
}

/// The Hero of [`animated`] keeps the names it hears in `heard`.
const HEARS: &str = r#"
fn on_animation_event(ctx, event) { ctx.state.heard = (ctx.state.heard ?? "") + event.name; }
"#;

#[test]
fn events_of_a_clip_come_once_each_pass() {
    let events = vec![
        event(0.0, "a"),
        event(0.25, "b"),
        event(0.251, "c"),
        event(0.5, "d"),
    ];
    let walk = ModelClip {
        events,
        ..clip("Walk", 0.5, 1.0)
    };
    let heard = |speed: f32, looping: bool, ticks: usize| {
        let settings = AnimatorSettings {
            speed,
            looping,
            ..Default::default()
        };
        let mut game = animated(vec![walk.clone()], settings, HEARS);
        steps(&mut game, ticks);
        text(&game, 1, "heard")
    };
    assert_eq!(heard(1.0, false, 14), "a");
    assert_eq!(heard(1.0, false, 200), "abcd");
    // Three passes and a third.
    assert_eq!(heard(1.0, true, 100), "abcdabcdabcda");
    // However far a tick goes, nothing is left out or told twice.
    for speed in [0.7, 1.3, 3.0, 7.7, 10.0] {
        let all = heard(speed, true, 1000);
        let passes = speed * 1000.0 / 60.0 / 0.5;
        let whole = "abcd".repeat(all.len() / 4 + 1);
        assert!(whole.starts_with(&all), "{speed}: {all}");
        assert!(
            (all.len() as f32 / 4.0 - passes).abs() <= 1.0,
            "{speed}: {}",
            all.len()
        );
    }
    // Backwards they come the other way round. It begins at its start, so
    // that is where it turns to its end first.
    let back = heard(-1.0, true, 100);
    assert!("adcbadcbadcba".starts_with(&back[..12]), "{back}");
    // Many passes within one tick.
    let quick = ModelClip {
        events: vec![event(0.004, "x")],
        ..clip("Quick", 0.01, 1.0)
    };
    let settings = AnimatorSettings {
        speed: 6.0,
        ..Default::default()
    };
    let mut game = animated(vec![quick], settings, HEARS);
    steps(&mut game, 6);
    let count = text(&game, 1, "heard").len();
    assert!((59..=61).contains(&count), "{count}");
}

#[test]
fn events_reach_the_object_and_those_above_with_what_they_carry() {
    let mut walk = ModelClip {
        events: vec![event(0.1, "step"), event(0.4, "late")],
        ..clip("Walk", 0.5, 1.0)
    };
    walk.events[0].value = Some(EventValue::Text("left".into()));
    let run = ModelClip {
        events: vec![ClipEvent {
            value: Some(EventValue::Number(2.5)),
            ..event(0.2, "run")
        }],
        ..clip("Run", 1.0, 1.0)
    };
    let settings = AnimatorSettings {
        clips: vec!["w.aanim".into(), "r.aanim".into()],
        ..Default::default()
    };
    let loaded = BTreeMap::from([
        ("w.aanim".to_owned(), Arc::new(walk)),
        ("r.aanim".to_owned(), Arc::new(run)),
    ]);
    let scene = scene(&[
        (3, "Squad", None, [0.0; 3]),
        (1, "Hero", Some(3), [0.0; 3]),
        (2, "Bone", Some(1), [0.0; 3]),
        (4, "Other", None, [0.0; 3]),
    ]);
    // Over to Run at 0.3 s: the end of Walk is not told any more.
    let hero = r#"
fn start(ctx) { ctx.set_animation_layer("Over", #{ bones: ["Bone"] }); }
fn update(ctx) {
    if ctx.frame == 18 { ctx.play_animation("Run", 0.5); }
    if ctx.frame == 50 { ctx.play_animation("Walk", 0.0, #{ layer: "Over" }); }
}
"#;
    let hears = r#"
fn on_animation_event(ctx, event) {
    ctx.state.heard = (ctx.state.heard ?? "")
        + `${event.name} ${event.value} ${event.clip} ${event.layer} ${event.object};`;
}
"#;
    let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
        setup.set_animators(&BTreeMap::from([(1, settings)]), &loaded)?;
        setup.set_behaviors(&[
            script(1, "Hero", hero),
            script(3, "Squad", hears),
            script(2, "Bone", hears),
            script(4, "Other", hears),
        ])
    })
    .unwrap();
    steps(&mut game, 70);
    let heard = text(&game, 3, "heard");
    let wanted = "step left Walk  1;run 2.5 Run  1;step left Walk Over 1;";
    assert_eq!(heard, wanted);
    for node in [2, 4] {
        assert!(state(&game, node, "heard").is_unit(), "{node}");
    }
}

/// Like [`animated`], with a graph of states.
fn led(clips: Vec<ModelClip>, graph: serde_json::Value, code: &str) -> Game {
    let graph = Controller::from_json(graph.to_string().as_bytes()).unwrap();
    let settings = AnimatorSettings {
        controller: Some("Hero.acontroller".into()),
        graph: Some(Arc::new(graph)),
        ..Default::default()
    };
    animated(clips, settings, code)
}

fn hero() -> (Vec<ModelClip>, serde_json::Value) {
    // Where the bone is tells the clip: at 1, 2 and 3 all the time.
    let still = |name: &str, seconds: f32, z: f32| {
        let mut clip = clip(name, seconds, z);
        clip.channels[0].values[0][2] = z;
        clip
    };
    let clips = vec![
        still("Idle", 1.0, 1.0),
        still("Walk", 1.0, 2.0),
        still("Run", 0.5, 3.0),
        still("Hit", 0.4, 10.0),
    ];
    let graph = serde_json::json!({
        "version": 1,
        "parameters": [
            {"name": "speed", "kind": "number"},
            {"name": "hit", "kind": "trigger"},
            {"name": "stage", "kind": "integer", "value": 1}],
        "layers": [{"name": "Base", "start": "Stand",
            "states": [
                {"name": "Move", "motion": {"line": {"by": "speed", "points": [
                    {"at": 0.0, "clip": "Idle"}, {"at": 1.0, "clip": "Walk"},
                    {"at": 3.0, "clip": "Run"}]}}},
                {"name": "Stand", "motion": {"clip": "Idle"}},
                {"name": "Hit", "motion": {"clip": "Hit"}, "looping": false}],
            "transitions": [
                {"to": "Hit", "seconds": 0.0, "when": [{"parameter": "hit", "is": "on"}]},
                {"from": "Stand", "to": "Move", "seconds": 0.2,
                    "when": [{"parameter": "speed", "is": "greater", "value": 0.1}]},
                {"from": "Move", "to": "Stand", "seconds": 0.2,
                    "when": [{"parameter": "speed", "is": "less", "value": 0.1}]},
                {"from": "Hit", "to": "Stand", "after": 1.0, "seconds": 0.0}]}]});
    (clips, graph)
}

#[test]
fn a_controller_goes_from_state_to_state() {
    let (clips, graph) = hero();
    let code = r#"
fn update(ctx) {
    if ctx.frame == 10 { ctx.set_animation("speed", 2.0); }
    if ctx.frame == 60 { ctx.set_animation("hit", true); }
    if ctx.frame == 120 { ctx.set_animation("speed", 0); }
    if ctx.frame == 180 { ctx.play_animation("Hit", 0.0); }
    ctx.state.state = ctx.animation.state;
    ctx.state.clip = ctx.animation.clip;
    ctx.state.fading = ctx.animation.fading;
    ctx.state.fired = ctx.animation_value("hit");
    ctx.state.stage = ctx.animation_value("stage");
}"#;
    let mut game = led(clips, graph, code);
    let mut run = |ticks: usize| {
        steps(&mut game, ticks);
        let state = text(&game, 1, "state");
        (state, at(&game, 2).z, text(&game, 1, "fading"))
    };
    let near = |value: f32, wanted: f32| (value - wanted).abs() < 0.02;
    let (state, z, _) = run(9);
    assert!(state == "Stand" && near(z, 1.0), "{state} {z}");
    // Half way over: from 1 to 2.5, a mix of Walk and Run.
    let (state, z, fading) = run(7);
    assert!(
        state == "Move" && fading == "true" && (1.3..2.2).contains(&z),
        "{z}"
    );
    let (state, z, fading) = run(20);
    assert!(state == "Move" && fading == "false" && near(z, 2.5), "{z}");
    // From any state; the trigger is used up, and the end leads on.
    let (state, z, _) = run(28);
    assert!(state == "Hit" && near(z, 10.0), "{state} {z}");
    let (state, ..) = run(6);
    assert_eq!(state, "Hit");
    let (state, z, _) = run(40);
    assert!(state == "Move" && near(z, 2.5), "{state} {z}");
    let (state, z, _) = run(40);
    assert!(state == "Stand" && near(z, 1.0), "{state} {z}");
    // A script may go to a state by itself.
    let (state, ..) = run(35);
    assert_eq!(state, "Hit");
    assert_eq!(text(&game, 1, "fired"), "false");
    assert_eq!(told(&game, "stage"), 1.0);
    assert_eq!(text(&game, 1, "clip"), "Hit");
    // Begun again it is as at first.
    game.reset().unwrap();
    steps(&mut game, 5);
    assert_eq!(text(&game, 1, "state"), "Stand");
}

#[test]
fn mixed_clips_go_in_step_and_tell_their_events_once() {
    let step = |name: &str, seconds: f32| ModelClip {
        events: vec![event(0.0, "l"), event(seconds / 2.0, "r")],
        ..clip(name, seconds, 1.0)
    };
    // Walk takes a second, Run half of one: together 0.75 s a pass.
    let clips = vec![step("Walk", 1.0), step("Run", 0.5)];
    let graph = serde_json::json!({"version": 1,
        "parameters": [{"name": "speed", "kind": "number", "value": 0.5}],
        "layers": [{"name": "Base", "states": [{"name": "Move", "motion": {"line":
            {"by": "speed", "points": [{"at": 0, "clip": "Walk"}, {"at": 1, "clip": "Run"}]}}}]}]});
    let code = format!(
        "{HEARS} fn update(ctx) {{ ctx.state.long = ctx.animation.duration;
            ctx.set_animation(\"speed\", if ctx.frame % 7 < 3 {{ 0.45 }} else {{ 0.55 }}); }}"
    );
    let mut game = led(clips, graph, &code);
    steps(&mut game, 270);
    assert!((told(&game, "long") - 0.75).abs() < 0.03);
    // Six passes, whichever of the two has more of it just now.
    let heard = text(&game, 1, "heard");
    assert!("lr".repeat(8).starts_with(&heard), "{heard}");
    assert!((11..=13).contains(&heard.len()), "{heard}");
}

#[test]
fn layers_of_a_controller_have_their_bones_and_may_do_nothing() {
    let (mut clips, mut graph) = hero();
    clips[3].channels[0].path = "Other".into();
    clips[3].channels[0].property = Property::Translation;
    graph["layers"].as_array_mut().unwrap().push(serde_json::json!({
        "name": "Upper", "bones": ["Bone"], "weight": 0.5,
        "states": [{"name": "Nothing"}, {"name": "Wave", "motion": {"clip": "Run"}}],
        "transitions": [
            {"from": "Nothing", "to": "Wave", "when": [{"parameter": "stage", "is": "equal", "value": 2}]},
            {"from": "Wave", "to": "Nothing", "when": [{"parameter": "stage", "is": "differs", "value": 2}]}]}));
    let code = r#"
fn update(ctx) {
    if ctx.frame == 10 { ctx.set_animation("stage", 2); }
    if ctx.frame == 20 { ctx.set_animation_layer("Upper", #{ weight: 1.0 }); }
    if ctx.frame == 30 { ctx.set_animation("stage", 3); }
    let upper = ctx.animation_layer("Upper");
    ctx.state.upper = upper.state;
    ctx.state.weight = upper.weight;
    if ctx.frame == 40 { ctx.play_animation("Wave", 0.2); }
}"#;
    let mut game = led(clips, graph, code);
    let mut run = |ticks: usize| {
        steps(&mut game, ticks);
        (text(&game, 1, "upper"), at(&game, 2).z)
    };
    // What is below shows through, half of it, then none.
    assert_eq!(run(9), ("Nothing".to_owned(), 1.0));
    assert_eq!(run(8), ("Wave".to_owned(), 2.0));
    assert_eq!(run(10), ("Wave".to_owned(), 3.0));
    assert_eq!(run(10), ("Nothing".to_owned(), 1.0));
    assert_eq!(told(&game, "weight"), 1.0);
    // A state of another layer: which, and how it is played there.
    steps(&mut game, 5);
    let logs = game.drain_script_logs();
    let wanted = "play_animation: the state Wave is in the layer Upper: play_animation(\"Wave\", 0.2, #{ layer: \"Upper\" })";
    assert!(logs.iter().any(|log| log.text == wanted), "{logs:?}");
}

#[test]
fn parameters_are_checked() {
    let (clips, graph) = hero();
    let mut without = graph.clone();
    without["layers"][0]["states"][1]["motion"] = serde_json::json!({"clip": "Sit"});
    let code = r#"
fn update(ctx) {
    ctx.set_animation("sped", 1.0);
    ctx.state.none = ctx.animation_value("sped") == ();
    ctx.play_animation("Flee", 0.2);
}"#;
    let mut game = led(clips.clone(), without, code);
    steps(&mut game, 3);
    let logs = game.drain_script_logs();
    let texts: Vec<&str> = logs.iter().map(|log| log.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "the controller has no parameter sped; it has speed, hit, stage",
            "play_animation: the controller has no state Flee; it has Move, Hit, Stand",
            "the controller Hero.acontroller plays clips the Animator does not have: Sit",
        ]
    );
    assert_eq!(text(&game, 1, "none"), "true");
    for wrong in [
        "ctx.set_animation(\"speed\", true)",
        "ctx.set_animation(\"hit\", 1)",
        "ctx.set_animation(\"stage\", 1.5)",
    ] {
        let code = format!("fn update(ctx) {{ {wrong}; }}");
        let mut game = led(clips.clone(), graph.clone(), &code);
        assert!(game.step(Input::default()).is_err(), "{wrong}");
    }
    let code = "fn update(ctx) { ctx.set_animation(\"speed\", 1.0); }";
    let mut game = animated(clips, AnimatorSettings::default(), code);
    assert!(game.step(Input::default()).is_err());
}

fn moved() -> AnimatorSettings {
    AnimatorSettings {
        root_motion: true,
        ..Default::default()
    }
}

#[test]
fn a_clip_may_take_its_object_along() {
    // Two metres a second, and the bone stands to the side of the object.
    let mut walk = clip("Walk", 1.0, 2.0);
    for value in &mut walk.channels[0].values {
        value[0] = 0.5;
        value[1] = 1.0;
    }
    walk.channels[0].values[1][1] = 1.5;
    let nothing = "fn update(ctx) {}";
    let mut game = animated(vec![walk.clone()], AnimatorSettings::default(), nothing);
    steps(&mut game, 90);
    assert_eq!(at(&game, 1), Vec3::ZERO, "only when that is on");
    let mut game = animated(vec![walk.clone()], moved(), nothing);
    // Over the end of the clip, again and again.
    let mut before = at(&game, 2);
    for tick in 1..=150 {
        steps(&mut game, 1);
        let (hero, bone) = (at(&game, 1), at(&game, 2));
        let wanted = tick as f32 / 30.0;
        assert!((hero.z - wanted).abs() < 1e-3, "{tick}: {hero}");
        // Without a jump, and up and down stays with the bone.
        let step = bone - before;
        assert!((step.z - 1.0 / 30.0).abs() < 1e-3, "{tick}: {step}");
        assert!((bone.x - 0.5).abs() < 1e-4 && bone.y >= 1.0);
        before = bone;
    }
    // Backwards, and at another size of the object.
    let code = "fn start(ctx) { ctx.animation_speed = -1.0; ctx.scale = vec3(2, 2, 2); }";
    let mut game = animated(vec![walk], moved(), code);
    steps(&mut game, 60);
    assert!((at(&game, 1).z + 4.0).abs() < 0.2, "{}", at(&game, 1));
    // One that only sways stays.
    let mut sway = clip("Idle", 1.0, 0.0);
    sway.channels[0].times = vec![0.0, 0.5, 1.0];
    sway.channels[0].values = vec![[0.0; 4], [0.02, 0.0, 0.0, 0.0], [0.0; 4]];
    let mut game = animated(vec![sway], moved(), nothing);
    steps(&mut game, 30);
    assert_eq!(at(&game, 1), Vec3::ZERO);
    assert!((at(&game, 2).x - 0.02).abs() < 1e-3);
}

#[test]
fn a_clip_may_turn_its_object_and_mixes_with_others() {
    use glam::Quat;
    let mut turn = clip("Turn", 1.0, 0.0);
    let quarter = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2).to_array();
    turn.channels.push(Channel {
        path: "Bone".into(),
        property: Property::Rotation,
        interpolation: Interpolation::Linear,
        times: vec![0.0, 1.0],
        values: vec![Quat::IDENTITY.to_array(), quarter],
    });
    let code = "fn update(ctx) { ctx.state.yaw = ctx.yaw; }";
    let mut game = animated(vec![turn], moved(), code);
    steps(&mut game, 120);
    // Two quarters.
    assert!(
        (told(&game, "yaw") - 180.0).abs() < 1.0,
        "{}",
        told(&game, "yaw")
    );
    let bone = game
        .node_world(2)
        .unwrap()
        .to_scale_rotation_translation()
        .1;
    let hero = game
        .node_world(1)
        .unwrap()
        .to_scale_rotation_translation()
        .1;
    assert!(
        bone.angle_between(hero) < 0.05,
        "the bone does not turn twice"
    );
    // Half of a walk of 2 m/s and half of a run of 6 m/s.
    let clips = vec![clip("Walk", 1.0, 2.0), clip("Run", 1.0, 6.0)];
    let graph = serde_json::json!({"version": 1,
        "parameters": [{"name": "speed", "kind": "number", "value": 0.5}],
        "layers": [{"name": "Base", "states": [{"name": "Move", "motion": {"line":
            {"by": "speed", "points": [{"at": 0, "clip": "Walk"}, {"at": 1, "clip": "Run"}]}}}]}]});
    let graph = Controller::from_json(graph.to_string().as_bytes()).unwrap();
    let settings = AnimatorSettings {
        controller: Some("Hero.acontroller".into()),
        graph: Some(Arc::new(graph)),
        ..moved()
    };
    let mut game = animated(clips, settings, "fn update(ctx) {}");
    steps(&mut game, 90);
    assert!((at(&game, 1).z - 6.0).abs() < 0.05, "{}", at(&game, 1));
    assert!(at(&game, 2).distance(at(&game, 1)) < 1e-3);
}

#[test]
fn a_character_is_stopped_by_walls_on_the_way_of_its_clip() {
    let settings = AnimatorSettings {
        clips: vec!["w.aanim".into()],
        ..moved()
    };
    let clips = BTreeMap::from([("w.aanim".to_owned(), Arc::new(clip("Walk", 1.0, 2.0)))]);
    let scene = scene(&[
        (1, "Hero", None, [0.0, 1.0, 0.0]),
        (2, "Bone", Some(1), [0.0; 3]),
        (3, "Floor", None, [0.0, -0.5, 0.0]),
        (4, "Wall", None, [0.0, 1.0, 3.0]),
        (5, "Crate", None, [20.0, 0.5, 0.0]),
        (6, "Bone", Some(5), [0.0; 3]),
    ]);
    let sized = |node: u32, dynamic: bool, half: [f32; 3]| BodySpec {
        half_extents: half,
        ..body(node, dynamic)
    };
    let rules = Rules::physics_only(vec![
        sized(3, false, [40.0, 0.5, 40.0]),
        sized(4, false, [5.0, 1.0, 0.5]),
        sized(5, true, [0.5; 3]),
    ]);
    let mut physics = crate::physics::PhysicsComponents::default();
    let walker = crate::physics::CharacterControllerSettings::default();
    physics.character_controllers.insert(1, walker);
    let mut game = Game::with_setup(&scene, &rules, |setup| {
        let animators = BTreeMap::from([(1, settings.clone()), (5, settings)]);
        setup.set_animators(&animators, &clips)?;
        setup.set_physics(&physics, &BTreeMap::new(), Vec::new())
    })
    .unwrap();
    steps(&mut game, 60);
    assert!((at(&game, 1).z - 2.0).abs() < 0.1, "{}", at(&game, 1));
    // A body goes by its speed.
    assert!((at(&game, 5).z - 2.0).abs() < 0.15, "{}", at(&game, 5));
    steps(&mut game, 120);
    let hero = at(&game, 1);
    assert!((1.7..2.5).contains(&hero.z), "in front of the wall: {hero}");
}

/// A body of bones that looks along +Z; its left is +X.
const BODY: &[Place] = &[
    (1, "Hero", None, [3.0, 0.0, 1.0]),
    (2, "Hips", Some(1), [0.0, 1.0, 0.0]),
    (3, "Spine", Some(2), [0.0, 0.2, 0.0]),
    (4, "Neck", Some(3), [0.0, 0.3, 0.0]),
    (5, "Head", Some(4), [0.0, 0.1, 0.0]),
    (6, "LeftArm", Some(3), [0.2, 0.25, 0.0]),
    (7, "LeftForeArm", Some(6), [0.3, 0.0, 0.0]),
    (8, "LeftHand", Some(7), [0.3, 0.0, 0.0]),
    (9, "RightArm", Some(3), [-0.2, 0.25, 0.0]),
    (10, "RightForeArm", Some(9), [-0.3, 0.0, 0.0]),
    (11, "RightHand", Some(10), [-0.3, 0.0, 0.0]),
    (12, "LeftUpLeg", Some(2), [0.1, 0.0, 0.0]),
    (13, "LeftLeg", Some(12), [0.0, -0.5, 0.02]),
    (14, "LeftFoot", Some(13), [0.0, -0.5, -0.02]),
    (15, "RightUpLeg", Some(2), [-0.1, 0.0, 0.0]),
    (16, "RightLeg", Some(15), [0.0, -0.5, 0.02]),
    (17, "RightFoot", Some(16), [0.0, -0.5, -0.02]),
    (18, "Gun", Some(11), [0.0, 0.0, 0.05]),
    (19, "Grip", Some(18), [0.05, 0.05, 0.25]),
    (20, "Ball", None, [3.5, 1.4, 1.4]),
];

fn body_game(code: &str) -> Game {
    use glam::Quat;
    // The spine sways all the time.
    let mut sway = clip("Sway", 1.0, 0.0);
    sway.channels[0] = Channel {
        path: "Hips/Spine".into(),
        property: Property::Rotation,
        interpolation: Interpolation::Linear,
        times: vec![0.0, 0.5, 1.0],
        values: [0.0, 0.3, 0.0]
            .map(|angle| Quat::from_rotation_z(angle).to_array())
            .to_vec(),
    };
    let clips = BTreeMap::from([("s.aanim".to_owned(), Arc::new(sway))]);
    let settings = AnimatorSettings {
        clips: vec!["s.aanim".into()],
        ..Default::default()
    };
    Game::with_setup(&scene(BODY), &Rules::physics_only(Vec::new()), |setup| {
        setup.set_animators(&BTreeMap::from([(1, settings)]), &clips)?;
        setup.set_behaviors(&[script(1, "Hero", code)])
    })
    .unwrap()
}

#[test]
fn hands_and_feet_reach_over_the_clip() {
    let code = r#"
fn update(ctx) {
    let ball = ctx.find("Ball");
    if ctx.frame == 5 { ctx.set_ik("left_hand", #{ target: ball }); }
    if ctx.frame == 5 { ctx.set_ik("right_foot", #{ position: ctx.position + vec3(-0.1, 0.2, 0.3) }); }
    // The body walks, the ball flies.
    ctx.position += vec3(0.002, 0, 0.001);
    ball.position += vec3(0, 0.001, 0);
    if ctx.frame == 60 { ctx.set_ik("left_hand", #{ target: ball, weight: 0.5 }); }
    if ctx.frame == 90 { ctx.set_ik("left_hand", ()); }
    if ctx.frame == 100 { ctx.set_ik("left_hand", #{ position: ctx.position + vec3(9, 1, 0) }); }
}"#;
    let mut game = body_game(code);
    steps(&mut game, 4);
    let apart = |game: &Game| at(game, 8).distance(at(game, 20));
    assert!(apart(&game) > 0.2);
    steps(&mut game, 2);
    let foot = Vec3::new(3.0 - 0.1, 0.2, 1.0 + 0.3) + Vec3::new(0.008, 0.0, 0.004);
    for _ in 0..50 {
        assert!(apart(&game) < 1e-3, "{}", apart(&game));
        assert!(
            at(&game, 17).distance(foot) < 2e-3,
            "{} {foot}",
            at(&game, 17)
        );
        // The bones are as long as they were.
        let (upper, lower, hand) = (at(&game, 6), at(&game, 7), at(&game, 8));
        assert!((upper.distance(lower) - 0.3).abs() < 1e-3);
        assert!((lower.distance(hand) - 0.3).abs() < 1e-3);
        steps(&mut game, 1);
    }
    steps(&mut game, 10);
    let half = apart(&game);
    assert!((0.05..0.4).contains(&half), "half way: {half}");
    steps(&mut game, 30);
    assert!(apart(&game) > 0.2, "let go: {}", apart(&game));
    // Out of reach the arm is stretched towards it.
    steps(&mut game, 10);
    let long = at(&game, 6).distance(at(&game, 8));
    assert!((0.59..0.601).contains(&long), "{long}");
}

#[test]
fn a_hand_holds_a_gun_in_the_other_one_and_a_head_looks() {
    let code = r#"
fn update(ctx) {
    ctx.set_ik("left_hand", #{ target: ctx.find("Grip") });
    ctx.set_ik("right_hand", #{ position: ctx.position + vec3(-0.1, 1.4, 0.15), rotation: vec3(0, 0, 0) });
    let to = if ctx.frame < 30 { vec3(3, 1.6, 9) } else if ctx.frame < 60 { vec3(9, 1.6, 1) } else { vec3(3, 1.6, -9) };
    ctx.set_ik("head", #{ position: to });
}"#;
    let mut game = body_game(code);
    let look = |game: &Game| {
        let head = game.node_world(5).unwrap();
        head.transform_vector3(Vec3::Z).normalize()
    };
    steps(&mut game, 20);
    let wanted = Vec3::new(2.9, 1.4, 1.15);
    assert!(at(&game, 11).distance(wanted) < 2e-3, "{}", at(&game, 11));
    assert!(at(&game, 8).distance(at(&game, 19)) < 2e-3);
    let gun = game
        .node_world(11)
        .unwrap()
        .to_scale_rotation_translation()
        .1;
    assert!(gun.angle_between(glam::Quat::IDENTITY) < 0.01);
    assert!(look(&game).z > 0.99, "{}", look(&game));
    steps(&mut game, 25);
    // To its left, as far as a neck goes.
    let left = look(&game);
    assert!(left.x > 0.95 && left.z > 0.1, "{left}");
    steps(&mut game, 30);
    // What is behind it does not see.
    assert!(look(&game).z > 0.1, "{}", look(&game));
}

#[test]
fn what_cannot_be_held_is_refused() {
    for (call, told) in [
        (
            "ctx.set_ik(\"tail\", #{ position: vec3() })",
            "knows left_hand",
        ),
        (
            "ctx.set_ik(\"head\", #{ weight: 1.0 })",
            "a position or a target",
        ),
        (
            "ctx.set_ik(\"head\", #{ position: vec3(), weight: 2 })",
            "0..1",
        ),
        ("ctx.set_ik(\"head\", #{ place: vec3() })", "not place"),
        ("ctx.set_ik(\"head\", 5)", "a map or ()"),
    ] {
        let mut game = body_game(&format!("fn update(ctx) {{ {call}; }}"));
        let error = game.step(Input::default()).unwrap_err().0;
        assert!(error.contains(told), "{call}: {error}");
    }
    let code = "fn update(ctx) { ctx.set_ik(\"left_hand\", #{ position: vec3() }); }";
    let mut game = animated(
        vec![clip("Idle", 1.0, 0.0)],
        AnimatorSettings::default(),
        code,
    );
    let error = game.step(Input::default()).unwrap_err().0;
    assert!(error.contains("avatar"), "{error}");
}

/// Whose value, which, and its keys.
type Keys<'a> = (&'a str, ClipValue, &'a [(f32, [f32; 4])]);

/// A clip that changes values of the Hero (1) and of its Bone (2).
fn changes(name: &str, seconds: f32, all: &[Keys<'_>]) -> ModelClip {
    let mut clip = clip(name, seconds, 0.0);
    clip.looping = Some(false);
    for (path, property, keys) in all {
        for (time, value) in *keys {
            axiom_animation::edit::set_value(&mut clip, path, property, *time, *value);
        }
    }
    clip
}

fn face_game(clips: Vec<ModelClip>, code: &str) -> Game {
    let files: Vec<String> = (0..clips.len()).map(|at| format!("{at}.aanim")).collect();
    let settings = AnimatorSettings {
        clips: files.clone(),
        ..Default::default()
    };
    let loaded = files.into_iter().zip(clips.into_iter().map(Arc::new));
    let loaded: BTreeMap<_, _> = loaded.collect();
    let light = LightLook {
        on: true,
        color: [1.0; 3],
        intensity: 2.0,
        range: 10.0,
        spot_angle: 30.0,
    };
    let look = Look {
        light: Some(light),
        shapes: Some(ShapesLook {
            known: Arc::new([("Smile".to_owned(), 0.25), ("Blink".to_owned(), 0.0)]),
            set: Default::default(),
        }),
        color: Some([0.5, 0.5, 0.5]),
        ..Default::default()
    };
    let ui: crate::ui::UiComponents = serde_json::from_value(serde_json::json!({
        "canvases": {"3": {}}, "canvas_groups": {"3": {"alpha": 0.8}},
        "rect_transforms": {"3": {}}
    }))
    .unwrap();
    let scene = scene(&[
        (1, "Hero", None, [0.0; 3]),
        (2, "Bone", Some(1), [0.0; 3]),
        (3, "Card", Some(1), [0.0; 3]),
    ]);
    let quiet = "fn on_disable(ctx) { ctx.globals.off = (ctx.globals.off ?? 0) + 1; } fn on_enable(ctx) { ctx.globals.on = (ctx.globals.on ?? 0) + 1; }";
    Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
        setup.set_animators(&BTreeMap::from([(1, settings.clone())]), &loaded)?;
        setup.set_looks(BTreeMap::from([(2, look.clone())]))?;
        setup.set_ui(ui.clone())?;
        setup.set_behaviors(&[script(1, "Hero", code), script(2, "Quiet", quiet)])
    })
    .unwrap()
}

fn one(value: f32) -> [f32; 4] {
    [value, 0.0, 0.0, 0.0]
}

#[test]
fn a_clip_changes_colours_lamps_shapes_and_the_interface() {
    let smile = ClipValue::Shape("Smile".into());
    let clips = vec![
        clip("Idle", 1.0, 0.0),
        changes(
            "Show",
            1.0,
            &[
                (
                    "Bone",
                    ClipValue::Color,
                    &[(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 0.5])],
                ),
                (
                    "Bone",
                    ClipValue::Emission,
                    &[(0.0, [0.0; 4]), (1.0, [4.0, 2.0, 0.0, 0.0])],
                ),
                (
                    "Bone",
                    ClipValue::Light,
                    &[(0.0, one(0.0)), (1.0, one(10.0))],
                ),
                ("Bone", smile.clone(), &[(0.0, one(0.0)), (1.0, one(1.0))]),
                (
                    "Card",
                    ClipValue::Alpha,
                    &[(0.0, one(1.0)), (1.0, one(0.0))],
                ),
                // Neither of these is there.
                ("Bone", ClipValue::Shape("Frown".into()), &[(0.0, one(1.0))]),
                ("Nobody", ClipValue::Color, &[(0.0, [0.0; 4])]),
                ("Card", ClipValue::Light, &[(0.0, one(1.0))]),
            ],
        ),
    ];
    let code = r#"
fn update(ctx) {
    if ctx.frame == 5 { ctx.play_animation("Show"); }
    if ctx.frame == 100 { ctx.play_animation("Idle"); }
    let bone = ctx.child("Bone");
    ctx.state.smile = bone.shape("Smile");
    ctx.state.alpha = ctx.child("Card").alpha;
    ctx.state.glows = bone.emission != ();
}"#;
    let mut game = face_game(clips, code);
    steps(&mut game, 4);
    let first = game.look(2).unwrap().clone();
    assert_eq!(told(&game, "smile"), 0.25);
    steps(&mut game, 32);
    let look = game.look(2).unwrap().clone();
    let half = look.light.unwrap().intensity / 10.0;
    assert!((0.4..0.6).contains(&half), "{half}");
    let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} {b}");
    near(look.color.unwrap()[2], half);
    near(look.opacity.unwrap(), 1.0 - half * 0.5);
    near(look.glow.unwrap()[0], half * 4.0);
    near(look.shapes.unwrap().get("Smile").unwrap(), half);
    assert!((told(&game, "smile") - f64::from(half)).abs() < 0.03);
    assert!((told(&game, "alpha") - f64::from(1.0 - half)).abs() < 0.03);
    // It has ended and holds.
    steps(&mut game, 50);
    assert_eq!(game.look(2).unwrap().light.unwrap().intensity, 10.0);
    // Without the clip all is as it was.
    steps(&mut game, 20);
    let mut last = game.look(2).unwrap().clone();
    assert_eq!(last.glow, None);
    assert_eq!(last.opacity, Some(1.0));
    last.opacity = None;
    let mut wanted = first;
    let weights = &mut wanted.shapes.as_mut().unwrap().set;
    weights.insert("Smile".into(), 0.25);
    assert_eq!(last, wanted);
    assert!((told(&game, "alpha") - 0.8).abs() < 1e-4);
}

#[test]
fn values_mix_from_clip_to_clip_and_by_layers() {
    let lamp = |name, value| {
        let keys = [(0.0, one(value))];
        changes(name, 1.0, &[("Bone", ClipValue::Light, &keys)])
    };
    let clips = vec![lamp("Low", 2.0), lamp("High", 10.0), lamp("Over", 100.0)];
    let code = r#"
fn start(ctx) { ctx.set_animation_layer("Up", #{ bones: ["Bone"], weight: 0.5 }); }
fn update(ctx) {
    if ctx.frame == 5 { ctx.play_animation("High", 0.5); }
    if ctx.frame == 60 { ctx.play_animation("Over", 0.0, #{ layer: "Up" }); }
}"#;
    let mut game = face_game(clips, code);
    let lamp = |game: &Game| game.look(2).unwrap().light.unwrap().intensity;
    steps(&mut game, 4);
    assert_eq!(lamp(&game), 2.0);
    steps(&mut game, 16);
    assert!((5.0..7.5).contains(&lamp(&game)), "{}", lamp(&game));
    steps(&mut game, 30);
    assert_eq!(lamp(&game), 10.0);
    steps(&mut game, 20);
    assert!((lamp(&game) - 55.0).abs() < 1e-3, "{}", lamp(&game));
}

#[test]
fn a_clip_switches_objects_and_their_scripts_hear_of_it() {
    let clips = vec![
        clip("Idle", 1.0, 0.0),
        changes(
            "Blink",
            1.0,
            &[(
                "Bone",
                ClipValue::Active,
                &[(0.0, one(1.0)), (0.25, one(0.0)), (0.75, one(1.0))],
            )],
        ),
    ];
    let code = r#"
fn update(ctx) {
    if ctx.frame == 5 { ctx.play_animation("Blink"); }
    ctx.state.off = ctx.globals.off ?? 0;
    ctx.state.on = ctx.globals.on ?? 0;
}"#;
    let mut game = face_game(clips, code);
    steps(&mut game, 10);
    assert_eq!((told(&game, "off"), told(&game, "on")), (0.0, 1.0));
    assert!(game.incarnation(2).is_some());
    steps(&mut game, 20);
    assert_eq!((told(&game, "off"), told(&game, "on")), (1.0, 1.0));
    assert!(game.incarnation(2).is_none());
    steps(&mut game, 40);
    assert_eq!((told(&game, "off"), told(&game, "on")), (1.0, 2.0));
    assert!(game.incarnation(2).is_some());
    game.reset().unwrap();
    steps(&mut game, 30);
    assert!(game.incarnation(2).is_none());
}

#[test]
fn scripts_set_shapes_and_are_told_of_wrong_ones() {
    let code = r#"
fn update(ctx) {
    let bone = ctx.child("Bone");
    bone.set_shape("Blink", 0.75);
    ctx.state.blink = bone.shape("Blink");
    ctx.state.none = bone.shape("Frown") == ();
    bone.emission = color(1, 0.5, 0);
    ctx.state.glow = bone.emission.g;
}"#;
    let mut game = face_game(vec![clip("Idle", 1.0, 0.0)], code);
    steps(&mut game, 2);
    assert_eq!((told(&game, "blink"), told(&game, "glow")), (0.75, 0.5));
    assert_eq!(text(&game, 1, "none"), "true");
    for (code, wanted) in [
        (
            "ctx.child(\"Bone\").set_shape(\"Frown\", 1)",
            "it has Smile, Blink",
        ),
        (
            "ctx.child(\"Bone\").set_shape(\"Smile\", 11)",
            "from -10 to 10",
        ),
        (
            "ctx.child(\"Bone\").set_shape(\"Smile\", \"much\")",
            "a number",
        ),
        ("ctx.set_shape(\"Smile\", 1)", "has no shapes"),
    ] {
        let code = format!("fn update(ctx) {{ {code}; }}");
        let mut game = face_game(vec![clip("Idle", 1.0, 0.0)], &code);
        let error = game.step(Input::default()).unwrap_err().0;
        assert!(error.contains(wanted), "{code}: {error}");
    }
}

/// Objects scripts put under an Animator while the game runs are changed by
/// its clips like the others; what is not there is told of, once.
#[test]
fn a_clip_finds_objects_that_came_later() {
    let clips = vec![
        clip("Idle", 1.0, 0.0),
        changes(
            "Show",
            1.0,
            &[
                ("Bone/Gem", ClipValue::Color, &[(0.0, [0.0, 1.0, 0.0, 1.0])]),
                (
                    "Bone/Gem/Spark",
                    ClipValue::Active,
                    &[(0.0, one(0.0)), (0.5, one(1.0))],
                ),
                (
                    "Bone/Nobody",
                    ClipValue::Color,
                    &[(0.0, [1.0, 0.0, 0.0, 1.0])],
                ),
            ],
        ),
    ];
    let code = r#"
fn start(ctx) { ctx.play_animation("Show"); }
fn update(ctx) {
    // They are here already; they come under the Animator now.
    if ctx.frame == 5 {
        let gem = ctx.find("Gem");
        gem.parent = ctx.child("Bone");
        let spark = ctx.find("Spark");
        spark.parent = gem;
    }
}"#;
    let files: Vec<String> = (0..clips.len()).map(|at| format!("{at}.aanim")).collect();
    let settings = AnimatorSettings {
        clips: files.clone(),
        ..Default::default()
    };
    let loaded = files.into_iter().zip(clips.into_iter().map(Arc::new));
    let loaded: BTreeMap<_, _> = loaded.collect();
    let scene = scene(&[
        (1, "Hero", None, [0.0; 3]),
        (2, "Bone", Some(1), [0.0; 3]),
        (3, "Gem", None, [0.0; 3]),
        (4, "Spark", None, [0.0; 3]),
    ]);
    let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
        setup.set_animators(&BTreeMap::from([(1, settings.clone())]), &loaded)?;
        setup.set_behaviors(&[script(1, "Hero", code)])
    })
    .unwrap();
    steps(&mut game, 4);
    assert!(game.look(3).and_then(|look| look.color).is_none());
    steps(&mut game, 6);
    assert_eq!(game.look(3).unwrap().color, Some([0.0, 1.0, 0.0]));
    assert!(game.incarnation(4).is_none(), "switched off");
    steps(&mut game, 30);
    assert!(game.incarnation(4).is_some(), "and on again");
    let logs = game.drain_script_logs();
    let told = |what: &str| logs.iter().filter(|log| log.text.contains(what)).count();
    assert_eq!(told("a clip of Hero changes Bone/Nobody"), 1, "{logs:?}");
}

/// Objects scripts make under an Animator are moved by its clips, with what
/// is under them, go over smoothly and back again. What a script takes away
/// stays where it is.
#[test]
fn a_clip_moves_objects_that_came_later() {
    use axiom_animation::model::{Channel, Interpolation, Property};
    let channel = |path: &str, property, values: &[[f32; 4]]| Channel {
        path: path.into(),
        property,
        interpolation: Interpolation::Linear,
        times: (0..values.len()).map(|at| at as f32).collect(),
        values: values.to_vec(),
    };
    let half_turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let mut lift = clip("Lift", 1.0, 0.0);
    lift.looping = Some(false);
    lift.channels = vec![
        channel(
            "Bone/Door",
            Property::Translation,
            &[[0.0; 4], [0.0, 2.0, 0.0, 0.0]],
        ),
        channel(
            "Bone/Door",
            Property::Rotation,
            // The other quaternion of the same turn at the end.
            &[Quat::IDENTITY.to_array(), (-half_turn).to_array()],
        ),
        channel(
            "Bone/Door/Knob",
            Property::Translation,
            &[[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]],
        ),
        channel("Bone/Nobody", Property::Scale, &[[2.0; 4]]),
    ];
    let mut idle = clip("Idle", 1.0, 0.0);
    idle.channels.clear();
    let code = r#"
fn start(ctx) {
    let door = ctx.find("Door");
    door.parent = ctx.child("Bone");
    let knob = ctx.find("Knob");
    ctx.state.door = door; ctx.state.knob = knob;
    ctx.play_animation("Lift");
}
fn update(ctx) {
    let door = ctx.state.door;
    if ctx.frame == 200 { ctx.play_animation("Idle", 0.5); }
    if ctx.frame == 260 { ctx.play_animation("Lift"); }
    if ctx.frame == 340 { door.parent = (); door.position = vec3(9, 9, 9); }
    ctx.state.at = [door.local_position.x, door.local_position.y, door.local_position.z,
        ctx.state.knob.position.x, ctx.state.knob.position.y, ctx.state.knob.position.z];
}"#;
    let clips = [idle, lift];
    let files: Vec<String> = (0..clips.len()).map(|at| format!("{at}.aanim")).collect();
    let settings = AnimatorSettings {
        clips: files.clone(),
        ..Default::default()
    };
    let loaded = files.into_iter().zip(clips.into_iter().map(Arc::new));
    let loaded: BTreeMap<_, _> = loaded.collect();
    let scene = scene(&[
        (1, "Hero", None, [0.0; 3]),
        (2, "Bone", Some(1), [0.0; 3]),
        (3, "Door", None, [5.0; 3]),
        (4, "Knob", Some(3), [0.0; 3]),
    ]);
    let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
        setup.set_animators(&BTreeMap::from([(1, settings.clone())]), &loaded)?;
        setup.set_behaviors(&[script(1, "Hero", code)])
    })
    .unwrap();
    let mut at = |ticks: usize| -> Vec<f32> {
        steps(&mut game, ticks);
        let told = crate::script_tests::state(&game, 1, "at");
        told.into_typed_array::<rhai::FLOAT>().unwrap()
    };
    let near = |got: &[f32], want: [f32; 6]| {
        let mut pairs = got.iter().zip(want);
        assert!(pairs.all(|(a, b)| (a - b).abs() < 0.06), "{got:?} {want:?}");
    };
    let half = at(31);
    assert!(
        (half[1] - 1.0).abs() < 0.1 && half[0].abs() < 1e-3,
        "{half:?}"
    );
    let (sin, cos) = 45f32.to_radians().sin_cos();
    assert!(
        (half[3] - cos).abs() < 0.06 && (half[5] + sin).abs() < 0.06,
        "{half:?}"
    );
    near(&at(60), [0.0, 2.0, 0.0, 0.0, 2.0, -1.0]);
    // Over to a clip that knows nothing of it: back where it was made.
    let between = at(125);
    assert!(between[0] > 1.0 && between[0] < 4.0, "{between:?}");
    near(&at(40)[..3], [5.0; 6]);
    near(&at(75)[..3], [0.0, 2.0, 0.0, 0.0, 0.0, 0.0]);
    // Taken from under the Animator while the clip plays.
    near(&at(40)[..3], [9.0; 6]);
    assert_eq!(game.drain_script_logs(), Vec::new());
}

#[test]
fn a_place_beyond_the_world_is_told_with_the_limit() {
    let code = |place: &str| format!("fn update(ctx) {{ ctx.position = {place}; }}");
    for (place, parts) in [
        ("vec3(0, 0, 99000)", None),
        ("vec3(0, 0, 150000)", Some(["at most 100 km", "150000"])),
        (
            "vec3(-120000.5, 0, 0)",
            Some(["ctx.shift_world", "-120000.5"]),
        ),
    ] {
        let scene = scene(&[(1, "Far", None, [0.0; 3])]);
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_behaviors(&[script(1, "Far", &code(place))])
        })
        .unwrap();
        game.set_script_errors_stop(false);
        steps(&mut game, 1);
        let logs = game.drain_script_logs();
        match parts {
            None => assert!(logs.is_empty(), "{logs:?}"),
            Some(parts) => assert!(
                parts.iter().all(|part| logs[0].text.contains(part)),
                "{logs:?}"
            ),
        }
    }
}

/// A KayKit-like skeleton: goals of IK beside the hips, under the same root.
#[test]
fn bones_that_carry_nothing_do_not_take_the_object_along() {
    let bones = [
        (1, "Hero", None),
        (2, "root", Some(1)),
        (3, "control-toe", Some(2)),
        (4, "hips", Some(2)),
        (5, "spine", Some(4)),
        (6, "head", Some(5)),
        (7, "arm", Some(5)),
    ];
    let scene = scene(&bones.map(|(id, name, parent)| (id, name, parent, [0.0; 3])));
    let channel = |path: &str, ways: [f32; 3]| Channel {
        path: path.into(),
        property: Property::Translation,
        interpolation: Interpolation::Linear,
        times: vec![0.0, 0.5, 1.0],
        values: ways.map(|z| [0.0, 0.0, z, 0.0]).to_vec(),
    };
    let run = |channels: Vec<Channel>, settings: AnimatorSettings| {
        let clip = ModelClip {
            channels,
            ..clip("Clip", 1.0, 0.0)
        };
        let clips = BTreeMap::from([("0.aanim".to_owned(), Arc::new(clip))]);
        let settings = AnimatorSettings {
            clips: vec!["0.aanim".into()],
            ..settings
        };
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_animators(&BTreeMap::from([(1, settings)]), &clips)
        })
        .unwrap();
        let mut far = 0.0f32;
        for _ in 0..60 {
            steps(&mut game, 1);
            far = far.max(at(&game, 1).z.abs());
        }
        far
    };
    let goal = || channel("root/control-toe", [0.0, 0.62, 0.0]);
    let hips = |ways| channel("root/hips", ways);
    let weighted = || AnimatorSettings {
        weighted: ["root/hips", "root/hips/spine", "root/hips/spine/head"]
            .map(String::from)
            .to_vec(),
        ..moved()
    };
    for settings in [moved, weighted] {
        // On the spot, with the hips swaying.
        assert_eq!(run(vec![goal(), hips([0.0, 0.1, 0.0])], settings()), 0.0);
        // A real dash.
        let far = run(vec![goal(), hips([0.0, 1.0, 2.0])], settings());
        assert!((far - 2.0).abs() < 0.1, "{far}");
        let far = run(vec![goal(), channel("root", [0.0, 1.0, 2.0])], settings());
        assert!((far - 2.0).abs() < 0.1, "{far}");
    }
    // The bone that is chosen, by its name, and one that is not there.
    let chosen = |bone: &str| AnimatorSettings {
        root_bone: Some(bone.into()),
        ..moved()
    };
    let far = run(vec![goal()], chosen("control-toe"));
    assert!((far - 0.62).abs() < 0.05, "{far}");
    assert_eq!(run(vec![hips([0.0, 1.0, 2.0])], chosen("root")), 0.0);
    assert!(run(vec![hips([0.0, 1.0, 2.0])], chosen("tail")) > 1.5);
    assert!(chosen(" ").validate().is_err());
}

/// Bones are on their way between two ticks where somebody looks, and where
/// they are at the tick where nobody does.
#[test]
fn bones_out_of_sight_go_from_tick_to_tick() {
    use glam::Mat4;
    let project = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0);
    let there = project * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 9.0), Vec3::ZERO, Vec3::Y);
    let away =
        project * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 9.0), Vec3::new(0.0, 0.0, 20.0), Vec3::Y);
    let code = "fn update(ctx) { ctx.x += 0.06; }";
    let mut game = animated(
        vec![clip("Walk", 1.0, 1.0)],
        AnimatorSettings::default(),
        code,
    );
    game.set_smooth(true);
    let tick = 1.0 / 60.0;
    for (view, still) in [(None, false), (Some(there), false), (Some(away), true)] {
        game.set_view(view);
        steps(&mut game, 2);
        let seen = [0.25, 0.75].map(|share| {
            game.frame(share, 0.004).unwrap();
            (at(&game, 1).x, at(&game, 2))
        });
        let (first, last) = (seen[0], seen[1]);
        // The character itself is on its way in any case, with its bones.
        assert!((last.0 - first.0 - 0.03).abs() < 1e-4, "{first:?} {last:?}");
        assert!((last.1.x - last.0).abs() < 1e-5);
        let went = last.1.z - first.1.z;
        let wanted = if still { 0.0 } else { tick / 2.0 };
        assert!((went - wanted).abs() < 1e-4, "{view:?}: {went}");
    }
}
