//! Shared context action and independent Add Object window content.
use crate::i18n::t;
use crate::interface_objects::Element;
use crate::shell::ProjectSession;
use axiom_assets::builtin::Primitive;
use axiom_project::LightKind;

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
    Light(LightKind),
    Audio,
    Particles,
    /// An empty object with the Event System and its input module.
    EventSystem,
    /// A screen Canvas with its Canvas Scaler and Graphic Raycaster (and an
    /// Event System when the scene has none), like Unity's UI › Canvas.
    Canvas,
    /// A ready element of the interface, on the canvas it is added to, the
    /// first one of the scene, or one that comes with it.
    Interface(Element),
    Mesh(Primitive),
}

impl ObjectType {
    pub fn name(self) -> &'static str {
        match self {
            Self::Empty => "Empty Object",
            Self::Camera => "Camera",
            Self::Light(light) => light.name(),
            Self::Audio => "Audio Source",
            Self::Particles => "Particle System",
            Self::EventSystem => "EventSystem",
            Self::Canvas => "Canvas",
            Self::Interface(element) => element.name(),
            Self::Mesh(primitive) => primitive.name(),
        }
    }

    /// Parse a snake_case type name such as `point_light` or `cube`.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "empty" => Self::Empty,
            "camera" => Self::Camera,
            "directional_light" => Self::Light(LightKind::Directional),
            "point_light" => Self::Light(LightKind::Point),
            "spot_light" => Self::Light(LightKind::Spot),
            "audio_source" => Self::Audio,
            "particle_system" => Self::Particles,
            "event_system" => Self::EventSystem,
            "canvas" => Self::Canvas,
            _ => match Element::parse(name) {
                Some(element) => Self::Interface(element),
                None => Self::Mesh(
                    Primitive::ALL
                        .into_iter()
                        .find(|primitive| primitive.name().eq_ignore_ascii_case(name))?,
                ),
            },
        })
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
        if ui.button(t("Добавить объект")).clicked() {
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
                t(&format!("Удалить объекты ({count})"))
            } else {
                t("Удалить объект")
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
    All,
    Empty,
    ThreeD,
    TwoD,
    Light,
    Audio,
    Effects,
    Camera,
    Canvas,
}

/// One entry of the catalog: what it creates and how it is described.
struct Item {
    kind: ObjectType,
    icon: &'static str,
    title: &'static str,
    hint: &'static str,
}

const fn mesh(primitive: Primitive, icon: &'static str, hint: &'static str) -> Item {
    Item {
        kind: ObjectType::Mesh(primitive),
        icon,
        title: "",
        hint,
    }
}

const EMPTY: [Item; 1] = [Item {
    kind: ObjectType::Empty,
    icon: "empty",
    title: "Empty Object",
    hint: "Пустой объект: группа или точка привязки",
}];
const THREE_D: [Item; 5] = [
    mesh(Primitive::Cube, "cube", "Куб 1×1×1"),
    mesh(Primitive::Sphere, "sphere", "Сфера диаметром 1"),
    mesh(Primitive::Cylinder, "cylinder", "Цилиндр"),
    mesh(Primitive::Capsule, "capsule", "Капсула: тело персонажа"),
    mesh(Primitive::Plane, "plane", "Плоскость: пол или земля"),
];
const TWO_D: [Item; 2] = [
    mesh(Primitive::Quad, "quad", "Квадрат 1×1"),
    mesh(Primitive::Circle, "circle", "Круг"),
];
const LIGHTS: [Item; 3] = [
    Item {
        kind: ObjectType::Light(LightKind::Directional),
        icon: "directional_light",
        title: "",
        hint: "Направленный свет, как солнце: вся сцена и тени",
    },
    Item {
        kind: ObjectType::Light(LightKind::Point),
        icon: "point_light",
        title: "",
        hint: "Точечный свет, как лампа: во все стороны",
    },
    Item {
        kind: ObjectType::Light(LightKind::Spot),
        icon: "spot_light",
        title: "",
        hint: "Прожектор: конус света",
    },
];
const AUDIO: [Item; 1] = [Item {
    kind: ObjectType::Audio,
    icon: "speaker",
    title: "",
    hint: "Звук или музыка: wav, ogg, mp3",
}];
const EFFECTS: [Item; 1] = [Item {
    kind: ObjectType::Particles,
    icon: "particles",
    title: "",
    hint: "Огонь, искры, дым, магия",
}];
const CAMERAS: [Item; 1] = [Item {
    kind: ObjectType::Camera,
    icon: "camera",
    title: "",
    hint: "Вид игрока в игре",
}];

impl Item {
    fn title(&self) -> &'static str {
        if self.title.is_empty() {
            self.kind.name()
        } else {
            self.title
        }
    }
}

