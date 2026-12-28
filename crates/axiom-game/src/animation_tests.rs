//! What scripts do with Animators and hear of them.
use crate::animators::AnimatorSettings;
use crate::script_tests::*;
use crate::*;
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
