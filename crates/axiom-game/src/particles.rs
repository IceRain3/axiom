//! Bounded CPU particle systems (Unity's Particle System, simplified):
//! particles leave an emitter in a cone around its local +Y, fall with
//! gravity, change size, colour and opacity over their life and are drawn
//! as soft points facing the camera, images, cubes or spheres, unlit,
//! transparent and far ones first. Simulation uses a fixed per-system
//! capacity and a seeded generator; it does not allocate after creation
//! and no JSON is involved per frame.
use crate::effects::Blend;
use axiom_core::Result;
use glam::{Mat4, Quat, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_PARTICLES: u32 = 2000;
/// Particle systems per scene.
pub const MAX_SYSTEMS: usize = 1024;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticleShape {
    /// A quad that always faces the camera: a soft point, a square or an
    /// image.
    #[default]
    Billboard,
    Cube,
    Sphere,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleSettings {
    pub shape: ParticleShape,
    /// Particles per second while playing and looping.
    pub rate: f32,
    /// Particles emitted at once when the system starts.
    pub burst: u32,
    /// Seconds a particle lives.
    pub lifetime: f32,
    /// Start speed, metres per second.
    pub speed: f32,
    /// Cone half-angle around the emitter's +Y, degrees (180: all around).
    pub spread_degrees: f32,
    /// Gravity multiplier (0: none, 1: like bodies).
    pub gravity: f32,
    /// Size at birth and at death, metres.
    pub size: [f32; 2],
    /// Colour and opacity at birth and at death (RGBA, 0..1).
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    /// Glow multiplier of the (unlit) colour, 0..20; above 1 blooms.
    pub brightness: f32,
    pub max_particles: u32,
    /// Emit continuously; otherwise only the burst.
    pub looping: bool,
    pub play_on_start: bool,
    /// Particles stay where they were emitted; otherwise they move with
    /// the emitter.
    pub world_space: bool,
    /// Image of a billboard (a project path, empty: none), multiplied by
    /// the colour.
    pub texture: String,
    /// Billboards without an image are round points fading to the edge,
    /// otherwise squares.
    pub soft_edges: bool,
    /// Mixed with what is behind, or added to it as light.
    pub blend: Blend,
}

impl Default for ParticleSettings {
    fn default() -> Self {
        Self {
            shape: ParticleShape::Billboard,
            rate: 20.0,
            burst: 0,
            lifetime: 2.0,
            speed: 2.0,
            spread_degrees: 25.0,
            gravity: 0.0,
            size: [0.2, 0.05],
            color_start: [1.0, 0.85, 0.4, 1.0],
            color_end: [1.0, 0.3, 0.1, 0.0],
            brightness: 1.0,
            max_particles: 300,
            looping: true,
            play_on_start: true,
            world_space: true,
            texture: String::new(),
            soft_edges: true,
            blend: Blend::Alpha,
        }
    }
}

impl ParticleSettings {
    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "a Particle System",
            &[
                ("rate", &[self.rate], 0.0, 1000.0),
                ("lifetime", &[self.lifetime], 0.05, 30.0),
                ("speed", &[self.speed], 0.0, 100.0),
                ("spread_degrees", &[self.spread_degrees], 0.0, 180.0),
                ("gravity", &[self.gravity], -10.0, 10.0),
                ("size", &self.size, 0.0, 10.0),
                ("color_start", &self.color_start, 0.0, 1.0),
                ("color_end", &self.color_end, 0.0, 1.0),
                ("brightness", &[self.brightness], 0.0, 20.0),
                (
                    "max_particles",
                    &[self.max_particles as f32],
                    1.0,
                    MAX_PARTICLES as f32,
                ),
                ("burst", &[self.burst as f32], 0.0, MAX_PARTICLES as f32),
            ],
        )?;
        if !self.texture.is_empty() {
            crate::effects::axiom_assets_path(&self.texture)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Particle {
    position: Vec3,
    velocity: Vec3,
    age: f32,
}

/// The images particle systems use (project paths, some repeatedly).
pub fn images<'a>(
    systems: impl IntoIterator<Item = &'a ParticleSettings>,
) -> impl Iterator<Item = &'a str> {
    systems
        .into_iter()
        .filter(|settings| settings.shape == ParticleShape::Billboard)
        .map(|settings| settings.texture.as_str())
        .filter(|path| !path.is_empty())
}

/// One running system. `update` advances it with the emitter's world
/// matrix; `instances` writes what to draw.
#[derive(Clone)]
pub struct ParticleSystem {
    settings: ParticleSettings,
    particles: Vec<Particle>,
    emitting: bool,
    carry: f32,
    pending: u32,
    seed: u32,
    /// Emitter of the previous update (local-space systems follow it).
    emitter: Option<Mat4>,
}

impl ParticleSystem {
    pub fn new(settings: ParticleSettings, seed: u32) -> Result<Self> {
        settings.validate()?;
        let mut system = Self {
            particles: Vec::with_capacity(settings.max_particles as usize),
            settings,
            emitting: false,
            carry: 0.0,
            pending: 0,
            seed: seed.max(1),
            emitter: None,
        };
        if system.settings.play_on_start {
            system.play();
        }
        Ok(system)
    }

    pub fn settings(&self) -> &ParticleSettings {
        &self.settings
    }

    /// Start emitting (and emit the burst).
    pub fn play(&mut self) {
        self.emitting = self.settings.looping;
        self.pending = self.pending.saturating_add(self.settings.burst);
    }

    /// Stop emitting; living particles finish their life.
    pub fn stop(&mut self) {
        self.emitting = false;
        self.pending = 0;
    }

    /// Emit `count` particles at the next update.
    pub fn emit(&mut self, count: u32) {
        self.pending = self.pending.saturating_add(count).min(MAX_PARTICLES);
    }

    /// Remove every particle and start over (the scene was reset).
    pub fn restart(&mut self) {
        self.particles.clear();
        self.carry = 0.0;
        self.pending = 0;
        self.emitting = false;
        self.emitter = None;
        if self.settings.play_on_start {
            self.play();
        }
    }

    pub fn is_emitting(&self) -> bool {
        self.emitting
    }

    pub fn len(&self) -> usize {
        self.particles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }

    fn random(&mut self) -> f32 {
        // xorshift32
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Advance by `dt` seconds (clamped to a quarter second).
    pub fn update(&mut self, dt: f32, emitter: Mat4) {
        self.update_with(dt, emitter, &ExternalForces::default());
    }

    /// Like [`ParticleSystem::update`], with Force Fields and Wind Zones.
    pub fn update_with(&mut self, dt: f32, emitter: Mat4, forces: &ExternalForces) {
        let dt = dt.clamp(0.0, crate::effects::LONGEST_STEP);
        let settings = self.settings.clone();
        // Local-space particles move with the emitter.
        if !settings.world_space {
            if let Some(previous) = self.emitter {
                let delta = emitter * previous.inverse();
                for particle in &mut self.particles {
                    particle.position = delta.transform_point3(particle.position);
                    particle.velocity = delta.transform_vector3(particle.velocity);
                }
            }
        }
        self.emitter = Some(emitter);
        let gravity = Vec3::Y * (axiom_physics::GRAVITY * settings.gravity);
        let pushed = !forces.is_empty();
        self.particles.retain_mut(|particle| {
            particle.age += dt;
            particle.velocity += gravity * dt;
            if pushed {
                particle.velocity += forces.at(particle.position, particle.velocity) * dt;
            }
            particle.position += particle.velocity * dt;
            particle.age < settings.lifetime
        });
        if self.emitting {
            self.carry += settings.rate * dt;
            let whole = self.carry.floor();
            self.carry -= whole;
            self.pending = self.pending.saturating_add(whole as u32);
        }
        let (_, rotation, origin) = emitter.to_scale_rotation_translation();
        let spread = settings.spread_degrees.to_radians();
        let room = settings.max_particles as usize - self.particles.len();
        let count = (self.pending as usize).min(room);
        self.pending = 0;
        for _ in 0..count {
            // Uniform direction inside the cone around +Y.
            let cos = 1.0 - self.random() * (1.0 - spread.cos());
            let sin = (1.0 - cos * cos).max(0.0).sqrt();
            let angle = self.random() * std::f32::consts::TAU;
            let local = Vec3::new(sin * angle.cos(), cos, sin * angle.sin());
            let direction = rotation * local;
            let speed = settings.speed * (0.8 + 0.4 * self.random());
            let age = self.random() * dt;
            self.particles.push(Particle {
                position: origin,
                velocity: direction * speed,
                age,
            });
        }
    }

    /// Size and colour of a particle; None for one that is not seen.
    fn look(&self, particle: &Particle) -> Option<(f32, [f32; 4])> {
        let settings = &self.settings;
        let t = (particle.age / settings.lifetime).clamp(0.0, 1.0);
        let size = settings.size[0] + (settings.size[1] - settings.size[0]) * t;
        if size <= 0.0005 {
            return None;
        }
        let (start, end) = (settings.color_start, settings.color_end);
        let color = std::array::from_fn(|channel| {
            let value = start[channel] + (end[channel] - start[channel]) * t;
            if channel < 3 {
                value * settings.brightness
            } else {
                value
            }
        });
        Some((size, color))
    }

    /// Model matrix and colour of every particle; billboards face `eye`.
    pub fn instances(&self, eye: Vec3, mut out: impl FnMut(Mat4, [f32; 4])) {
        let settings = &self.settings;
        for particle in &self.particles {
            let Some((size, color)) = self.look(particle) else {
                continue;
            };
            let rotation = match settings.shape {
                ParticleShape::Billboard => facing(eye - particle.position),
                _ => Quat::IDENTITY,
            };
            out(
                Mat4::from_scale_rotation_translation(
                    Vec3::splat(size),
                    rotation,
                    particle.position,
                ),
                color,
            );
        }
    }
}

/// Force Fields and Wind Zones acting on particles this frame.
#[derive(Debug, Clone, Default)]
pub struct ExternalForces {
    /// (world, world → field, settings).
    pub fields: Vec<(Mat4, Mat4, crate::effects::ForceFieldSettings)>,
    pub winds: Vec<(Mat4, crate::effects::WindZoneSettings)>,
    /// Seconds, for gusts and pulses.
    pub time: f32,
}

impl ExternalForces {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.winds.is_empty()
    }

    /// Acceleration on a particle at `position` moving at `velocity`.
    pub fn at(&self, position: Vec3, velocity: Vec3) -> Vec3 {
        let mut total = Vec3::ZERO;
        for (world, inverse, settings) in &self.fields {
            let local = inverse.transform_point3(position);
            let local_velocity = inverse.transform_vector3(velocity);
            if let Some(force) = settings.force(local, local_velocity) {
                total += world.transform_vector3(force);
            }
        }
        for (world, settings) in &self.winds {
            if let Some(force) = settings.force(*world, position, self.time) {
                total += force;
            }
        }
        if total.is_finite() {
            total.clamp_length_max(10_000.0)
        } else {
            Vec3::ZERO
        }
    }
}

/// The Particle Systems of one scene, keyed by object id. Hosts (the
/// editor's views and the player) keep one, `sync` it with the authored
/// components, advance it with emitter matrices and draw its instances.
#[derive(Default, Clone)]
pub struct SceneParticles {
    /// How far the world had been moved the last time.
    shifted: Vec3,
    systems: BTreeMap<u32, ParticleSystem>,
    /// Forces applied in the next updates.
    forces: ExternalForces,
    /// Game reset epoch the systems belong to.
    epoch: Option<u64>,
    incarnations: BTreeMap<u32, u32>,
    /// Objects that are not drawn now (`ctx.visible = false`).
    hidden: std::collections::BTreeSet<u32>,
}

impl SceneParticles {
    /// Objects the next frames leave out; their particles fly on.
    pub fn set_hidden(&mut self, hidden: std::collections::BTreeSet<u32>) {
        self.hidden = hidden;
    }

    /// Force Fields and Wind Zones for the next updates.
    pub fn set_forces(&mut self, forces: ExternalForces) {
        self.forces = forces;
    }

    /// Add new systems, restart changed ones and drop removed ones.
    pub fn sync(&mut self, components: &BTreeMap<u32, ParticleSettings>) -> Result<()> {
        let count = crate::limits::of_the_scene(components.keys());
        crate::limits::check("particle systems", MAX_SYSTEMS, count)?;
        self.systems.retain(|id, _| components.contains_key(id));
        for (&id, settings) in components {
            if self
                .systems
                .get(&id)
                .is_none_or(|system| system.settings() != settings)
            {
                let seed = id.wrapping_mul(2_654_435_761).max(1);
                self.systems
                    .insert(id, ParticleSystem::new(settings.clone(), seed)?);
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.systems.is_empty()
    }

    /// Object ids that have a system.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.systems.keys().copied()
    }

    /// Particles alive in every system.
    pub fn count(&self) -> usize {
        self.systems.values().map(ParticleSystem::len).sum()
    }

    /// Start every system over (Play started or the game was reset).
    pub fn restart(&mut self) {
        for system in self.systems.values_mut() {
            system.restart();
        }
    }

    /// Empty the systems `filter` accepts (and re-arm their burst) unless
    /// they are already fresh.
    pub fn restart_where(&mut self, filter: impl Fn(u32) -> bool) {
        for (&id, system) in &mut self.systems {
            if filter(id) && (!system.is_empty() || system.emitter.is_some()) {
                system.restart();
            }
        }
    }

    /// Restart when the game's reset epoch changed (R in Play).
    /// The world was moved this far since the start: particles in it come
    /// along ([`Game::world_shift`](crate::Game::world_shift)).
    pub fn follow_shift(&mut self, total: Vec3) {
        let by = total - std::mem::replace(&mut self.shifted, total);
        if by == Vec3::ZERO {
            return;
        }
        for system in self.systems.values_mut() {
            for particle in &mut system.particles {
                particle.position += by;
            }
            if let Some(emitter) = &mut system.emitter {
                emitter.w_axis += by.extend(0.0);
            }
        }
    }

    pub fn follow_epoch(&mut self, epoch: u64) {
        if self.epoch.replace(epoch).is_some_and(|old| old != epoch) {
            self.incarnations.clear();
            self.restart();
        }
    }

    /// Start over the objects that entered the game again since the last
    /// call (spawned or switched on): `incarnation` is
    /// [`Game::incarnation`](crate::Game::incarnation).
    pub fn follow_objects(&mut self, incarnation: impl Fn(u32) -> Option<u32>) {
        let mut entered = std::collections::BTreeSet::new();
        for id in self.systems.keys().copied().collect::<Vec<_>>() {
            let Some(now) = incarnation(id) else {
                continue;
            };
            if self
                .incarnations
                .insert(id, now)
                .is_some_and(|old| old != now)
            {
                entered.insert(id);
            }
        }
        if !entered.is_empty() {
            self.restart_where(|id| entered.contains(&id));
        }
    }

    /// Apply a script's request (`ctx.play_particles` and friends).
    pub fn apply(&mut self, request: crate::behaviors::ParticleRequest) {
        use crate::behaviors::ParticleAction;
        let Some(system) = self.systems.get_mut(&request.node) else {
            return;
        };
        match request.action {
            ParticleAction::Play => system.play(),
            ParticleAction::Stop => system.stop(),
            ParticleAction::Emit(count) => system.emit(count),
        }
    }

    /// Advance the systems `filter` accepts; `emitter` gives the world
    /// matrix of an object. A system whose object is gone (destroyed by a
    /// script) stops emitting and lets its particles, and a burst asked
    /// for on its last frame, play out where it was.
    pub fn update(
        &mut self,
        dt: f32,
        mut emitter: impl FnMut(u32) -> Option<Mat4>,
        filter: impl Fn(u32) -> bool,
    ) {
        let forces = &self.forces;
        let mut all: Vec<(&mut ParticleSystem, Mat4)> = Vec::with_capacity(self.systems.len());
        for (&id, system) in &mut self.systems {
            if !filter(id) {
                continue;
            }
            match (emitter(id), system.emitter) {
                (Some(matrix), _) => all.push((system, matrix)),
                (None, Some(last)) => {
                    system.emitting = false;
                    all.push((system, last));
                }
                (None, None) => {}
            }
        }
        // Each has numbers of its own: it is the same on any thread.
        let count: usize = all.iter().map(|(system, _)| system.len()).sum();
        let advance = |(system, matrix): &mut (&mut ParticleSystem, Mat4)| {
            system.update_with(dt, *matrix, forces);
        };
        if count > ALONE {
            all.par_iter_mut().for_each(advance);
        } else {
            all.iter_mut().for_each(advance);
        }
    }

    /// The images the particles use (project paths).
    pub fn images(&self) -> impl Iterator<Item = &str> {
        images(self.systems.values().map(ParticleSystem::settings))
    }

    /// Every particle: shape, model matrix and (unlit) colour.
    pub fn draw(&self, eye: Vec3, mut out: impl FnMut(ParticleShape, Mat4, [f32; 4])) {
        for system in self.systems.values() {
            let shape = system.settings().shape;
            system.instances(eye, |matrix, color| out(shape, matrix, color));
        }
    }
}

#[cfg(feature = "render")]
impl SceneParticles {
    /// Queue every particle for a view from `eye`, far ones first; `texture`
    /// finds a loaded image by its path.
    pub fn fill(
        &self,
        frame: &mut axiom_render::effects::EffectFrame,
        eye: Vec3,
        texture: impl Fn(&str) -> Option<u32>,
    ) {
        use axiom_render::effects::MAX_PARTICLE_QUADS;
        let all: Vec<(&ParticleSystem, Option<u32>)> = self
            .systems
            .iter()
            .filter(|(id, system)| !self.hidden.contains(id) && !system.is_empty())
            .map(|(_, system)| {
                let settings = system.settings();
                let billboard = settings.shape == ParticleShape::Billboard;
                let image = (billboard && !settings.texture.is_empty())
                    .then(|| texture(&settings.texture))
                    .flatten();
                (system, image)
            })
            .collect();
        let count: usize = all.iter().map(|(system, _)| system.len()).sum();
        let quads = |(system, image): &(&ParticleSystem, Option<u32>)| system.quads(eye, *image);
        let parts: Vec<Quads> = match count > ALONE {
            true => all.par_iter().map(quads).collect(),
            false => all.iter().map(quads).collect(),
        };
        let count: usize = parts.iter().map(|part| part.far.len()).sum();
        // Light that is added is the same in any order.
        let sorted = all
            .iter()
            .any(|(system, _)| system.settings().blend == Blend::Alpha);
        if !sorted && count <= MAX_PARTICLE_QUADS {
            for ((_, image), part) in all.iter().zip(&parts) {
                frame.particles.extend_from_slice(&part.quads);
                add_run(frame, *image, part.quads.len());
            }
            return;
        }
        // The far ones first: how far each is, turned around, above its
        // number, so that whole numbers are sorted.
        let mut order: Vec<u64> = Vec::with_capacity(count);
        let mut starts = Vec::with_capacity(parts.len());
        for part in &parts {
            let first = order.len();
            starts.push(first);
            let far = part.far.iter().enumerate();
            order
                .extend(far.map(|(at, far)| u64::from(!far.to_bits()) << 32 | (first + at) as u64));
        }
        if count > ALONE {
            order.par_sort_unstable();
        } else {
            order.sort_unstable();
        }
        // With too many the far ones go.
        let order = &order[count.saturating_sub(MAX_PARTICLE_QUADS)..];
        let part_of = |number: u64| {
            let number = number as u32 as usize;
            let part = starts.partition_point(|start| *start <= number) - 1;
            (part, number - starts[part])
        };
        let quad = |number: &u64| {
            let (part, at) = part_of(*number);
            parts[part].quads[at]
        };
        if count > ALONE {
            frame.particles.par_extend(order.par_iter().map(quad));
        } else {
            frame.particles.extend(order.iter().map(quad));
        }
        let first = all.first().map(|(_, image)| *image);
        if all.iter().all(|(_, image)| Some(*image) == first) {
            add_run(frame, first.flatten(), order.len());
            return;
        }
        for number in order {
            add_run(frame, all[part_of(*number).0].1, 1);
        }
    }
}

/// So many more with a picture, or without one.
#[cfg(feature = "render")]
fn add_run(frame: &mut axiom_render::effects::EffectFrame, image: Option<u32>, more: usize) {
    if more == 0 {
        return;
    }
    match frame.particle_runs.last_mut() {
        Some((last, count)) if *last == image => *count += more as u32,
        _ => frame.particle_runs.push((image, more as u32)),
    }
}

/// What is drawn of a system, and how far each part is, squared.
#[cfg(feature = "render")]
struct Quads {
    far: Vec<f32>,
    quads: Vec<axiom_render::effects::ParticleQuad>,
}

#[cfg(feature = "render")]
impl ParticleSystem {
    fn quads(&self, eye: Vec3, image: Option<u32>) -> Quads {
        use axiom_render::effects::{EffectBlend, ParticleCover as Cover, ParticleQuad};
        let settings = self.settings();
        let blend = match settings.blend {
            Blend::Alpha => EffectBlend::Alpha,
            Blend::Additive => EffectBlend::Additive,
        };
        let cover = match (settings.shape, settings.blend) {
            (ParticleShape::Sphere, _) => Cover::Disc,
            (ParticleShape::Cube, _) => Cover::Square,
            _ if image.is_some() || !settings.soft_edges => Cover::Square,
            (_, Blend::Alpha) => Cover::Soft,
            (_, Blend::Additive) => Cover::Glow,
        };
        let room = self.len()
            * if settings.shape == ParticleShape::Cube {
                3
            } else {
                1
            };
        let mut all = Quads {
            far: Vec::with_capacity(room),
            quads: Vec::with_capacity(room),
        };
        for particle in &self.particles {
            let Some((size, color)) = self.look(particle).filter(|(_, color)| color[3] > 0.002)
            else {
                continue;
            };
            let center = particle.position;
            let far = center.distance_squared(eye);
            let half = size * 0.5;
            let mut push = |at: Vec3, axes: [Vec3; 2]| {
                all.far.push(far);
                all.quads
                    .push(ParticleQuad::new(at, axes, color, cover, blend));
            };
            match settings.shape {
                ParticleShape::Billboard => {
                    let [right, up] = across(eye - center);
                    push(center, [right * half, up * half]);
                }
                ParticleShape::Cube => {
                    // Only the sides toward the eye: the others would shine
                    // through them.
                    for side in 0..3 {
                        let axis = Vec3::AXES[side] * half;
                        let toward = (eye - center).dot(axis);
                        if toward.abs() > axis.length_squared() {
                            push(
                                center + axis * toward.signum(),
                                [(side + 1) % 3, (side + 2) % 3].map(|at| Vec3::AXES[at] * half),
                            );
                        }
                    }
                }
                _ => push(center, [Vec3::X * half, Vec3::Y * half]),
            }
        }
        all
    }
}

/// Fewer particles than this are not worth other threads.
const ALONE: usize = 4096;

/// Rotation turning +Z towards `direction`, keeping +Y up.
fn facing(direction: Vec3) -> Quat {
    let [x, y] = across(direction);
    Quat::from_mat3(&glam::Mat3::from_cols(x, y, x.cross(y)))
}

/// To the right and up for a picture that looks in a direction.
fn across(direction: Vec3) -> [Vec3; 2] {
    let z = direction.normalize_or_zero();
    if z == Vec3::ZERO {
        return [Vec3::X, Vec3::Y];
    }
    let up = if z.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    let x = up.cross(z).normalize();
    [x, z.cross(x)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_moves_and_retires_particles_within_capacity() {
        let settings = ParticleSettings {
            rate: 100.0,
            lifetime: 1.0,
            speed: 3.0,
            spread_degrees: 0.0,
            max_particles: 50,
            ..ParticleSettings::default()
        };
        let mut system = ParticleSystem::new(settings, 7).unwrap();
        let emitter = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0));
        for _ in 0..30 {
            system.update(1.0 / 60.0, emitter);
        }
        assert_eq!(system.len(), 50, "capped at max_particles");
        let mut highest = 0.0_f32;
        system.instances(Vec3::new(0.0, 2.0, 10.0), |matrix, color| {
            let position = matrix.w_axis.truncate();
            assert!((position.x - 1.0).abs() < 1e-4 && (position.z - 3.0).abs() < 1e-4);
            highest = highest.max(position.y);
            assert!(color[1] <= 0.85 + 1e-6);
        });
        assert!(highest > 2.5, "particles rise along +Y: {highest}");
        system.stop();
        for _ in 0..90 {
            system.update(1.0 / 60.0, emitter);
        }
        assert!(system.is_empty(), "stopped systems empty out");
        system.emit(5);
        system.update(0.01, emitter);
        assert_eq!(system.len(), 5);
        system.restart();
        assert!(system.is_empty() && system.is_emitting());
    }

    #[test]
    fn bursts_gravity_local_space_and_billboards() {
        let settings = ParticleSettings {
            rate: 0.0,
            burst: 10,
            looping: false,
            gravity: 1.0,
            speed: 0.0,
            world_space: false,
            ..ParticleSettings::default()
        };
        let mut system = ParticleSystem::new(settings, 3).unwrap();
        system.update(0.1, Mat4::IDENTITY);
        assert_eq!(system.len(), 10);
        assert!(!system.is_emitting());
        // The emitter moves: local-space particles follow it.
        system.update(0.1, Mat4::from_translation(Vec3::X * 5.0));
        system.instances(Vec3::new(5.0, 0.0, 10.0), |matrix, _| {
            assert!(matrix.w_axis.x > 4.9);
            assert!(matrix.w_axis.y < 0.0, "falling");
            // The quad's +Z points at the eye.
            let normal = matrix.z_axis.truncate().normalize();
            assert!(normal.z > 0.9, "{normal}");
        });
        let bad = ParticleSettings {
            lifetime: 0.0,
            ..ParticleSettings::default()
        };
        assert!(ParticleSystem::new(bad, 1).is_err());
    }

    #[cfg(feature = "render")]
    #[test]
    fn particles_are_queued_with_their_opacity_far_ones_first() {
        let burst = |settings: ParticleSettings| ParticleSettings {
            rate: 0.0,
            burst: 1,
            looping: false,
            speed: 0.0,
            size: [1.0, 1.0],
            lifetime: 10.0,
            color_start: [1.0, 1.0, 1.0, 0.5],
            color_end: [1.0, 1.0, 1.0, 0.5],
            ..settings
        };
        let plain = ParticleSettings::default;
        let components = BTreeMap::from([
            (1, burst(plain())),
            (
                2,
                burst(ParticleSettings {
                    shape: ParticleShape::Cube,
                    ..plain()
                }),
            ),
            (
                3,
                burst(ParticleSettings {
                    texture: "Leaf.png".into(),
                    blend: Blend::Additive,
                    ..plain()
                }),
            ),
            (
                4,
                ParticleSettings {
                    color_start: [1.0, 1.0, 1.0, 0.0],
                    color_end: [1.0, 1.0, 1.0, 0.0],
                    ..burst(plain())
                },
            ),
        ]);
        let mut scene = SceneParticles::default();
        scene.sync(&components).unwrap();
        assert_eq!(scene.images().collect::<Vec<_>>(), ["Leaf.png"]);
        // The first is the nearest to the eye.
        let place = |id: u32| Some(Mat4::from_translation(Vec3::Z * (4.0 - id as f32 * 3.0)));
        scene.update(0.01, place, |_| true);
        let mut frame = axiom_render::effects::EffectFrame::default();
        scene.fill(&mut frame, Vec3::new(2.0, 3.0, 10.0), |path| {
            (path == "Leaf.png").then_some(7)
        });
        frame.validate().unwrap();
        // The image, the three seen sides of the cube, the point; what is
        // wholly transparent is not drawn.
        assert_eq!(frame.particle_runs, [(Some(7), 1), (None, 4)]);
        assert!(frame.particles.iter().all(|quad| quad.color[3] == 0.5));
        assert!((frame.particles[0].center[2] + 5.0).abs() < 0.01);
        assert!((frame.particles[4].center[2] - 1.0).abs() < 0.01);
        // An object that is not drawn takes its particles along.
        scene.set_hidden([1].into());
        let mut frame = axiom_render::effects::EffectFrame::default();
        scene.fill(&mut frame, Vec3::new(2.0, 3.0, 10.0), |_| Some(7));
        assert_eq!(frame.particle_runs.iter().map(|run| run.1).sum::<u32>(), 4);
    }

    /// Many are worked out on several threads, and lie as few do.
    #[cfg(feature = "render")]
    #[test]
    fn many_particles_are_queued_far_ones_first_with_their_pictures() {
        let system = |texture: &str| ParticleSettings {
            rate: 0.0,
            burst: 2000,
            looping: false,
            lifetime: 30.0,
            max_particles: 2000,
            texture: texture.into(),
            ..Default::default()
        };
        let pictures = ["", "a.png", "", "b.png", "b.png"];
        let components = (1..).zip(pictures.map(system)).collect();
        let mut scene = SceneParticles::default();
        scene.sync(&components).unwrap();
        let place = |id: u32| Some(Mat4::from_translation(Vec3::Z * id as f32));
        for _ in 0..30 {
            scene.update(0.02, place, |_| true);
        }
        let eye = Vec3::new(1.0, 2.0, 12.0);
        let mut frame = axiom_render::effects::EffectFrame::default();
        let texture = |path: &str| match path {
            "a.png" => Some(1),
            _ => Some(2),
        };
        scene.fill(&mut frame, eye, texture);
        frame.validate().unwrap();
        assert_eq!(frame.particles.len(), 10_000);
        let far = |quad: &axiom_render::effects::ParticleQuad| {
            Vec3::from_array(quad.center).distance_squared(eye)
        };
        let mut pairs = frame.particles.windows(2);
        assert!(pairs.all(|pair| far(&pair[0]) >= far(&pair[1])));
        let count = |image| {
            let own = frame.particle_runs.iter().filter(|run| run.0 == image);
            own.map(|run| run.1).sum::<u32>()
        };
        assert_eq!([None, Some(1), Some(2)].map(count), [4000, 2000, 4000]);
    }

    #[test]
    fn old_settings_open_and_wrong_images_are_refused() {
        let old = serde_json::json!({"shape": "billboard", "rate": 5.0,
            "color_end": [1.0, 0.0, 0.0, 1.0]});
        let settings: ParticleSettings = serde_json::from_value(old).unwrap();
        settings.validate().unwrap();
        assert!(settings.soft_edges && settings.texture.is_empty());
        assert_eq!(settings.blend, Blend::Alpha);
        let outside = ParticleSettings {
            texture: "../secret.png".into(),
            ..settings
        };
        assert!(outside.validate().is_err());
    }

    #[test]
    fn scene_particles_sync_requests_and_reset_epochs() {
        use crate::behaviors::{ParticleAction, ParticleRequest};
        let mut scene = SceneParticles::default();
        let quiet = ParticleSettings {
            rate: 0.0,
            looping: false,
            play_on_start: false,
            ..ParticleSettings::default()
        };
        let mut components = BTreeMap::from([(4, quiet), (9, ParticleSettings::default())]);
        scene.sync(&components).unwrap();
        scene.apply(ParticleRequest {
            node: 4,
            action: ParticleAction::Emit(12),
        });
        // Unknown objects are ignored.
        scene.apply(ParticleRequest {
            node: 77,
            action: ParticleAction::Play,
        });
        scene.update(0.1, |_| Some(Mat4::IDENTITY), |id| id == 4);
        assert_eq!(scene.count(), 12, "only the filtered system advanced");
        let mut shapes = 0;
        scene.draw(Vec3::Z * 5.0, |shape, _, color| {
            assert_eq!(shape, ParticleShape::Billboard);
            assert!(color[0] <= 1.0);
            shapes += 1;
        });
        assert_eq!(shapes, 12);
        // Unchanged settings keep the running system; changed ones restart.
        scene.sync(&components).unwrap();
        assert_eq!(scene.count(), 12);
        components.get_mut(&4).unwrap().speed = 9.0;
        components.remove(&9);
        scene.sync(&components).unwrap();
        assert_eq!(scene.count(), 0);
        scene.apply(ParticleRequest {
            node: 4,
            action: ParticleAction::Emit(3),
        });
        scene.update(0.1, |_| Some(Mat4::IDENTITY), |_| true);
        scene.follow_epoch(1);
        assert_eq!(scene.count(), 3, "the first epoch only records");
        scene.follow_epoch(2);
        assert_eq!(scene.count(), 0, "a reset restarts");
        // A destroyed emitter: no more emission, the last burst plays out.
        let mut orphan = SceneParticles::default();
        orphan
            .sync(&BTreeMap::from([(1, ParticleSettings::default())]))
            .unwrap();
        orphan.update(0.1, |_| Some(Mat4::IDENTITY), |_| true);
        orphan.apply(ParticleRequest {
            node: 1,
            action: ParticleAction::Emit(25),
        });
        orphan.update(0.1, |_| None, |_| true);
        let alive = orphan.count();
        assert!(alive >= 25, "{alive}");
        for _ in 0..40 {
            orphan.update(0.1, |_| None, |_| true);
        }
        assert_eq!(orphan.count(), 0, "they expire and none are emitted");
        let many: BTreeMap<_, _> = (0..=MAX_SYSTEMS as u32)
            .map(|id| (id, ParticleSettings::default()))
            .collect();
        assert!(scene.sync(&many).is_err());
    }

    /// `cargo test --release -p axiom-game --features render particles_cost -- --ignored --nocapture`
    #[cfg(feature = "render")]
    #[test]
    #[ignore = "a measurement"]
    fn particles_cost() {
        for blend in [Blend::Alpha, Blend::Additive] {
            let settings = ParticleSettings {
                rate: 0.0,
                burst: 1000,
                looping: false,
                lifetime: 30.0,
                max_particles: 1000,
                blend,
                ..Default::default()
            };
            let components = (1..=100).map(|id| (id, settings.clone())).collect();
            let mut scene = SceneParticles::default();
            scene.sync(&components).unwrap();
            let place = |id: u32| Some(Mat4::from_translation(Vec3::X * id as f32));
            scene.update(0.01, place, |_| true);
            let mut times = [0.0; 2];
            let mut frame = axiom_render::effects::EffectFrame::default();
            for _ in 0..50 {
                let start = std::time::Instant::now();
                scene.update(0.01, place, |_| true);
                times[0] += start.elapsed().as_secs_f64() * 20.0;
                let start = std::time::Instant::now();
                frame.particles.clear();
                frame.particle_runs.clear();
                scene.fill(&mut frame, Vec3::new(2.0, 3.0, 10.0), |_| None);
                times[1] += start.elapsed().as_secs_f64() * 20.0;
            }
            let count = frame.particles.len();
            println!(
                "{count} {blend:?}: update {:.2} ms, fill {:.2} ms",
                times[0], times[1]
            );
        }
    }
}