impl Category {
    const ALL: [Self; 9] = [
        Self::All,
        Self::Empty,
        Self::ThreeD,
        Self::TwoD,
        Self::Light,
        Self::Audio,
        Self::Effects,
        Self::Camera,
        Self::Canvas,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::All => "Все объекты",
            Self::Empty => "Пустой",
            Self::ThreeD => "3D-объекты",
            Self::TwoD => "2D",
            Self::Light => "Свет",
            Self::Audio => "Аудио",
            Self::Effects => "Эффекты",
            Self::Camera => "Камера",
            Self::Canvas => "UI",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::All => "object",
            Self::Empty => "empty",
            Self::ThreeD => "cube",
            Self::TwoD => "quad",
            Self::Light => "light",
            Self::Audio => "speaker",
            Self::Effects => "particles",
            Self::Camera => "camera",
            Self::Canvas => "canvas",
        }
    }

    fn items(self) -> Vec<&'static Item> {
        let groups: &[&'static [Item]] = match self {
            Self::All => &[
                &EMPTY, &THREE_D, &TWO_D, &LIGHTS, &AUDIO, &EFFECTS, &CAMERAS,
            ],
            Self::Empty => &[&EMPTY],
            Self::ThreeD => &[&THREE_D],
            Self::TwoD => &[&TWO_D],
            Self::Light => &[&LIGHTS],
            Self::Audio => &[&AUDIO],
            Self::Effects => &[&EFFECTS],
            Self::Camera => &[&CAMERAS],
            Self::Canvas => &[],
        };
        groups.iter().flat_map(|group| group.iter()).collect()
    }
}

pub struct ObjectCatalog {
    request: AddRequest,
    category: Category,
    search: String,
    focused: bool,
    error: String,
}

/// Minimum tile width and the tile height; tiles stretch to fill a row.
const TILE_MIN: f32 = 118.0;
const TILE_HEIGHT: f32 = 116.0;

impl ObjectCatalog {
    pub fn new(request: AddRequest) -> Self {
        Self {
            request,
            category: Category::default(),
            search: String::new(),
            focused: false,
            error: String::new(),
        }
    }

