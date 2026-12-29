//! Components by the names Add Component shows, with their settings as one
//! JSON object: what scripts add, read and remove while the game runs.
use crate::{Project, ScriptComponent};
use axiom_core::{Error, Result};
use axiom_game::growth::Kind;
use axiom_game::{
    constraints::ConstraintKind, effects::EffectKind, events::EventComponentKind,
    navigation::NavComponentKind, physics::PhysicsKind, players::PlayerComponentKind,
    ui::UiComponentKind, BodySpec, ColliderShape, CollisionFilter,
};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Name {
    Collider(ColliderShape),
    Rigidbody,
    Light,
    Camera,
    AudioSource,
    Particles,
    Animator,
    Physics(PhysicsKind),
    Navigation(NavComponentKind),
    Constraint(ConstraintKind),
    Effect(EffectKind),
    Event(EventComponentKind),
    Player(PlayerComponentKind),
    Ui(UiComponentKind),
    Script(String),
}

impl Name {
    pub fn parse(name: &str) -> Result<Self> {
        let name = name.trim();
        if name.ends_with(".rhai") {
            return Ok(Self::Script(name.to_owned()));
        }
        // "BoxCollider", "Box Collider" and "box_collider" are one name.
        let plain = |text: &str| -> String {
            text.chars()
                .filter(|letter| letter.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let wanted = plain(name);
        let is = |title: &str| plain(title) == wanted;
        let found = match wanted.as_str() {
            "boxcollider" => Some(Self::Collider(ColliderShape::Box)),
            "spherecollider" => Some(Self::Collider(ColliderShape::Sphere)),
            "capsulecollider" => Some(Self::Collider(ColliderShape::Capsule)),
            "meshcollider" => Some(Self::Collider(ColliderShape::Mesh)),
            "rigidbody" => Some(Self::Rigidbody),
            "light" => Some(Self::Light),
            "camera" => Some(Self::Camera),
            "audiosource" => Some(Self::AudioSource),
            "particlesystem" => Some(Self::Particles),
            "animator" => Some(Self::Animator),
            _ => None,
        };
        macro_rules! kinds {
            ($($all:expr => $name:expr),* $(,)?) => {
                None$(.or_else(|| {
                    $all.into_iter().find(|kind| is(kind.title())).map($name)
                }))*
            };
        }
        found
            .or_else(|| {
                kinds!(
                    PhysicsKind::ALL => Self::Physics,
                    NavComponentKind::ALL => Self::Navigation,
                    ConstraintKind::ALL => Self::Constraint,
                    EffectKind::ALL => Self::Effect,
                    EventComponentKind::ALL => Self::Event,
                    PlayerComponentKind::ALL => Self::Player,
                    UiComponentKind::ALL => Self::Ui,
                )
            })
            .ok_or_else(|| Error(format!("there is no component {name:?} to add from code")))
    }

    /// What of a running game it is part of.
    pub fn kind(&self) -> Kind {
        match self {
            Self::Collider(_) | Self::Rigidbody | Self::Physics(_) => Kind::Body,
            Self::Light | Self::Camera => Kind::Look,
            Self::AudioSource => Kind::Sound,
            Self::Particles => Kind::Shown,
            Self::Animator => Kind::Animator,
            Self::Navigation(_) => Kind::Navigation,
            Self::Constraint(_) => Kind::Constraint,
            Self::Effect(_) => Kind::Media,
            Self::Event(_) => Kind::Event,
            Self::Player(_) => Kind::Player,
            Self::Ui(_) => Kind::Ui,
            Self::Script(_) => Kind::Script,
        }
    }
}

fn json_of<T: serde::Serialize>(value: Option<&T>) -> Option<Value> {
    value.and_then(|value| serde_json::to_value(value).ok())
}

fn read<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|error| Error(error.to_string()))
}

