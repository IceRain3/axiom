//! Colliders of runtime meshes (`ctx.collider_mesh`). The triangles are
//! prepared off the game's thread; until they are ready the object keeps
//! the collider it has. A changed mesh is followed by itself.
use crate::dynamic_mesh::MeshRef;
use crate::jobs::Job;
use crate::stage::Stage;
use axiom_core::{Error, Result};
use axiom_physics::shapes::{self, MeshShape, TriMesh, MESH_COMPONENT};
use axiom_physics::{Body3d, ColliderShape, BODY_COMPONENT};
use glam::{Mat3, Mat4, Quat, Vec3};
use std::sync::Arc;

/// Triangles around their middle, which is this far from the object.
type Built = Option<(Arc<TriMesh>, Vec3)>;

/// The mesh an object collides with.
pub(crate) struct Feed {
    pub mesh: MeshRef,
    /// The mesh and the turn and scale the last work was for.
    asked: Option<(u64, Mat3)>,
    job: Option<Job<Built>>,
}

impl Feed {
    pub fn new(mesh: MeshRef) -> Self {
        Self {
            mesh,
            asked: None,
            job: None,
        }
    }

    /// Whether the collider is not yet that of the mesh as it is now.
    pub fn waits(&self) -> bool {
        self.job.is_some()
            || self
                .asked
                .is_none_or(|(stamp, _)| stamp != self.mesh.stamp())
    }
}

fn build(mesh: &MeshRef, turn: Mat3) -> Job<Built> {
    let data = mesh.data();
    Job::start(move || {
        let Some(data) = data.filter(|data| !data.is_empty()) else {
            return Ok(None);
        };
        let at = |position: [f32; 3]| turn * Vec3::from_array(position);
        let mut around = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for index in &data.indices {
            let point = at(data.vertices[*index as usize].position);
            around = (around.0.min(point), around.1.max(point));
        }
        let middle = (around.0 + around.1) * 0.5;
        let vertices = data.vertices.iter();
        let vertices = vertices.map(|vertex| (at(vertex.position) - middle).to_array());
        let triangles = data.indices.as_chunks::<3>().0;
        let shape = TriMesh::new(vertices.collect(), triangles.to_vec(), false)?;
        Ok(Some((Arc::new(shape), middle)))
    })
}

impl Stage {
    /// Wait for the colliders that are on their way.
    pub fn settle_colliders(&self) {
        let jobs = self.mesh_colliders.values();
        jobs.filter_map(|feed| feed.job.as_ref())
            .for_each(Job::settle);
    }

    /// Collide with a mesh from now on (None: with nothing).
    pub fn set_collider_mesh(&mut self, index: usize, mesh: Option<MeshRef>) -> Result<()> {
        let node = self.objects[index].node;
        let Some(mesh) = mesh else {
            if self.mesh_colliders.remove(&node).is_some() {
                self.remove_mesh_body(index)?;
            }
            return Ok(());
        };
        if self
            .body(index)
            .is_some_and(|body| body.inverse_mass > 0.0 || body.kinematic)
        {
            return Err(Error(
                "a mesh collider does not move: an object with a Rigidbody needs a box, a sphere or a capsule".into(),
            ));
        }
        if mesh.data().is_none() {
            return Err(Error("the mesh was freed".into()));
        }
        self.mesh_colliders.insert(node, Feed::new(mesh));
        Ok(())
    }

    fn remove_mesh_body(&mut self, index: usize) -> Result<()> {
        let entity = self.objects[index].entity;
        let made = self
            .body(index)
            .is_some_and(|body| body.shape == ColliderShape::Mesh);
        if made {
            self.world.remove_component(entity, BODY_COMPONENT)?;
            self.world.remove_component(entity, MESH_COMPONENT)?;
        }
        Ok(())
    }

    /// Take in colliders that are ready and start work on changed ones.
    /// Returns what went wrong: (object, why).
    pub fn step_mesh_colliders(&mut self) -> Result<Vec<(u32, Error)>> {
        let mut wrong = Vec::new();
        if self.mesh_colliders.is_empty() {
            return Ok(wrong);
        }
        let mut feeds = std::mem::take(&mut self.mesh_colliders);
        let mut gone = Vec::new();
        for (&node, feed) in &mut feeds {
            let Some(index) = self.live(node) else {
                // Switched off it waits, destroyed it goes.
                let known = self.index.get(&node);
                if known.is_none_or(|&index| self.destroyed(index)) {
                    gone.push(node);
                }
                continue;
            };
            if let Some(done) = feed.job.as_ref().and_then(Job::take) {
                feed.job = None;
                match done {
                    Ok(built) => self.publish_collider(index, built)?,
                    Err(error) => wrong.push((node, error)),
                }
            }
            let now = (feed.mesh.stamp(), Mat3::from_mat4(self.world_of(index)));
            let changed = feed
                .asked
                .is_none_or(|(stamp, turn)| stamp != now.0 || !turn.abs_diff_eq(now.1, 1e-4));
            if changed && feed.job.is_none() {
                feed.asked = Some(now);
                feed.job = Some(build(&feed.mesh, now.1));
            }
        }
        for node in gone {
            feeds.remove(&node);
        }
        // Nothing can have been added meanwhile.
        self.mesh_colliders = feeds;
        Ok(wrong)
    }

    fn publish_collider(&mut self, index: usize, built: Built) -> Result<()> {
        let Some((shape, middle)) = built else {
            return self.remove_mesh_body(index);
        };
        let world: Mat4 = self.world_of(index);
        let (_, turn, place) = world.to_scale_rotation_translation();
        let (min, max) = shape.bounds();
        let half = min.abs().max(max.abs()).max(Vec3::splat(0.005));
        let position = (place + middle).to_array();
        let entity = self.objects[index].entity;
        let mut body = Body3d::fixed(position, half.min(Vec3::splat(500.0)).to_array());
        if let Some(old) = self.body(index) {
            // Its material, layers and whether it is a trigger stay.
            (body.collision, body.trigger) = (old.collision, old.trigger);
            (body.friction, body.restitution) = (old.friction, old.restitution);
            (body.friction_combine, body.bounce_combine) =
                (old.friction_combine, old.bounce_combine);
        }
        body.shape = ColliderShape::Mesh;
        body.mesh = entity;
        body.validate()?;
        shapes::initialize(&mut self.world)?;
        self.world
            .insert_component(entity, MESH_COMPONENT, MeshShape(shape))?;
        self.world.insert_component(entity, BODY_COMPONENT, body)?;
        let object = &mut self.objects[index];
        object.body_offset = middle;
        object.body_rotation = Quat::normalize(turn);
        Ok(())
    }
}
