//! Headless animation control. The Scene service remains the authored base.
use crate::{blend_pose, Clip, Player, MAX_KEYS, MAX_TRACKS};
use axiom_core::{Error, Plugin, PluginContext, Result, Services};
use axiom_scene::{Scene, MAX_NODES};
use serde::Deserialize;
use serde_json::{json, Value};

const PAGE_SIZE: usize = 64;

#[derive(Default)]
struct State(Option<Player>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    offset: usize,
    #[serde(default = "page_size")]
    limit: usize,
    #[serde(default)]
    time: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlendRequest {
    clip: Clip,
    #[serde(default)]
    time_a: Option<f32>,
    time_b: f32,
    weight: f32,
    #[serde(default)]
    offset: usize,
    #[serde(default = "page_size")]
    limit: usize,
}

fn page_size() -> usize {
    PAGE_SIZE
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Play,
    Pause,
    Stop,
    Seek { time: f32 },
    Advance { seconds: f32 },
    Speed { speed: f32 },
    Loop { enabled: bool },
}

fn decode<T: serde::de::DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|error| Error(error.to_string()))
}

fn empty(input: &Value) -> Result<()> {
    if input.as_object().is_some_and(|object| object.is_empty()) {
        Ok(())
    } else {
        Err(Error("expected empty object".into()))
    }
}

fn scene(services: &Services) -> Result<&Scene> {
    services
        .get::<Scene>()
        .ok_or_else(|| Error("missing scene".into()))
}

fn state(services: &Services) -> Result<&State> {
    services
        .get::<State>()
        .ok_or_else(|| Error("missing animation state".into()))
}

fn player(services: &Services) -> Result<&Player> {
    state(services)?
        .0
        .as_ref()
        .ok_or_else(|| Error("no animation clip loaded".into()))
}

fn status(state: &State) -> Value {
    match &state.0 {
        Some(player) => json!({
            "name":player.clip().name,"duration":player.clip().duration,
            "time":player.time(),"speed":player.speed(),"looping":player.looping(),
            "playing":player.playing(),"tracks":player.clip().tracks.len()
        }),
        None => Value::Null,
    }
}

fn apply(services: &mut Services, operation: Operation) -> Result<Value> {
    // Candidate validation prevents failed playback edits from changing state.
    let mut next = player(services)?.clone();
    match operation {
        Operation::Play => next.play(),
        Operation::Pause => next.pause(),
        Operation::Stop => next.stop(),
        Operation::Seek { time } => next.seek(time)?,
        Operation::Advance { seconds } => next.advance(seconds)?,
        Operation::Speed { speed } => next.set_speed(speed)?,
        Operation::Loop { enabled } => next.set_looping(enabled),
    }
    next.pose(scene(services)?)?;
    let state = services.get_mut::<State>().expect("registered animation");
    state.0 = Some(next);
    Ok(status(state))
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}

fn number(min: f32, max: f32) -> Value {
    json!({"type":"number","minimum":min,"maximum":max})
}

fn clip_schema() -> Value {
    let v = json!({"type":"array","minItems":3,"maxItems":3,"items":number(-1e6,1e6)});
    let transform = object(
        json!({"translation":v,"rotation":v,"scale":axiom_scene::scale_schema()}),
        &["translation", "rotation", "scale"],
    );
    let key = object(
        json!({"time":number(0.0,600.0),"transform":transform}),
        &["time", "transform"],
    );
    let track = object(
        json!({"node":{"type":"integer","minimum":1,"maximum":u32::MAX},"interpolation":{"enum":["step","linear"]},"keys":{"type":"array","minItems":1,"maxItems":MAX_KEYS,"items":key}}),
        &["node", "keys"],
    );
    object(
        json!({"version":{"enum":[1,2]},"name":{"type":"string","minLength":1,"maxLength":128},"duration":number(0.01,600.0),"tracks":{"type":"array","minItems":1,"maxItems":MAX_TRACKS,"items":track}}),
        &["version", "name", "duration", "tracks"],
    )
}

fn status_schema() -> Value {
    json!({"anyOf":[{"type":"null"},object(json!({
        "name":{"type":"string"},"duration":number(0.01,600.0),"time":number(0.0,600.0),
        "speed":number(-4.0,4.0),"looping":{"type":"boolean"},"playing":{"type":"boolean"},
        "tracks":{"type":"integer","minimum":1,"maximum":MAX_TRACKS}
    }),&["name","duration","time","speed","looping","playing","tracks"])]})
}

pub struct AnimationPlugin;

