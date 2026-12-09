//! Replaceable collider component inspector and matching physics wireframes.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_assets::AssetStore;
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use axiom_game::{BodySpec, ColliderShape, CollisionFilter};
use axiom_scene::Scene;
use glam::Vec3;
use std::path::Path;

pub const COLLIDER_ROLE: &str = "colliders";
pub const COLLIDER_REVISION: u32 = 2;
pub static COLLIDER_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

pub type Wireframe = Vec<[Vec3; 2]>;

#[derive(Clone, Copy)]
pub struct ColliderDriver {
    pub inspect: fn(&mut egui::Ui, &mut ProjectSession, u32) -> Result<()>,
    /// Append entries to the Inspector-owned component menu; true on action.
    pub add_menu: fn(&mut egui::Ui, &mut ProjectSession, u32) -> Result<bool>,
    pub wireframe: fn(&BodySpec, Vec3) -> Wireframe,
}

struct SystemColliders;
impl Plugin for SystemColliders {
    fn name(&self) -> &'static str {
        COLLIDER_ROLE
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(ColliderDriver {
            inspect,
            add_menu,
            wireframe,
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemColliders,
        COLLIDER_REVISION,
        "system_colliders",
        2,
        &COLLIDER_REQUIREMENTS,
    )
}

/// Fit a world-axis box or centered sphere to the actual transformed mesh.
/// This is explicit authoring I/O, not frame-loop asset loading.
pub(crate) fn fit(session: &ProjectSession, spec: &mut BodySpec) -> Result<()> {
    let scene = Scene::new(session.project().scene.clone())?;
    let node = scene
        .document()
        .nodes
        .iter()
        .find(|node| node.id == spec.node)
        .ok_or_else(|| Error("unknown collider object".into()))?;
    let matrix = scene.world_matrix(spec.node)?;
    let center = matrix.w_axis.truncate();
    let mut extents = Vec3::splat(0.005);
    let mut radius = 0.005_f32;
    if let Some(path) = &node.asset {
        let mut store = AssetStore::default();
        let id = store.load(session.root(), Path::new(path))?;
        let asset = store.get(id)?;
        for vertex in &asset.mesh.vertices {
            let point = matrix.transform_point3(Vec3::from_array(vertex.position)) - center;
            extents = extents.max(point.abs());
            radius = radius.max(point.length());
        }
    } else {
        extents = Vec3::splat(matrix.x_axis.truncate().length() * 0.5);
        radius = extents.x;
    }
    spec.half_extents = match spec.shape {
        ColliderShape::Box => extents.max(Vec3::splat(0.005)).to_array(),
        ColliderShape::Sphere => [radius.max(0.005); 3],
    };
    Ok(())
}

pub(crate) fn add_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
    let project = session.project();
    if project.collider(id).is_some() {
        Some("A collider is already attached. Edit its Shape instead.")
    } else if project.cameras.components.contains_key(&id) {
        Some("Camera objects do not support colliders yet.")
    } else if project
        .scene
        .nodes
        .iter()
        .any(|node| node.parent == Some(id))
    {
        Some("Colliders currently require a leaf object.")
    } else if project
        .rules
        .as_ref()
        .is_some_and(|rules| rules.pickups.contains(&id))
    {
        Some("Legacy pickups cannot have a physics body.")
    } else {
        None
    }
}

