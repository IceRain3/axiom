//! Shared context action and independent Add Object window content.
use crate::shell::ProjectSession;
use axiom_assets::builtin::Primitive;

#[derive(Clone, Copy, Debug)]
pub struct AddRequest {
    pub parent: Option<u32>,
    pub generation: u64,
}

#[derive(Clone, Debug)]
pub struct DeleteRequest {
    pub ids: Vec<u32>,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum ObjectType {
    Empty,
    Camera,
    Mesh(Primitive),
}

impl ObjectType {
    pub fn name(self) -> &'static str {
        match self {
            Self::Empty => "Empty Object",
            Self::Camera => "Camera",
            Self::Mesh(primitive) => primitive.name(),
        }
    }
}

/// Both surfaces use the exact same menu and enqueue the same typed action.
/// egui opens a context menu on a secondary click, not a camera drag.
pub fn context_menu(response: &egui::Response, session: &mut ProjectSession, parent: Option<u32>) {
    if response.secondary_clicked() {
        // Right-clicking a selected object keeps a multi-selection.
        if parent.is_none_or(|id| !session.selection().contains(&id)) {
            let _ = session.select(parent);
        }
        response.request_focus();
        response.ctx.request_repaint();
    }
    response.context_menu(|ui| {
        if ui.button("Добавить объект").clicked() {
            session.request_add_object(parent);
            ui.close_menu();
        }
        if parent.is_some() {
            let entries = crate::wasm_panels::plugin_context_entries();
            if !entries.is_empty() {
                ui.separator();
                crate::wasm_panels::menu_buttons(ui, &entries);
                ui.separator();
            }
            let count = session.selection().len();
            let label = if count > 1 {
                format!("Удалить объекты ({count})")
            } else {
                "Удалить объект".into()
            };
            if ui
                .add(egui::Button::new(label).shortcut_text("Delete"))
                .clicked()
            {
                session.request_delete_many(session.selection().to_vec());
                ui.close_menu();
                ui.ctx().request_repaint();
            }
        }
    });
}

/// Delete is accepted only by a focused scene/hierarchy object, never text fields.
pub fn delete_key(response: &egui::Response, session: &mut ProjectSession) {
    if response.has_focus()
        && response
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
    {
        let ids = session.selection().to_vec();
        if !ids.is_empty() {
            session.request_delete_many(ids);
            response.ctx.request_repaint();
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Category {
    #[default]
    Empty,
    ThreeD,
    TwoD,
    Camera,
    Canvas,
}

impl Category {
    const ALL: [Self; 5] = [
        Self::Empty,
        Self::ThreeD,
        Self::TwoD,
        Self::Camera,
        Self::Canvas,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Empty => "Empty Object",
            Self::ThreeD => "3D",
            Self::TwoD => "2D",
            Self::Camera => "Camera",
            Self::Canvas => "Canvas",
        }
    }
    fn items(self) -> &'static [ObjectType] {
        match self {
            Self::Empty => &[ObjectType::Empty],
            Self::ThreeD => &[
                ObjectType::Mesh(Primitive::Cube),
                ObjectType::Mesh(Primitive::Sphere),
                ObjectType::Mesh(Primitive::Cylinder),
                ObjectType::Mesh(Primitive::Capsule),
                ObjectType::Mesh(Primitive::Plane),
                ObjectType::Mesh(Primitive::Quad),
            ],
            Self::TwoD => &[
                ObjectType::Mesh(Primitive::Quad),
                ObjectType::Mesh(Primitive::Circle),
            ],
            Self::Camera => &[ObjectType::Camera],
            Self::Canvas => &[],
        }
    }
}

pub struct ObjectCatalog {
    request: AddRequest,
    category: Category,
    error: String,
}

impl ObjectCatalog {
    pub fn new(request: AddRequest) -> Self {
        Self {
            request,
            category: Category::default(),
            error: String::new(),
        }
    }

    /// Return true after creation or if the originating project was replaced.
    pub fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession) -> bool {
        if session.document_generation() != self.request.generation {
            return true;
        }
        egui::SidePanel::left("object_categories")
            .exact_width(164.0)
            .resizable(false)
            .show(ctx, |ui| {
                for category in Category::ALL {
                    ui.horizontal(|ui| {
                        category_icon(ui, category);
                        ui.selectable_value(&mut self.category, category, category.name());
                    });
                }
            });
        let mut close = false;
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.category == Category::Canvas {
                ui.add_enabled(false, egui::Button::new("Canvas"));
                ui.small("UI renderer is not implemented yet.");
                return;
            }
            if !self.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &self.error);
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for &kind in self.category.items() {
                        if ui
                            .add_sized([ui.available_width(), 30.0], egui::Button::new(kind.name()))
                            .clicked()
                        {
                            match session.add_object(self.request, kind) {
                                Ok(_) => close = true,
                                Err(error) => self.error = error.to_string(),
                            }
                            break;
                        }
                    }
                });
        });
        close
    }
}

// Vector icons use egui painting instead of relying on platform emoji fonts.
fn category_icon(ui: &mut egui::Ui, category: Category) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(23., 23.), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let s = egui::Stroke::new(1.5_f32, ui.visuals().text_color());
    let c = rect.center();
    let at = |x, y| c + egui::vec2(x, y);
    match category {
        Category::Empty => {
            p.line_segment([at(-7., 0.), at(7., 0.)], s);
            p.line_segment([at(0., -7.), at(0., 7.)], s);
            p.circle_stroke(c, 4., s);
        }
        Category::ThreeD => {
            for (a, b) in [
                ((-8., -4.), (0., -9.)),
                ((0., -9.), (8., -4.)),
                ((8., -4.), (0., 1.)),
                ((0., 1.), (-8., -4.)),
                ((-8., -4.), (-8., 5.)),
                ((8., -4.), (8., 5.)),
                ((0., 1.), (0., 10.)),
                ((-8., 5.), (0., 10.)),
                ((0., 10.), (8., 5.)),
            ] {
                p.line_segment([at(a.0, a.1), at(b.0, b.1)], s);
            }
        }
        Category::TwoD => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(15., 15.)),
                1.,
                s,
                egui::StrokeKind::Inside,
            );
        }
        Category::Camera => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(13., 11.)),
                2.,
                s,
                egui::StrokeKind::Inside,
            );
            p.line_segment([at(6., -3.), at(10., -6.)], s);
            p.line_segment([at(10., -6.), at(10., 6.)], s);
            p.line_segment([at(10., 6.), at(6., 3.)], s);
        }
        Category::Canvas => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(18., 13.)),
                1.,
                s,
                egui::StrokeKind::Inside,
            );
            p.line_segment([at(-4., 9.), at(4., 9.)], s);
            p.line_segment([at(0., 6.), at(0., 9.)], s);
        }
    }
}