/// `changes` over `settings`; both are objects, or `changes` is all.
fn merged(settings: Option<Value>, changes: &Map<String, Value>) -> Value {
    let mut all = match settings {
        Some(Value::Object(all)) => all,
        _ => Map::new(),
    };
    for (key, value) in changes {
        let mut value = value.clone();
        // A colour of a script has four numbers, one of the settings may
        // have three.
        let most = all.get(key).and_then(Value::as_array).map(Vec::len);
        if let (Some(3), Some(list)) = (most, value.as_array_mut()) {
            if list.len() == 4 && list.iter().all(Value::is_number) {
                list.truncate(3);
            }
        } else if let (Some(4), Some(list)) = (most, value.as_array_mut()) {
            if list.len() == 3 && list.iter().all(Value::is_number) {
                list.push(json!(1.0));
            }
        }
        all.insert(key.clone(), value);
    }
    Value::Object(all)
}

impl Project {
    /// The settings of an object's component, None when it has none.
    pub(crate) fn component(&self, id: u32, name: &Name) -> Option<Value> {
        let body = || self.collider(id);
        match name {
            Name::Collider(shape) => {
                let spec = body().filter(|spec| spec.shape == *shape)?;
                let [x, y, z] = spec.half_extents;
                let mut out = json!({
                    "center": spec.collider.center,
                    "friction": spec.physics.friction,
                    "bounciness": spec.physics.bounciness,
                    "friction_combine": spec.physics.friction_combine,
                    "bounce_combine": spec.physics.bounce_combine,
                    "trigger": spec.physics.trigger,
                    "layers": spec.collision.layers,
                    "mask": spec.collision.mask,
                });
                let more = match shape {
                    ColliderShape::Sphere => json!({ "radius": x }),
                    ColliderShape::Capsule => json!({
                        "radius": x, "height": y * 2.0, "direction": spec.collider.direction,
                    }),
                    ColliderShape::Mesh => json!({
                        "mesh": spec.collider.mesh, "convex": spec.collider.convex,
                    }),
                    _ => json!({ "size": [x * 2.0, y * 2.0, z * 2.0] }),
                };
                for (key, value) in more.as_object()? {
                    out[key] = value.clone();
                }
                Some(out)
            }
            Name::Rigidbody => {
                let spec = body().filter(|spec| spec.dynamic)?;
                let mut all = json_of(Some(&spec.physics))?;
                for key in [
                    "friction",
                    "bounciness",
                    "friction_combine",
                    "bounce_combine",
                    "trigger",
                ] {
                    all.as_object_mut()?.remove(key);
                }
                Some(all)
            }
            Name::Light => json_of(self.lights.components.get(&id)),
            Name::Camera => json_of(self.cameras.components.get(&id)),
            Name::AudioSource => json_of(self.audio.components.get(&id)),
            Name::Particles => json_of(self.particles.components.get(&id)),
            Name::Animator => json_of(self.animators.components.get(&id)),
            Name::Physics(kind) => self.physics.get(id, *kind),
            Name::Navigation(kind) => {
                let has = self.navigation.has(id, *kind);
                has.then(|| self.navigation.get(id, *kind))
            }
            Name::Constraint(kind) => {
                let has = self.constraints.has(id, *kind);
                has.then(|| self.constraints.get(id, *kind))
            }
            Name::Effect(kind) => self.effects.get(id, *kind),
            Name::Event(kind) => self.events.get(id, *kind),
            Name::Player(kind) => self.players.get(id, *kind),
            Name::Ui(kind) => self.ui.get(id, *kind),
            Name::Script(path) => {
                let list = self.scripts.get(&id)?;
                let script = list.iter().find(|script| script.path == *path)?;
                json_of(Some(&script.fields))
            }
        }
    }