    /// Items shown: the category, or matches across all when searching.
    fn shown(&self) -> Vec<&'static Item> {
        let query = self.search.trim().to_lowercase();
        if query.is_empty() {
            return self.category.items();
        }
        Category::All
            .items()
            .into_iter()
            .filter(|item| {
                crate::i18n::matches(item.title(), &query)
                    || crate::i18n::matches(item.hint, &query)
            })
            .collect()
    }

    /// Shown items in titled groups: "All" lists every category.
    fn groups(&self) -> Vec<(Option<&'static str>, Vec<&'static Item>)> {
        if self.search.trim().is_empty() && self.category == Category::All {
            Category::ALL
                .into_iter()
                .filter(|category| !matches!(category, Category::All | Category::Canvas))
                .map(|category| (Some(category.name()), category.items()))
                .collect()
        } else {
            vec![(None, self.shown())]
        }
    }

    fn create(&mut self, session: &mut ProjectSession, kind: ObjectType) -> bool {
        match session.add_object(self.request, kind) {
            Ok(_) => true,
            Err(error) => {
                self.error = error.to_string();
                false
            }
        }
    }

    /// Return true after creation, on Esc, or if the project was replaced.
    pub fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession) -> bool {
        if session.document_generation() != self.request.generation {
            return true;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            return true;
        }
        // A WASM provider of `object_catalog_view` draws the whole window;
        // it closes it with `project_session.close_add_object`.
        if session.catalog_target().is_none() {
            return true;
        }
        if crate::wasm_panels::catalog_active() {
            egui::CentralPanel::default()
                .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(12))
                .show(ctx, |ui| {
                    crate::wasm_panels::catalog_view(ui);
                });
            return false;
        }
        let accent = ctx.style().visuals.selection.bg_fill;
        let parent = self.request.parent.and_then(|id| {
            session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.name.clone())
        });
        let mut close = false;
        egui::TopBottomPanel::top("catalog_header")
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(16, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(t("Добавить объект"))
                            .size(19.0)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let place = match &parent {
                            Some(name) => t(&format!("внутрь «{name}»")),
                            None => t("в корень сцены"),
                        };
                        ui.weak(place);
                    });
                });
                ui.add_space(8.0);
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(t("🔍  Поиск: куб, свет, камера…"))
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(8, 6)),
                );
                if !self.focused {
                    search.request_focus();
                    self.focused = true;
                }
                if search.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    if let Some(item) = self.shown().first() {
                        close |= self.create(session, item.kind);
                    }
                }
            });
        egui::TopBottomPanel::bottom("catalog_footer")
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(16, 6)),
            )
            .show(ctx, |ui| {
                if self.error.is_empty() {
                    ui.weak(t(
                        "Клик — создать  ·  Enter — первый найденный  ·  Esc — закрыть",
                    ));
                } else {
                    ui.colored_label(ui.visuals().error_fg_color, t(&self.error));
                }
            });
        egui::SidePanel::left("object_categories")
            .exact_width(176.0)
            .resizable(false)
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(8, 10)),
            )
            .show(ctx, |ui| {
                let searching = !self.search.trim().is_empty();
                for category in Category::ALL {
                    let count = category.items().len();
                    let selected = !searching && self.category == category;
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 30.0),
                        egui::Sense::click(),
                    );
                    let visuals = ui.visuals().clone();
                    let fill = if selected {
                        accent
                    } else if response.hovered() {
                        visuals.widgets.hovered.weak_bg_fill
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let painter = ui.painter();
                    painter.rect_filled(rect, 6.0, fill);
                    let icon = egui::Rect::from_center_size(
                        rect.left_center() + egui::vec2(18.0, 0.0),
                        egui::vec2(18.0, 18.0),
                    );
                    crate::wasm_widgets::paint_icon(painter, icon, category.icon(), &visuals);
                    let text = if selected {
                        visuals.selection.stroke.color
                    } else {
                        visuals.text_color()
                    };
                    painter.text(
                        rect.left_center() + egui::vec2(36.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        t(category.name()),
                        egui::FontId::proportional(14.0),
                        text,
                    );
                    let badge = if count == 0 {
                        t("скоро")
                    } else {
                        count.to_string()
                    };
                    painter.text(
                        rect.right_center() - egui::vec2(10.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        badge,
                        egui::FontId::proportional(11.0),
                        if selected {
                            text.gamma_multiply(0.75)
                        } else {
                            visuals.weak_text_color()
                        },
                    );
                    if response.clicked() {
                        self.category = category;
                        self.search.clear();
                    }
                    ui.add_space(2.0);
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(16))
            .show(ctx, |ui| {
                let groups = self.groups();
                let searching = !self.search.trim().is_empty();
                let total: usize = groups.iter().map(|(_, items)| items.len()).sum();
                let title = if searching {
                    t(&format!("Найдено: {total}"))
                } else {
                    t(self.category.name())
                };
                ui.label(egui::RichText::new(title).size(16.0).strong());
                ui.add_space(8.0);
                if total == 0 {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.weak(t("Ничего не найдено"));
                    });
                    return;
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let gap = 10.0;
                        let width = ui.available_width() - 4.0;
                        let columns = ((width + gap) / (TILE_MIN + gap)).floor().max(1.0);
                        let tile_width = (width - gap * (columns - 1.0)) / columns;
                        let size = egui::vec2(tile_width, TILE_HEIGHT);
                        for (header, items) in groups {
                            if items.is_empty() {
                                continue;
                            }
                            if let Some(header) = header {
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(t(header).to_uppercase())
                                        .size(11.0)
                                        .color(ui.visuals().weak_text_color()),
                                );
                                ui.add_space(2.0);
                            }
                            for row in items.chunks(columns as usize) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    for item in row {
                                        if tile(ui, item, size, accent).clicked() {
                                            close |= self.create(session, item.kind);
                                        }
                                    }
                                });
                                ui.add_space(gap - ui.spacing().item_spacing.y);
                            }
                            ui.add_space(6.0);
                        }
                    });
            });
        close
    }
}

/// A clickable card: large icon, name and a one-line description.
fn tile(ui: &mut egui::Ui, item: &Item, size: egui::Vec2, accent: egui::Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.visuals().clone();
    let hovered = response.hovered();
    let fill = if hovered {
        accent.gamma_multiply(0.22)
    } else {
        visuals.faint_bg_color
    };
    let stroke = if hovered {
        egui::Stroke::new(1.5_f32, accent)
    } else {
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color)
    };
    let painter = ui.painter();
    painter.rect(rect, 10.0, fill, stroke, egui::StrokeKind::Inside);
    let icon = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 34.0),
        egui::vec2(42.0, 42.0),
    );
    crate::wasm_widgets::paint_icon(painter, icon, item.icon, &visuals);
    painter.text(
        egui::pos2(rect.center().x, rect.top() + 70.0),
        egui::Align2::CENTER_CENTER,
        item.title(),
        egui::FontId::proportional(13.5),
        visuals.strong_text_color(),
    );
    let mut job = egui::text::LayoutJob::simple(
        item.hint.to_owned(),
        egui::FontId::proportional(11.0),
        visuals.weak_text_color(),
        rect.width() - 16.0,
    );
    job.halign = egui::Align::Center;
    let hint = painter.layout_job(job);
    painter.galley(
        egui::pos2(rect.center().x, rect.top() + 82.0),
        hint,
        visuals.weak_text_color(),
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