fn add_menu(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<bool> {
    ui.small("Physics");
    let reason = add_reason(session, id);
    for (shape, label) in [
        (ColliderShape::Box, "Box Collider"),
        (ColliderShape::Sphere, "Sphere Collider"),
    ] {
        let response = ui.add_enabled(reason.is_none(), egui::Button::new(label));
        let response = if let Some(reason) = reason {
            response.on_disabled_hover_text(reason)
        } else {
            response
        };
        if response.clicked() {
            ui.close_menu();
            add(session, id, shape)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn add(session: &mut ProjectSession, id: u32, shape: ColliderShape) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    let mut spec = BodySpec {
        node: id,
        half_extents: [0.5; 3],
        shape,
        collision: CollisionFilter::default(),
        dynamic: false,
    };
    fit(session, &mut spec)?;
    session.set_collider(id, spec)
}

fn inspect(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<()> {
    let ctx = ui.ctx().clone();
    let key = egui::Id::new("collider_remove_confirmation");
    let stamp = (session.document_generation(), session.revision(), id);
    let pending = ctx.data(|data| data.get_temp::<(u64, u64, u32)>(key));
    if pending.is_some() && pending != Some(stamp) {
        ctx.data_mut(|data| data.remove::<(u64, u64, u32)>(key));
    }
    let Some(mut spec) = session.project().collider(id).cloned() else {
        return Ok(());
    };
    ui.separator();

    let original = spec.clone();
    let mut refit = false;
    let mut remove = false;
    let player = session
        .project()
        .rules
        .as_ref()
        .is_some_and(|rules| rules.player == id);
    let native = session
        .project()
        .rules
        .as_ref()
        .is_some_and(|rules| rules.version == 3);
    let title = match spec.shape {
        ColliderShape::Box => "Box Collider",
        ColliderShape::Sphere => "Sphere Collider",
    };
    egui::CollapsingHeader::new(title)
        .id_salt(("collider", id))
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Shape");
                egui::ComboBox::from_id_salt(("collider_shape", id))
                    .selected_text(title)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut spec.shape, ColliderShape::Box, "Box");
                        ui.selectable_value(&mut spec.shape, ColliderShape::Sphere, "Sphere");
                    });
            });
            if spec.shape != original.shape {
                if spec.shape == ColliderShape::Sphere {
                    spec.half_extents = [spec.half_extents.into_iter().fold(0.0_f32, f32::max); 3];
                } else {
                    spec.half_extents = [spec.half_extents[0]; 3];
                }
            }
            ui.small("Centered on object · world units · axis-aligned box");
            match spec.shape {
                ColliderShape::Box => {
                    let mut size = spec.half_extents.map(|value| value * 2.0);
                    ui.label("Size");
                    ui.horizontal_wrapped(|ui| {
                        for (axis, value) in ["X ", "Y ", "Z "].into_iter().zip(&mut size) {
                            ui.add(
                                egui::DragValue::new(value)
                                    .speed(0.025)
                                    .range(0.01..=1000.0)
                                    .prefix(axis),
                            );
                        }
                    });
                    spec.half_extents = size.map(|value| value * 0.5);
                }
                ColliderShape::Sphere => {
                    let mut radius = spec.half_extents[0];
                    ui.horizontal(|ui| {
                        ui.label("Radius");
                        ui.add(
                            egui::DragValue::new(&mut radius)
                                .speed(0.025)
                                .range(0.005..=500.0),
                        );
                    });
                    spec.half_extents = [radius; 3];
                }
            }
            ui.add_enabled(
                !player,
                egui::Checkbox::new(&mut spec.dynamic, "Dynamic body"),
            )
            .on_hover_text(
                "Static when unchecked; dynamic bodies respond to gravity and collisions",
            );
            if player {
                ui.small("The gameplay player requires a dynamic body.");
            }
            egui::CollapsingHeader::new("Collision filtering")
                .id_salt(("collider_filter", id))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Layers (bit mask)");
                        ui.add(
                            egui::DragValue::new(&mut spec.collision.layers).range(1..=u32::MAX),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Mask");
                        ui.add(egui::DragValue::new(&mut spec.collision.mask));
                    });
                });
            ui.horizontal_wrapped(|ui| {
                refit = ui.button("Fit to Mesh").clicked();
                remove = ui.button("Remove Collider").clicked();
            });
        });
    if refit {
        fit(session, &mut spec)?;
    }
    if spec != original {
        session.set_collider(id, spec)?;
        ctx.request_repaint();
    }
    let stamp = (session.document_generation(), session.revision(), id);
    if remove {
        ctx.data_mut(|data| data.insert_temp(key, stamp));
        ctx.request_repaint();
    }
    if ctx.data(|data| data.get_temp::<(u64, u64, u32)>(key)) == Some(stamp) {
        let dialog = egui::Modal::new(key).show(&ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading("Remove Collider?");
            ui.label("The object and its mesh remain. Its physics body and collisions will be removed.");
            if player {
                if native {
                    ui.label("The native player binding will be cleared. External code may depend on it.");
                } else {
                    ui.label("Removing the required player body disables the old game objective and script. Other bodies remain.");
                }
            } else if native {
                ui.label("Linked native code may depend on this body.");
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    Some(false)
                } else if ui.button("Remove").clicked() {
                    Some(true)
                } else {
                    None
                }
            }).inner
        });
        let choice = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false));
        if let Some(confirmed) = choice {
            ctx.data_mut(|data| data.remove::<(u64, u64, u32)>(key));
            if confirmed {
                session.remove_collider(id, stamp.0, stamp.1)?;
            }
            ctx.request_repaint();
        }
    }
    Ok(())
}

