//! Every component goes on every object, as in Unity. What is refused stands
//! in [`refused`], so that no new refusal comes unnoticed.
use super::*;
use axiom_game::ColliderShape;
use axiom_project::{
    ConstraintKind, EffectKind, EventComponentKind, NavComponentKind, PhysicsKind,
    PlayerComponentKind, Repeatable, UiComponentKind,
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    Camera,
    Light,
    Collider(ColliderShape),
    Rigidbody,
    Audio,
    /// Listener, zones and filters.
    Sound(&'static str),
    Particles,
    Animator,
    Animation,
    Mesh(&'static str),
    Physics(PhysicsKind),
    Effect(EffectKind),
    Event(EventComponentKind),
    Nav(NavComponentKind),
    Constraint(ConstraintKind),
    Ui(UiComponentKind),
    Player(PlayerComponentKind),
}

fn parts() -> Vec<Part> {
    use ColliderShape as Shape;
    let mut all = vec![
        Part::Camera,
        Part::Light,
        Part::Rigidbody,
        Part::Audio,
        Part::Particles,
        Part::Animator,
        Part::Animation,
        Part::Mesh("mesh_filter"),
        Part::Mesh("mesh_renderer"),
    ];
    all.extend(
        [
            Shape::Box,
            Shape::Sphere,
            Shape::Capsule,
            Shape::Mesh,
            Shape::Terrain,
        ]
        .map(Part::Collider),
    );
    let sounds = [
        "listener",
        "reverb_zone",
        "chorus",
        "distortion",
        "echo",
        "high_pass",
        "low_pass",
        "reverb",
    ];
    all.extend(sounds.map(Part::Sound));
    all.extend(PhysicsKind::ALL.map(Part::Physics));
    all.extend(EffectKind::ALL.map(Part::Effect));
    all.extend(EventComponentKind::ALL.map(Part::Event));
    all.extend(NavComponentKind::ALL.map(Part::Nav));
    all.extend(ConstraintKind::ALL.map(Part::Constraint));
    all.extend(UiComponentKind::ALL.map(Part::Ui));
    all.extend(PlayerComponentKind::ALL.map(Part::Player));
    all
}

/// As the commands of the Add Component window do it.
fn add(session: &mut ProjectSession, id: u32, part: Part) -> Result<()> {
    match part {
        Part::Camera => session.add_camera(&[id]),
        Part::Light => session.add_repeatable(&[id], Repeatable::Light, |s, id| s.add_light(&[id])),
        Part::Collider(shape) => crate::authoring::colliders::add_all(session, &[id], shape),
        Part::Rigidbody => crate::authoring::colliders::add_rigidbody(session, id),
        Part::Audio => session.add_repeatable(&[id], Repeatable::Audio, |s, id| {
            s.set_audio(id, Some(Default::default()))
        }),
        Part::Sound(kind) => session.set_audio_component(&[id], kind, true),
        Part::Particles => session.add_repeatable(&[id], Repeatable::Particles, |s, id| {
            s.set_particles(id, Some(Default::default()))
        }),
        Part::Animator => match session.project().animators.components.contains_key(&id) {
            true => Err(Error("the object already has an Animator".into())),
            false => session.set_animator(id, Some(Default::default())),
        },
        Part::Animation => session.add_animation(&[id]),
        Part::Mesh(kind) => session.add_mesh_component(&[id], kind),
        Part::Physics(kind) => match Repeatable::physics(kind) {
            Some(all) => session.add_repeatable(&[id], all, |s, id| s.add_physics(&[id], kind)),
            None => session.add_physics(&[id], kind),
        },
        Part::Effect(kind) => {
            match Repeatable::effect(kind).filter(|_| kind != EffectKind::Terrain) {
                Some(all) => session.add_repeatable(&[id], all, |s, id| s.add_effect(&[id], kind)),
                None => session.add_effect(&[id], kind),
            }
        }
        Part::Event(kind) => session.add_event_component(&[id], kind),
        Part::Nav(kind) => match Repeatable::navigation(kind) {
            Some(all) => {
                session.add_repeatable(&[id], all, |s, id| s.add_nav_component(&[id], kind))
            }
            None => session.add_nav_component(&[id], kind),
        },
        Part::Constraint(kind) => {
            let all = Repeatable::constraint(kind);
            session.add_repeatable(&[id], all, |s, id| s.add_constraint(&[id], kind))
        }
        Part::Ui(kind) => match Repeatable::ui(kind) {
            Some(all) => {
                session.add_repeatable(&[id], all, |s, id| s.add_ui_component(&[id], kind))
            }
            None => session.add_ui_component(&[id], kind),
        },
        Part::Player(kind) => session.add_player_component(&[id], kind),
    }
}

/// Why `then` does not go on an object with `first`, if it does not.
fn refused(object: &str, first: Option<Part>, then: Part) -> Option<&'static str> {
    use PhysicsKind as P;
    let ground = object == "terrain" || first == Some(Part::Effect(EffectKind::Terrain));
    let has_mesh = ground || object == "cube";
    let pair =
        |a: Part, b: Part| (first == Some(a) && then == b) || (first == Some(b) && then == a);
    match then {
        Part::Collider(ColliderShape::Terrain) if !ground => return Some("needs a Terrain"),
        Part::Effect(EffectKind::Terrain) if ground => return Some("one Terrain"),
        Part::Camera if object == "camera" => return Some("one Camera"),
        Part::Mesh(_) if has_mesh => return Some("one mesh"),
        // It came with its Canvas.
        Part::Event(EventComponentKind::EventSystem | EventComponentKind::InputModule)
            if object == "canvas" =>
        {
            return Some("one Event System in a scene")
        }
        Part::Ui(UiComponentKind::Canvas | UiComponentKind::RectTransform)
        | Part::Ui(UiComponentKind::CanvasScaler)
        | Part::Event(EventComponentKind::GraphicRaycaster)
            if object == "canvas" =>
        {
            return Some("one of each on a Canvas")
        }
        _ => {}
    }
    let group = |part: Part| {
        use UiComponentKind as U;
        matches!(
            part,
            Part::Ui(U::HorizontalLayoutGroup | U::VerticalLayoutGroup | U::GridLayoutGroup)
        )
    };
    // Unity has one of these on an object as well.
    let graphic = |part: Part| {
        use UiComponentKind as U;
        matches!(part, Part::Ui(U::Image | U::RawImage | U::Text))
    };
    let control = |part: Part| {
        use UiComponentKind as U;
        matches!(
            part,
            Part::Ui(
                U::Selectable
                    | U::Button
                    | U::Toggle
                    | U::Slider
                    | U::Scrollbar
                    | U::Dropdown
                    | U::InputField
            )
        )
    };
    for (alike, why) in [
        (&group as &dyn Fn(Part) -> bool, "one layout group"),
        (&graphic, "one graphic"),
        (&control, "one control"),
    ] {
        if first.is_some_and(alike) && alike(then) {
            return Some(why);
        }
    }
    if pair(
        Part::Physics(P::CharacterController),
        Part::Physics(P::ArticulationBody),
    ) {
        return Some("two bodies");
    }
    None
}

struct Bench(PathBuf);

impl Bench {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("axiom-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn object(session: &mut ProjectSession, kind: &str) -> u32 {
    session.request_add_object(None);
    let request = session.take_add_request().unwrap();
    let made = match kind {
        "cube" => ObjectType::Mesh(axiom_assets::builtin::Primitive::Cube),
        "camera" => ObjectType::Camera,
        "canvas" => ObjectType::Canvas,
        _ => ObjectType::Empty,
    };
    let id = session.add_object(request, made).unwrap();
    if kind == "terrain" {
        session.add_effect(&[id], EffectKind::Terrain).unwrap();
    }
    id
}

fn text(session: &ProjectSession) -> String {
    serde_json::to_string(session.project()).unwrap()
}

/// Save, read again and play what the session holds.
fn plays(session: &ProjectSession) -> Result<()> {
    let text = text(session);
    let project: Project = serde_json::from_str(&text).unwrap();
    assert_eq!(serde_json::to_string(&project).unwrap(), text);
    let playable = project.for_play(session.root())?;
    let mut game = playable.project.start_portable_game(session.root())?;
    for _ in 0..3 {
        game.advance(axiom_game::FIXED_DT)?;
    }
    game.shutdown()
}

#[test]
fn every_component_goes_on_every_object() {
    let bench = Bench::new("together-objects");
    let mut wrong = Vec::new();
    for kind in ["empty", "cube", "camera", "canvas", "terrain"] {
        for part in parts() {
            let mut session = ProjectSession::new(&bench.0).unwrap();
            let id = object(&mut session, kind);
            let before = text(&session);
            let added = add(&mut session, id, part);
            match (added, refused(kind, None, part)) {
                (Ok(()), None) => {
                    // A Terrain is too much for a Cloth, and that is told.
                    let heavy = kind == "terrain" && part == Part::Physics(PhysicsKind::Cloth);
                    let played = plays(&session);
                    if heavy {
                        assert!(played.unwrap_err().0.contains("at most 4096 vertices"));
                    } else if let Err(error) = played {
                        wrong.push(format!("{kind} + {part:?} does not play: {error}"));
                    }
                    // One step back, whatever came with it.
                    assert!(session.undo().unwrap());
                    assert!(text(&session) == before, "{kind} + {part:?}");
                }
                (Err(_), Some(_)) => assert!(text(&session) == before),
                (Ok(()), Some(why)) => wrong.push(format!("{kind} + {part:?} goes, not {why}")),
                (Err(error), None) => wrong.push(format!("{kind} + {part:?}: {error}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_two_components_go_together() {
    let bench = Bench::new("together-pairs");
    let mut wrong = Vec::new();
    let mut session = ProjectSession::new(&bench.0).unwrap();
    let id = object(&mut session, "cube");
    for first in parts() {
        if add(&mut session, id, first).is_err() {
            continue;
        }
        for then in parts().into_iter().filter(|then| *then != first) {
            let added = add(&mut session, id, then);
            // Some bring another one with them.
            let brought = added
                .as_ref()
                .err()
                .is_some_and(|error| error.0.contains("already"));
            match (&added, refused("cube", Some(first), then)) {
                (Ok(()), None) => {
                    let checked = session.project().validated_scene();
                    if let Err(error) = checked.and_then(|_| match_playing(&session, first, then)) {
                        wrong.push(format!("{first:?} + {then:?} does not play: {error}"));
                    }
                }
                (Err(_), Some(_)) => {}
                (Err(_), None) if brought => {}
                (Ok(()), Some(why)) => wrong.push(format!("{first:?} + {then:?} goes, not {why}")),
                (Err(error), None) => wrong.push(format!("{first:?} + {then:?}: {error}")),
            }
            if added.is_ok() {
                session.undo().unwrap();
            }
        }
        session.undo().unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Pairs that share something in the game are played too.
fn match_playing(session: &ProjectSession, first: Part, then: Part) -> Result<()> {
    let shares = |part: Part| {
        !matches!(
            part,
            Part::Ui(_) | Part::Sound(_) | Part::Constraint(_) | Part::Player(_)
        )
    };
    match shares(first) && shares(then) {
        true => plays(session),
        false => Ok(()),
    }
}

/// A cube that shines, sees, falls and sounds: added, copied, made a prefab,
/// saved, read and played; without its mesh the rest stays.
#[test]
fn a_cube_with_a_camera_a_light_a_rigidbody_and_a_sound() {
    let bench = Bench::new("together-cube");
    let mut session = ProjectSession::new(&bench.0).unwrap();
    let id = object(&mut session, "cube");
    for part in [Part::Camera, Part::Light, Part::Rigidbody, Part::Audio] {
        add(&mut session, id, part).unwrap();
    }
    assert!(!session.project().empty_nodes.contains(&id));
    let clip = session.project().export_objects(&[id]).unwrap();
    let under = axiom_project::PasteTarget::Under(None);
    let (copied, roots) = session.project().stage_paste(&clip, under).unwrap();
    let whole = |project: &Project, id: u32| {
        project.cameras.components.contains_key(&id)
            && project.lights.components.contains_key(&id)
            && project.audio.components.contains_key(&id)
            && project.collider(id).is_some_and(|body| body.dynamic)
    };
    assert!(whole(&copied, id) && whole(&copied, roots[0]));
    let path = bench.0.join("all.ascene");
    session.save_new(&path).unwrap();
    session.open(&path, &bench.0).unwrap();
    assert!(whole(session.project(), id));
    plays(&session).unwrap();
    session.set_mesh(id, None).unwrap();
    assert!(whole(session.project(), id));
    assert!(session.project().empty_nodes.contains(&id));
    plays(&session).unwrap();
    session.undo().unwrap();
    assert!(!session.project().empty_nodes.contains(&id));
}

#[test]
fn a_raycaster_brings_its_camera_and_a_controller_goes_with_its_colliders() {
    let bench = Bench::new("together-more");
    let mut session = ProjectSession::new(&bench.0).unwrap();
    let id = object(&mut session, "empty");
    let caster = Part::Event(EventComponentKind::PhysicsRaycaster);
    add(&mut session, id, caster).unwrap();
    assert_eq!(session.project().cameras.main, Some(id));
    session.undo().unwrap();
    assert!(session.project().cameras.components.is_empty());
    // The Rigidbody of a character has its size.
    add(
        &mut session,
        id,
        Part::Physics(PhysicsKind::CharacterController),
    )
    .unwrap();
    add(&mut session, id, Part::Rigidbody).unwrap();
    let body = session.project().collider(id).unwrap();
    assert_eq!(body.shape, ColliderShape::Capsule);
    plays(&session).unwrap();
}
