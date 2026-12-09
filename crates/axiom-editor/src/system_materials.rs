//! Replaceable material authoring provider: shared surfaces and shaders.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_assets::surfaces::{SurfaceMaterial, SurfaceShader};
use axiom_core::{Plugin, PluginContext, Provider, Requirement, Result};
use std::path::Path;

pub const MATERIALS_ROLE: &str = "materials";
pub const MATERIALS_REVISION: u32 = 1;
pub static MATERIALS_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

#[derive(Clone, Copy)]
pub struct MaterialDriver {
    pub inspect: fn(&mut egui::Ui, &mut ProjectSession, u32) -> Result<()>,
}

struct SystemMaterials;
impl Plugin for SystemMaterials {
    fn name(&self) -> &'static str {
        MATERIALS_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(MaterialDriver { inspect })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemMaterials,
        MATERIALS_REVISION,
        "system_materials",
        1,
        &MATERIALS_REQUIREMENTS,
    )
}

fn shader_name(shader: SurfaceShader) -> &'static str {
    match shader {
        SurfaceShader::Standard => "Standard (PBR)",
        SurfaceShader::Legacy => "Legacy Lit",
        SurfaceShader::Unlit => "Unlit",
        SurfaceShader::Custom => "Custom WGSL",
    }
}

#[derive(Clone)]
struct NewMaterial {
    stamp: (u64, u64, u32),
    name: String,
    error: String,
}

#[derive(Clone)]
struct Draft {
    original: SurfaceMaterial,
    value: SurfaceMaterial,
    error: String,
}

#[derive(Clone)]
struct Resources {
    paths: Vec<String>,
    error: String,
}

fn resources(root: &Path) -> Resources {
    match crate::system_explorer::material_resource_paths(root) {
        Ok(paths) => Resources {
            paths,
            error: String::new(),
        },
        Err(error) => Resources {
            paths: Vec::new(),
            error: error.to_string(),
        },
    }
}

fn resource_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<String>,
    paths: &[String],
    shader: bool,
) {
    ui.label(label);
    egui::ComboBox::from_id_salt(label)
        .selected_text(
            value
                .as_deref()
                .filter(|path| !path.is_empty())
                .unwrap_or("None"),
        )
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            if ui.selectable_label(value.is_none(), "None").clicked() {
                *value = None;
            }
            for path in paths
                .iter()
                .filter(|path| path.ends_with(".wgsl") == shader)
            {
                if ui
                    .selectable_label(value.as_ref() == Some(path), path)
                    .clicked()
                {
                    *value = Some(path.clone());
                }
            }
        });
}

fn edit(ui: &mut egui::Ui, session: &mut ProjectSession, name: &str, material: SurfaceMaterial) {
    let ctx = ui.ctx().clone();
    let draft_id = egui::Id::new(("surface_draft", session.document_generation(), name));
    let mut draft = ctx
        .data(|data| data.get_temp::<Draft>(draft_id))
        .unwrap_or_else(|| Draft {
            original: material.clone(),
            value: material.clone(),
            error: String::new(),
        });
    let resource_id = egui::Id::new(("surface_resources", session.document_generation()));
    let mut list = ctx
        .data(|data| data.get_temp::<Resources>(resource_id))
        .unwrap_or_else(|| resources(session.root()));
    if ui.button("Refresh Resources").clicked() {
        list = resources(session.root());
    }
    if !list.error.is_empty() {
        ui.small(&list.error);
    }
    if draft.original != material {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "Material changed in another Inspector. Revert to load it.",
        );
    }
    let previous_shader = draft.value.shader;
    egui::ComboBox::from_id_salt("surface_shader")
        .selected_text(shader_name(draft.value.shader))
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            for shader in [
                SurfaceShader::Standard,
                SurfaceShader::Legacy,
                SurfaceShader::Unlit,
                SurfaceShader::Custom,
            ] {
                ui.selectable_value(&mut draft.value.shader, shader, shader_name(shader));
            }
        });
    if previous_shader != draft.value.shader {
        draft.value.custom_shader = (draft.value.shader == SurfaceShader::Custom).then(String::new);
    }
    if draft.value.shader == SurfaceShader::Custom {
        resource_field(
            ui,
            "Shader File",
            &mut draft.value.custom_shader,
            &list.paths,
            true,
        );
        ui.small("WGSL custom_shade extension; validated on Apply.");
    }
    ui.horizontal(|ui| {
        ui.label("Base Color");
        ui.color_edit_button_rgba_unmultiplied(&mut draft.value.tint);
    });
    resource_field(
        ui,
        "Albedo Texture",
        &mut draft.value.albedo,
        &list.paths,
        false,
    );
    if draft.value.shader != SurfaceShader::Unlit {
        resource_field(
            ui,
            "Normal Map",
            &mut draft.value.normal,
            &list.paths,
            false,
        );
        if draft.value.normal.is_some() {
            ui.add(egui::Slider::new(&mut draft.value.normal_strength, 0.0..=2.0).text("Strength"));
            ui.checkbox(&mut draft.value.normal_flip_y, "Flip Normal Y");
        }
    }
    if matches!(
        draft.value.shader,
        SurfaceShader::Standard | SurfaceShader::Custom
    ) {
        ui.add(egui::Slider::new(&mut draft.value.pbr.metallic, 0.0..=1.0).text("Metallic"));
        resource_field(
            ui,
            "Metallic Map",
            &mut draft.value.metallic_map,
            &list.paths,
            false,
        );
        ui.add(egui::Slider::new(&mut draft.value.pbr.roughness, 0.045..=1.0).text("Roughness"));
        resource_field(
            ui,
            "Roughness Map",
            &mut draft.value.roughness_map,
            &list.paths,
            false,
        );
        ui.small("Maps multiply their factors using the red channel (linear).");
        ui.label("Emission (linear RGB)");
        ui.horizontal_wrapped(|ui| {
            for (label, value) in ["R ", "G ", "B "]
                .into_iter()
                .zip(&mut draft.value.pbr.emissive)
            {
                ui.add(
                    egui::DragValue::new(value)
                        .prefix(label)
                        .speed(0.02)
                        .range(0.0..=16.0),
                );
            }
        });
    }
    ui.small("Opaque materials. Changes affect every object using this named material.");
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                draft.value != draft.original && draft.original == material,
                egui::Button::new("Apply"),
            )
            .clicked()
        {
            match session.edit_material(name, draft.value.clone()) {
                Ok(()) => {
                    draft.original = draft.value.clone();
                    draft.error.clear();
                    ctx.request_repaint();
                }
                Err(error) => draft.error = error.to_string(),
            }
        }
        if ui.button("Revert").clicked() {
            draft.original = material.clone();
            draft.value = material;
            draft.error.clear();
        }
    });
    if !draft.error.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, &draft.error);
    }
    ctx.data_mut(|data| {
        data.insert_temp(draft_id, draft);
        data.insert_temp(resource_id, list);
    });
}