impl Plugin for AnimationPlugin {
    fn name(&self) -> &'static str {
        "animation"
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &["scene"]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(State::default())?;
        context.command("set_clip","Replace the active transform clip after validation against the authored scene. Resets playback.",clip_schema(),status_schema(),|services,input| {
            let clip: Clip = decode(input)?;
            let player = Player::new(clip,scene(services)?)?;
            let state = services.get_mut::<State>().expect("registered animation");
            state.0 = Some(player);
            Ok(status(state))
        })?;
        context.command(
            "clear",
            "Remove the active clip, even if its targets no longer exist.",
            object(json!({}), &[]),
            status_schema(),
            |services, input| {
                empty(&input)?;
                services.get_mut::<State>().expect("registered animation").0 = None;
                Ok(Value::Null)
            },
        )?;
        context.read_command(
            "status",
            "Read playback state, or null if no clip is loaded.",
            object(json!({}), &[]),
            status_schema(),
            |services, input| {
                empty(&input)?;
                Ok(status(state(services)?))
            },
        )?;
        context.read_command(
            "clip",
            "Export the current clip definition, or null.",
            object(json!({}), &[]),
            json!({"anyOf":[clip_schema(),{"type":"null"}]}),
            |services, input| {
                empty(&input)?;
                Ok(json!(state(services)?.0.as_ref().map(Player::clip)))
            },
        )?;
        let mut operations = Vec::new();
        for name in ["play", "pause", "stop"] {
            operations.push(object(json!({"type":{"const":name}}), &["type"]));
        }
        operations.extend([
            object(
                json!({"type":{"const":"seek"},"time":number(0.0,600.0)}),
                &["type", "time"],
            ),
            object(
                json!({"type":{"const":"advance"},"seconds":number(0.0,60.0)}),
                &["type", "seconds"],
            ),
            object(
                json!({"type":{"const":"speed"},"speed":number(-4.0,4.0)}),
                &["type", "speed"],
            ),
            object(
                json!({"type":{"const":"loop"},"enabled":{"type":"boolean"}}),
                &["type", "enabled"],
            ),
        ]);
        context.command("control","Apply one playback operation and validate the resulting pose before committing. Time advances only on explicit advance.",json!({"oneOf":operations}),status_schema(),|services,input| apply(services,decode(input)?))?;
        context.read_command("pose","Sample current or explicit clip time without mutating playback or scene. Returns a page of nodes and column-major world matrices.",object(json!({
            "time":number(0.0,600.0),"offset":{"type":"integer","minimum":0,"maximum":MAX_NODES},"limit":{"type":"integer","minimum":1,"maximum":PAGE_SIZE}
        }),&[]),object(json!({
            "time":{"type":"number"},"offset":{"type":"integer"},"total":{"type":"integer"},"nodes":{"type":"array","maxItems":PAGE_SIZE,"items":{"type":"object","required":["id","transform","world_matrix"]}}
        }),&["time","offset","total","nodes"]),|services,input| {
            let page: Page = decode(input)?;
            if page.offset > MAX_NODES || !(1..=PAGE_SIZE).contains(&page.limit) {
                return Err(Error("invalid animation pose page".into()));
            }
            let player = player(services)?;
            let time = page.time.unwrap_or_else(|| player.time());
            let pose = player.sample_at(scene(services)?,time)?;
            let nodes: Vec<_> = pose.iter().skip(page.offset).take(page.limit).map(|(node,matrix)|json!({"id":node.id,"transform":node.transform,"world_matrix":matrix.to_cols_array_2d()})).collect();
            Ok(json!({"time":time,"offset":page.offset,"total":pose.document().nodes.len(),"nodes":nodes}))
        })?;
        context.read_command("blend_pose","Blend the active clip with a supplied second clip, using independent sample times and a weight from zero to one. Read-only, returns a page of the validated pose.",
            object(json!({"clip":clip_schema(),"time_a":number(0.0,600.0),"time_b":number(0.0,600.0),"weight":number(0.0,1.0),"offset":{"type":"integer","minimum":0,"maximum":MAX_NODES},"limit":{"type":"integer","minimum":1,"maximum":PAGE_SIZE}}),&["clip","time_b","weight"]),
            object(json!({"time_a":{"type":"number"},"time_b":{"type":"number"},"weight":number(0.0,1.0),"offset":{"type":"integer"},"total":{"type":"integer"},"nodes":{"type":"array","maxItems":PAGE_SIZE,"items":{"type":"object","required":["id","transform","world_matrix"]}}}),&["time_a","time_b","weight","offset","total","nodes"]),
            |services,input| {
                let request: BlendRequest = decode(input)?;
                if request.offset > MAX_NODES || !(1..=PAGE_SIZE).contains(&request.limit) {
                    return Err(Error("invalid animation pose page".into()));
                }
                let scene = scene(services)?;
                let a = player(services)?;
                let b = Player::new(request.clip, scene)?;
                let time_a = request.time_a.unwrap_or_else(|| a.time());
                let pose = blend_pose(scene,a,time_a,&b,request.time_b,request.weight)?;
                let nodes: Vec<_> = pose.iter().skip(request.offset).take(request.limit).map(|(node,matrix)|json!({"id":node.id,"transform":node.transform,"world_matrix":matrix.to_cols_array_2d()})).collect();
                Ok(json!({"time_a":time_a,"time_b":request.time_b,"weight":request.weight,"offset":request.offset,"total":pose.document().nodes.len(),"nodes":nodes}))
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;
    use axiom_scene::ScenePlugin;

    fn fixture() -> Engine {
        let mut engine = Engine::new();
        assert!(engine.add(AnimationPlugin).is_err());
        engine
            .add(ScenePlugin)
            .unwrap()
            .add(AnimationPlugin)
            .unwrap();
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/animation.json")).unwrap();
        engine
            .invoke("scene.replace", json!(scene.document()))
            .unwrap();
        let clip =
            Clip::from_json(include_bytes!("../../../testdata/animations/demo.json")).unwrap();
        engine.invoke("animation.set_clip", json!(clip)).unwrap();
        engine
    }

    #[test]
    fn reflected_blend_is_read_only_and_matches_native_pose() {
        let engine = fixture();
        let before = engine.observe("animation.status", json!({})).unwrap();
        let scene = engine.observe("scene.export", json!({})).unwrap();
        let clip = engine.observe("animation.clip", json!({})).unwrap();
        let page = engine
            .observe(
                "animation.blend_pose",
                json!({"clip":clip,"time_b":1,"weight":0.5,"offset":1,"limit":1}),
            )
            .unwrap();
        assert_eq!(page["nodes"][0]["id"], 2);
        let x = page["nodes"][0]["world_matrix"][3][0].as_f64().unwrap();
        assert!((x - 3.0 * std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!(engine
            .observe(
                "animation.blend_pose",
                json!({"clip":clip,"time_b":1,"weight":2})
            )
            .is_err());
        assert_eq!(
            engine.observe("animation.status", json!({})).unwrap(),
            before
        );
        assert_eq!(engine.observe("scene.export", json!({})).unwrap(), scene);
    }

    #[test]
    fn sample_is_read_only_and_resolves_hierarchy() {
        let engine = fixture();
        let before = engine.observe("scene.export", json!({})).unwrap();
        let status = engine.observe("animation.status", json!({})).unwrap();
        let page = engine
            .observe("animation.pose", json!({"time":1,"offset":1,"limit":1}))
            .unwrap();
        assert_eq!(page["total"], 4);
        assert_eq!(page["nodes"][0]["id"], 2);
        let world = &page["nodes"][0]["world_matrix"][3];
        assert!(world[0].as_f64().unwrap().abs() < 1e-5);
        assert!((world[2].as_f64().unwrap() + 3.0).abs() < 1e-5);
        assert_eq!(engine.observe("scene.export", json!({})).unwrap(), before);
        assert_eq!(
            engine.observe("animation.status", json!({})).unwrap(),
            status
        );
        assert!(engine
            .observe("animation.pose", json!({"limit":65}))
            .is_err());
    }

    #[test]
    fn playback_is_explicit_and_invalid_operations_atomic() {
        let mut engine = fixture();
        engine
            .invoke("animation.control", json!({"type":"play"}))
            .unwrap();
        let status = engine
            .invoke("animation.control", json!({"type":"advance","seconds":1.5}))
            .unwrap();
        assert_eq!(status["time"], 1.5);
        assert!(engine
            .invoke("animation.control", json!({"type":"seek","time":99}))
            .is_err());
        assert!(engine
            .invoke("animation.control", json!({"type":"speed","speed":9}))
            .is_err());
        assert!(engine
            .observe("animation.control", json!({"type":"stop"}))
            .is_err());
        assert_eq!(
            engine.observe("animation.status", json!({})).unwrap(),
            status
        );
        engine
            .invoke("animation.control", json!({"type":"pause"}))
            .unwrap();
        let result = engine
            .invoke("animation.control", json!({"type":"advance","seconds":1}))
            .unwrap();
        assert_eq!(result["time"], 1.5);
    }

    #[test]
    fn changed_scene_rejects_pose_and_control_but_clear_recovers() {
        let mut engine = fixture();
        let before = engine.observe("animation.status", json!({})).unwrap();
        engine
            .invoke("scene.replace", json!({"version":1,"nodes":[]}))
            .unwrap();
        assert!(engine.observe("animation.pose", json!({})).is_err());
        assert!(engine
            .invoke("animation.control", json!({"type":"seek","time":1}))
            .is_err());
        assert_eq!(
            engine.observe("animation.status", json!({})).unwrap(),
            before
        );
        let clip = engine.observe("animation.clip", json!({})).unwrap();
        assert!(engine.invoke("animation.set_clip", clip).is_err());
        engine.invoke("animation.clear", json!({})).unwrap();
        assert!(engine
            .observe("animation.status", json!({}))
            .unwrap()
            .is_null());
    }
}