/// World-space geometry exactly matching BodySpec's centered AABB or sphere.
fn wireframe(spec: &BodySpec, center: Vec3) -> Wireframe {
    let extents = Vec3::from_array(spec.half_extents);
    match spec.shape {
        ColliderShape::Box => {
            let corners: [Vec3; 8] = std::array::from_fn(|index| {
                center
                    + Vec3::new(
                        if index & 1 == 0 {
                            -extents.x
                        } else {
                            extents.x
                        },
                        if index & 2 == 0 {
                            -extents.y
                        } else {
                            extents.y
                        },
                        if index & 4 == 0 {
                            -extents.z
                        } else {
                            extents.z
                        },
                    )
            });
            let mut lines = Vec::with_capacity(12);
            for (index, &corner) in corners.iter().enumerate() {
                for axis in [1, 2, 4] {
                    if index & axis == 0 {
                        lines.push([corner, corners[index | axis]]);
                    }
                }
            }
            lines
        }
        ColliderShape::Sphere => {
            const STEPS: usize = 32;
            let mut lines = Vec::with_capacity(STEPS * 3);
            for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)] {
                let point = |index: usize| {
                    let angle = std::f32::consts::TAU * index as f32 / STEPS as f32;
                    center + (a * angle.cos() + b * angle.sin()) * extents.x
                };
                for i in 0..STEPS {
                    lines.push([point(i), point(i + 1)]);
                }
            }
            lines
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_menu_addition_does_not_replace_an_existing_collider() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut session = ProjectSession::new(&root).unwrap();
        let id = session.add_cube().unwrap();
        assert!(add_reason(&session, id).is_none());
        add(&mut session, id, ColliderShape::Box).unwrap();
        assert!(add_reason(&session, id).is_some());
        assert!(add(&mut session, id, ColliderShape::Sphere).is_err());
        assert_eq!(
            session.project().collider(id).unwrap().shape,
            ColliderShape::Box
        );
    }

    #[test]
    fn wireframes_match_physics_shape_and_world_center() {
        let center = Vec3::new(1.0, 2.0, 3.0);
        let mut spec = BodySpec {
            node: 1,
            half_extents: [0.5, 1.0, 2.0],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: false,
        };
        let lines = wireframe(&spec, center);
        assert_eq!(lines.len(), 12);
        for point in lines.into_iter().flatten() {
            assert_eq!((point - center).abs().to_array(), spec.half_extents);
        }
        spec.shape = ColliderShape::Sphere;
        spec.half_extents = [2.0; 3];
        let lines = wireframe(&spec, center);
        assert_eq!(lines.len(), 96);
        assert!(lines
            .into_iter()
            .flatten()
            .all(|point| ((point - center).length() - 2.0).abs() < 1e-5));
    }
}
