//! Reflect the headless mixer without exposing arbitrary file or device access.
use crate::{Command, Listener, Mixer, Source};
use axiom_core::{Error, Plugin, PluginContext, Result, Services};
use serde::Deserialize;
use serde_json::{json, Value};

fn mixer(services: &mut Services) -> Result<&mut Mixer> {
    services
        .get_mut::<Mixer>()
        .ok_or_else(|| Error("missing audio mixer".into()))
}

fn parse<T: serde::de::DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|e| Error(e.to_string()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Play {
    slot: usize,
    clip: usize,
    #[serde(default)]
    source: Source,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSource {
    slot: usize,
    source: Source,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    slot: usize,
}

fn source_schema() -> Value {
    json!({"type":"object","additionalProperties":false,
    "required":["position","gain","range","looping"],"properties":{
        "position":{"anyOf":[{"type":"null"},{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3}]},
        "gain":{"type":"number","minimum":0,"maximum":1},
        "range":{"type":"number","minimum":0.1,"maximum":1000},
        "looping":{"type":"boolean"}
    }})
}

pub struct AudioPlugin;

impl Plugin for AudioPlugin {
    fn name(&self) -> &'static str {
        "audio"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(Mixer::default())?;
        let ok = json!({"type":"object","properties":{"ok":{"const":true}},"required":["ok"],"additionalProperties":false});
        context.read_command("status", "Inspect headless mixer state.", json!({"type":"object","additionalProperties":false}),
            json!({"type":"object","required":["sample_rate","clips","active_voices","master","listener"]}),
            |services, input| {
                if !input.as_object().is_some_and(|object| object.is_empty()) {
                    return Err(Error("expected empty object".into()));
                }
                let mixer = services.get::<Mixer>().ok_or_else(|| Error("missing audio mixer".into()))?;
                Ok(json!({"sample_rate":mixer.sample_rate(),"clips":mixer.clip_count(),"active_voices":mixer.active_voices(),"master":mixer.master(),"listener":mixer.listener()}))
            })?;
        context.command(
            "master",
            "Set master gain.",
            json!({"type":"number","minimum":0,"maximum":1}),
            ok.clone(),
            |services, input| {
                mixer(services)?.apply(Command::Master(parse(input)?))?;
                Ok(json!({"ok":true}))
            },
        )?;
        context.command(
            "listener",
            "Set listener position and right axis.",
            json!({"type":"object","additionalProperties":false,
            "required":["position","right"],"properties":{
                "position":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3},
                "right":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3}}}),
            ok.clone(),
            |services, input| {
                mixer(services)?.apply(Command::Listener(parse::<Listener>(input)?))?;
                Ok(json!({"ok":true}))
            },
        )?;
        context.command("play", "Start a host-registered clip in a voice slot, replacing its prior voice.",
            json!({"type":"object","additionalProperties":false,"required":["slot","clip"],"properties":{
                "slot":{"type":"integer","minimum":0,"maximum":31},"clip":{"type":"integer","minimum":0,"maximum":31},"source":source_schema()}}), ok.clone(),
            |services, input| {
                let play: Play = parse(input)?;
                mixer(services)?.apply(Command::Play { slot:play.slot,clip:play.clip,source:play.source })?;
                Ok(json!({"ok":true}))
            })?;
        context.command("source", "Update the source of an active voice.",
            json!({"type":"object","additionalProperties":false,"required":["slot","source"],"properties":{
                "slot":{"type":"integer","minimum":0,"maximum":31},"source":source_schema()}}), ok.clone(),
            |services, input| {
                let update: UpdateSource = parse(input)?;
                mixer(services)?.apply(Command::Source {slot:update.slot,source:update.source})?;
                Ok(json!({"ok":true}))
            })?;
        context.command("stop", "Stop a voice slot.",
            json!({"type":"object","additionalProperties":false,"required":["slot"],"properties":{"slot":{"type":"integer","minimum":0,"maximum":31}}}), ok,
            |services, input| {
                let slot: Slot = parse(input)?;
                mixer(services)?.apply(Command::Stop {slot:slot.slot})?;
                Ok(json!({"ok":true}))
            })?;
        context.command("advance", "Advance 1..4096 headless stereo frames and report channel peaks, without sending sound to a device.",
            json!({"type":"integer","minimum":1,"maximum":4096}),json!({"type":"object","required":["frames","peak","active_voices"]}),
            |services, input| {
                let frames: usize = parse(input)?;
                if !(1..=4096).contains(&frames) {
                    return Err(Error("invalid audio frame count".into()));
                }
                let mixer = mixer(services)?;
                let mut peak = [0.0f32; 2];
                for _ in 0..frames {
                    let frame = mixer.next_frame();
                    for i in 0..2 { peak[i] = peak[i].max(frame[i].abs()); }
                }
                Ok(json!({"frames":frames,"peak":peak,"active_voices":mixer.active_voices()}))
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Clip;
    use axiom_core::Engine;

    #[test]
    fn reflected_audio_uses_same_mixer_and_validates() {
        let mut engine = Engine::new();
        engine.add(AudioPlugin).unwrap();
        let mixer = engine.services_mut().get_mut::<Mixer>().unwrap();
        mixer
            .add_clip(Clip::tone(48000, 440.0, 0.02).unwrap())
            .unwrap();
        engine
            .invoke("audio.play", json!({"slot":0,"clip":0}))
            .unwrap();
        assert_eq!(
            engine.invoke("audio.status", json!({})).unwrap()["active_voices"],
            1
        );
        assert!(engine.invoke("audio.advance", json!(4097)).is_err());
        let report = engine.invoke("audio.advance", json!(1024)).unwrap();
        assert!(report["peak"][0].as_f64().unwrap() > 0.0);
        assert_eq!(report["active_voices"], 0);
        assert!(engine.invoke("audio.master", json!(2)).is_err());
    }
}