fn inspect(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<()> {
    let Some(mesh) = session
        .project()
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .and_then(|node| node.asset.clone())
    else {
        return Ok(());
    };
    let ctx = ui.ctx().clone();
    let key = egui::Id::new("create_surface_material");
    let stamp = (session.document_generation(), session.revision(), id);
    if let Some(mut pending) = ctx.data(|data| data.get_temp::<NewMaterial>(key)) {
        if pending.stamp != stamp {
            ctx.data_mut(|data| data.remove::<NewMaterial>(key));
        } else {
            let dialog = egui::Modal::new(key).show(&ctx, |ui| {
                ui.set_max_width(360.0);
                ui.heading("New Material");
                ui.label("Material name");
                ui.add(
                    egui::TextEdit::singleline(&mut pending.name)
                        .hint_text("Metal")
                        .char_limit(80),
                );
                if !pending.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &pending.error);
                }
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        Some(false)
                    } else if ui
                        .add_enabled(!pending.name.trim().is_empty(), egui::Button::new("Create"))
                        .clicked()
                    {
                        Some(true)
                    } else {
                        None
                    }
                })
                .inner
            });
            let choice = dialog
                .inner
                .or_else(|| dialog.should_close().then_some(false));
            if choice == Some(true) {
                match session.new_material(id, pending.name.trim().to_owned()) {
                    Ok(()) => ctx.data_mut(|data| data.remove::<NewMaterial>(key)),
                    Err(error) => {
                        pending.error = error.to_string();
                        ctx.data_mut(|data| data.insert_temp(key, pending));
                    }
                }
            } else if choice == Some(false) {
                ctx.data_mut(|data| data.remove::<NewMaterial>(key));
            } else {
                ctx.data_mut(|data| data.insert_temp(key, pending));
            }
            if choice.is_some() {
                ctx.request_repaint();
            }
        }
    }
    let assigned = session.project().surfaces.assignments.get(&id).cloned();
    let names: Vec<_> = session
        .project()
        .surfaces
        .materials
        .keys()
        .cloned()
        .collect();
    let mut next = assigned.clone();
    let mut create = false;
    ui.separator();
    egui::CollapsingHeader::new("Material").id_salt(("surface", id)).default_open(true).show(ui, |ui| -> Result<()> {
        egui::ComboBox::from_id_salt(("material_choice", id))
            .selected_text(assigned.as_deref().unwrap_or("Mesh Default"))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut next, None, "Mesh Default");
                for name in names {
                    ui.selectable_value(&mut next, Some(name.clone()), name);
                }
                ui.separator();
                create = ui.button("New Material...").clicked();
            });
        if next != assigned {
            session.assign_material(id, next)?;
            ctx.request_repaint();
        }
        if create {
            ctx.data_mut(|data| data.insert_temp(key, NewMaterial { stamp: (session.document_generation(), session.revision(), id), name: String::new(), error: String::new() }));
            ctx.request_repaint();
        }
        if let Some(name) = session.project().surfaces.assignments.get(&id).cloned() {
            if let Some(material) = session.project().surfaces.materials.get(&name).cloned() {
                edit(ui, session, &name, material);
            }
        } else if let Some(settings) = session.project().visual.materials.get(&mesh) {
            ui.label(if settings.pbr.is_some() { "Standard (PBR)" } else { "Legacy Lit" });
            ui.small("Mesh default material. Choose or create a named material to customize this object.");
        }
        Ok(())
    }).body_returned.unwrap_or(Ok(()))
}