    /// Give an object a component, change the settings named in `changes`
    /// of the one it has, or take it away (None). Nothing but the values is
    /// checked here. `seen`: scripts gave it a model.
    pub(crate) fn set_component(
        &mut self,
        id: u32,
        name: &Name,
        changes: Option<&Map<String, Value>>,
        seen: bool,
    ) -> Result<()> {
        let now = self.component(id, name);
        if changes.is_none() && now.is_none() {
            return Err(Error("the object has no such component".into()));
        }
        let start = now.or_else(|| match name {
            Name::Light => {
                let kind = changes.and_then(|changes| changes.get("kind").cloned());
                let kind = kind.and_then(|kind| read(kind).ok());
                let kind = kind.unwrap_or(crate::LightKind::Point);
                json_of(Some(&crate::LightSettings::new(kind)))
            }
            Name::Camera => json_of(Some(&crate::CameraSettings::default())),
            Name::AudioSource => json_of(Some(&crate::AudioSourceSettings::default())),
            Name::Particles => json_of(Some(&crate::ParticleSettings::default())),
            Name::Animator => json_of(Some(&crate::AnimatorSettings::default())),
            Name::Constraint(kind) => json_of(Some(
                &axiom_game::constraints::ConstraintSettings::new(*kind),
            )),
            Name::Script(_) | Name::Collider(_) | Name::Rigidbody => None,
            // Every kind of joint starts with settings of its own.
            Name::Physics(kind) => Some(kind.defaults()),
            // The others know what they start with themselves.
            _ if changes.is_some_and(|changes| !changes.is_empty()) => {
                let mut blank = self.clone();
                let made = blank.set_component(id, name, Some(&Map::new()), seen);
                made.ok().and_then(|()| blank.component(id, name))
            }
            _ => None,
        });
        // `loop` is a word of the language of scripts.
        let renamed =
            changes.filter(|own| *name == Name::AudioSource && own.contains_key("looping"));
        let renamed = renamed.cloned().map(|mut own| {
            let looping = own.remove("looping").unwrap_or_default();
            own.insert("loop".into(), looping);
            own
        });
        let changes = renamed.as_ref().or(changes);
        let all = changes.map(|changes| merged(start, changes));
        match name {
            Name::Collider(shape) => return self.set_collider(id, *shape, all),
            Name::Rigidbody => return self.set_rigidbody(id, all, seen),
            Name::Light => match all {
                Some(all) => {
                    let light: crate::LightSettings = read(all)?;
                    light.validate()?;
                    self.lights.components.insert(id, light);
                }
                None => {
                    self.lights.components.remove(&id);
                }
            },
            Name::Camera => match all {
                Some(all) => {
                    let camera: crate::CameraSettings = read(all)?;
                    camera.validate()?;
                    self.cameras.components.insert(id, camera);
                }
                None => {
                    self.cameras.components.remove(&id);
                }
            },
            Name::AudioSource => match all {
                Some(all) => {
                    let audio: crate::AudioSourceSettings = read(all)?;
                    audio.validate()?;
                    self.audio.components.insert(id, audio);
                }
                None => {
                    self.audio.components.remove(&id);
                }
            },
            Name::Particles => match all {
                Some(all) => {
                    let particles: crate::ParticleSettings = read(all)?;
                    particles.validate()?;
                    self.particles.components.insert(id, particles);
                }
                None => {
                    self.particles.components.remove(&id);
                }
            },
            Name::Animator => match all {
                Some(all) => {
                    let animator: crate::AnimatorSettings = read(all)?;
                    animator.validate()?;
                    self.animators.components.insert(id, animator);
                }
                None => {
                    self.animators.components.remove(&id);
                }
            },
            Name::Physics(kind) => {
                let bodies = self.collider(id).is_some_and(|spec| spec.dynamic);
                if all.is_some() && kind.needs_rigidbody() && !bodies {
                    self.set_rigidbody(id, Some(json!({})), seen)?;
                }
                self.physics.set(id, *kind, all)?;
            }
            Name::Navigation(kind) => self.navigation.set(id, *kind, all.map(Some))?,
            Name::Constraint(kind) => self.constraints.set(id, *kind, all.map(Some))?,
            Name::Effect(kind) => self.effects.set(id, *kind, all.map(Some))?,
            Name::Event(kind) => self.events.set(id, *kind, all.map(Some))?,
            Name::Player(kind) => self.players.set(id, *kind, all.map(Some))?,
            Name::Ui(kind) => self.ui.set(id, *kind, all.map(Some))?,
            Name::Script(path) => {
                let list = self.scripts.entry(id).or_default();
                match all {
                    Some(all) => {
                        let fields = read(all)?;
                        match list.iter_mut().find(|script| script.path == *path) {
                            Some(script) => script.fields = fields,
                            None => {
                                let mut script = ScriptComponent::new(path.clone());
                                script.fields = fields;
                                list.push(script);
                            }
                        }
                    }
                    None => list.retain(|script| script.path != *path),
                }
                if list.is_empty() {
                    self.scripts.remove(&id);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn put_body(&mut self, spec: Option<BodySpec>, id: u32) {
        let rules = self
            .rules
            .get_or_insert_with(|| axiom_game::Rules::physics_only(Vec::new()));
        // New ones are at the end.
        match (rules.bodies.iter().rposition(|body| body.node == id), spec) {
            (Some(at), Some(spec)) => rules.bodies[at] = spec,
            (Some(at), None) => drop(rules.bodies.remove(at)),
            (None, spec) => rules.bodies.extend(spec),
        }
    }

    /// Half the size of the object: its scale, a metre when it has none.
    fn half_size(&self, id: u32) -> [f32; 3] {
        let node = self.scene.nodes.iter().find(|node| node.id == id);
        node.map_or([0.5; 3], |node| {
            node.transform
                .scale
                .map(|scale| (scale.abs() * 0.5).clamp(0.01, 1000.0))
        })
    }

    fn body_or_new(&self, id: u32, shape: ColliderShape) -> BodySpec {
        self.collider(id).cloned().unwrap_or_else(|| {
            let half = self.half_size(id);
            let largest = half.iter().fold(0.0f32, |most, side| most.max(*side));
            BodySpec {
                node: id,
                half_extents: match shape {
                    ColliderShape::Sphere => [largest; 3],
                    ColliderShape::Capsule => {
                        let radius = half[0].max(half[2]);
                        [radius, half[1].max(radius), radius]
                    }
                    _ => half,
                },
                shape,
                collision: CollisionFilter::default(),
                dynamic: false,
                physics: axiom_game::BodyPhysics::fresh(),
                collider: Default::default(),
            }
        })
    }

    fn set_collider(&mut self, id: u32, shape: ColliderShape, all: Option<Value>) -> Result<()> {
        let Some(all) = all else {
            // The Rigidbody stays by itself.
            let body = self.collider(id).filter(|body| body.dynamic);
            let bare = body.map(crate::colliders::bare);
            self.put_body(bare, id);
            return Ok(());
        };
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Settings {
            size: Option<[f32; 3]>,
            radius: Option<f32>,
            height: Option<f32>,
            center: Option<[f32; 3]>,
            direction: Option<axiom_game::Axis>,
            mesh: Option<String>,
            convex: Option<bool>,
            friction: Option<f32>,
            bounciness: Option<f32>,
            friction_combine: Option<axiom_game::Combine>,
            bounce_combine: Option<axiom_game::Combine>,
            trigger: Option<bool>,
            layers: Option<u32>,
            mask: Option<u32>,
        }
        let wanted: Settings = read(all)?;
        let mut spec = self.body_or_new(id, shape);
        if spec.shape != shape {
            // Another shape takes the place of the one there is.
            let bare = Project::body_or_new(
                &Self {
                    rules: None,
                    ..self.clone()
                },
                id,
                shape,
            );
            if spec.shape == ColliderShape::None {
                spec = crate::colliders::on_rigidbody(bare, &spec);
            } else {
                (spec.shape, spec.half_extents) = (shape, bare.half_extents);
            }
        }
        if let Some(size) = wanted.size {
            spec.half_extents = size.map(|side| side * 0.5);
        }
        if let Some(radius) = wanted.radius {
            spec.half_extents = match shape {
                ColliderShape::Capsule => [radius, spec.half_extents[1].max(radius), radius],
                _ => [radius; 3],
            };
        }
        if let Some(height) = wanted.height {
            spec.half_extents[1] = (height * 0.5).max(spec.half_extents[0]);
        }
        axiom_game::limits::within(
            "a collider",
            &[
                ("size", &wanted.size.unwrap_or([1.0; 3]), 0.002, 20_000.0),
                ("radius", &[wanted.radius.unwrap_or(1.0)], 0.001, 10_000.0),
                ("height", &[wanted.height.unwrap_or(1.0)], 0.002, 20_000.0),
                // Of the object, when none was given.
                ("half the size", &spec.half_extents, 0.001, 10_000.0),
            ],
        )?;
        let extra = &mut spec.collider;
        extra.center = wanted.center.unwrap_or(extra.center);
        extra.direction = wanted.direction.unwrap_or(extra.direction);
        extra.mesh = wanted.mesh.unwrap_or(std::mem::take(&mut extra.mesh));
        if let Some(shape) = axiom_assets::builtin::Primitive::by_name(&extra.mesh) {
            // As `model` takes it.
            extra.mesh = shape.path().to_owned();
        }
        extra.convex = wanted.convex.unwrap_or(extra.convex);
        extra.validate()?;
        let physics = &mut spec.physics;
        physics.friction = wanted.friction.unwrap_or(physics.friction);
        physics.bounciness = wanted.bounciness.unwrap_or(physics.bounciness);
        physics.friction_combine = wanted.friction_combine.unwrap_or(physics.friction_combine);
        physics.bounce_combine = wanted.bounce_combine.unwrap_or(physics.bounce_combine);
        physics.trigger = wanted.trigger.unwrap_or(physics.trigger);
        physics.validate()?;
        spec.collision.layers = wanted.layers.unwrap_or(spec.collision.layers);
        spec.collision.mask = wanted.mask.unwrap_or(spec.collision.mask);
        self.put_body(Some(spec), id);
        Ok(())
    }

    fn set_rigidbody(&mut self, id: u32, all: Option<Value>, seen: bool) -> Result<()> {
        // What is seen gets a box of its size, nothing gets none.
        let shape = if seen || self.is_seen(id) {
            ColliderShape::Box
        } else {
            ColliderShape::None
        };
        let mut spec = self.body_or_new(id, shape);
        match all {
            Some(all) => {
                let kept = spec.physics;
                spec.physics = if spec.dynamic {
                    read(all)?
                } else {
                    // A new one: what is not given is as in Add Component.
                    let new = json_of(Some(&kept.with_rigidbody()));
                    let given = all.as_object().cloned().unwrap_or_default();
                    read(merged(new, &given))?
                };
                (spec.physics.friction, spec.physics.bounciness) = (kept.friction, kept.bounciness);
                spec.physics.friction_combine = kept.friction_combine;
                spec.physics.bounce_combine = kept.bounce_combine;
                spec.physics.trigger = kept.trigger;
                spec.physics.validate()?;
                spec.dynamic = true;
            }
            None => spec.dynamic = false,
        }
        let empty = !spec.dynamic && spec.shape == ColliderShape::None;
        self.put_body((!empty).then_some(spec), id);
        Ok(())
    }

    /// The objects the components of `id` name.
    pub(crate) fn tied_to(&self, id: u32) -> Vec<u32> {
        let named = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let note = |other: u32| {
            named.borrow_mut().insert(other);
            Some(other)
        };
        self.constraints.rekey(note);
        self.navigation.rekey(note);
        self.physics.rekey(note);
        self.events.rekey(note);
        self.ui.rekey(note);
        self.effects.rekey(note);
        let mut named = named.into_inner();
        named.remove(&id);
        named.into_iter().collect()
    }
}
