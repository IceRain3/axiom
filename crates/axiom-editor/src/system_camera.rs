//! Replaceable camera inspector provider. All edits target ProjectSession.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_core::{Plugin, PluginContext, Provider, Requirement, Result};

pub const CAMERA_ROLE: &str = "camera";
pub const CAMERA_REVISION: u32 = 1;
pub static CAMERA_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

#[derive(Clone, Copy)]
pub struct CameraDriver {
    pub inspect: fn(&mut egui::Ui, &mut ProjectSession, u32) -> Result<()>,
}

struct SystemCamera;
impl Plugin for SystemCamera {
    fn name(&self) -> &'static str {
        CAMERA_ROLE
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(CameraDriver { inspect })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemCamera,
        CAMERA_REVISION,
        "system_camera",
        1,
        &CAMERA_REQUIREMENTS,
    )
}

fn inspect(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<()> {
    let Some(mut settings) = session.project().cameras.components.get(&id).copied() else {
        return Ok(());
    };
    let mut main = session.project().cameras.main == Some(id);
    let mut changed = false;
    ui.separator();
    egui::CollapsingHeader::new("Camera")
        .default_open(true)
        .show(ui, |ui| {
            ui.label("Perspective");
            changed |= ui.checkbox(&mut main, "Main Camera").changed();
            ui.label("Field of View");
            changed |= ui
                .add(egui::Slider::new(&mut settings.fov_degrees, 10.0..=120.0).suffix("°"))
                .changed();
            ui.small("Forward: local -Z · World up: +Y");
        });
    if changed {
        session.edit_camera(id, settings, main)?;
        ui.ctx().request_repaint();
    }
    Ok(())
}
