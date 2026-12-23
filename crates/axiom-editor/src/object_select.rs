//! The choice from a list in plugin panels. Long lists, and those with the
//! objects of the scene ([`SceneObjects`]), have a search field and draw
//! only the rows in sight, so a list of any length is whole.
use crate::i18n::t;
use crate::shell::ProjectSession;
use axiom_plugin_sdk::ui::SceneObjects;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// Longer lists get a search field.
const SHORT: usize = 12;
const LIST_HEIGHT: f32 = 300.0;

/// The names of the scene's objects at a revision of the project.
#[derive(Default)]
struct Names {
    revision: (u64, u64),
    /// Goes up with every new list, for what was found in the last one.
    version: u64,
    objects: Vec<Object>,
    places: HashMap<u32, usize>,
}

struct Object {
    id: u32,
    parent: Option<u32>,
    name: String,
}

thread_local! {
    static NAMES: RefCell<Names> = RefCell::default();
}

/// Take in the objects of the open scene, when it changed.
pub(crate) fn list(session: Option<&ProjectSession>) {
    NAMES.with_borrow_mut(|names| {
        let revision = session.map_or((0, 0), |session| {
            (session.document_generation(), session.revision())
        });
        if names.version > 0 && names.revision == revision {
            return;
        }
        names.revision = revision;
        names.version += 1;
        names.objects.clear();
        let project = session.map(ProjectSession::project);
        let nodes = project.into_iter().flat_map(|project| project.objects());
        names.objects.extend(nodes.map(|node| Object {
            id: node.id,
            parent: node.parent,
            name: node.name.clone(),
        }));
        let places = names.objects.iter().enumerate();
        names.places = places.map(|(at, object)| (object.id, at)).collect();
    });
}

fn label(object: &Object) -> String {
    format!("{} ({})", object.name, object.id)
}

/// The id in a label `"Name (id)"`.
fn id_in(label: &str) -> Option<u32> {
    label.rsplit_once(" (")?.1.strip_suffix(')')?.parse().ok()
}

impl Names {
    fn below(&self, object: &Object, above: u32) -> bool {
        let mut parent = object.parent;
        for _ in 0..=self.objects.len() {
            match parent {
                Some(id) if id == above => return true,
                Some(id) => {
                    let place = self.places.get(&id);
                    parent = place.and_then(|at| self.objects[*at].parent);
                }
                None => return false,
            }
        }
        false
    }

    /// Places of the objects a list offers whose labels contain `query`
    /// (small letters).
    fn found(&self, wanted: &SceneObjects, query: &str) -> Vec<usize> {
        let offered = |object: &Object| {
            wanted.except != Some(object.id)
                && wanted.under.is_none_or(|above| self.below(object, above))
                && (query.is_empty() || label(object).to_lowercase().contains(query))
        };
        let objects = self.objects.iter().enumerate();
        objects
            .filter(|(_, object)| offered(object))
            .map(|(at, _)| at)
            .collect()
    }
}

/// What is searched for in an open list, and what was found.
#[derive(Clone, Default)]
struct Search {
    /// The pass it was last drawn in: a list opened anew begins empty.
    pass: u64,
    query: String,
    version: u64,
    options: Arc<Vec<usize>>,
    objects: Arc<Vec<usize>>,
}

/// A list to choose from; returns another choice than `value` once made.
pub(crate) fn select(
    ui: &mut egui::Ui,
    action: &str,
    value: &str,
    options: &[String],
    objects: Option<&SceneObjects>,
    width: Option<f32>,
) -> Option<String> {
    let id = ui.id().with(("wasm_select", action));
    // The plugin may know an object by its number only.
    let current = objects.and_then(|_| {
        let id = id_in(value)?;
        NAMES.with_borrow(|names| Some(label(&names.objects[*names.places.get(&id)?])))
    });
    let shown = current.clone().unwrap_or_else(|| t(value).to_string());
    let value = current.as_deref().unwrap_or(value);
    let mut field = egui::ComboBox::from_id_salt(id).selected_text(shown);
    if let Some(width) = width {
        field = field.width(width).truncate();
    }
    let mut chosen = None;
    if objects.is_none() && options.len() <= SHORT {
        field.show_ui(ui, |ui| {
            for option in options {
                if ui.selectable_label(option == value, t(option)).clicked() {
                    chosen = Some(option.clone());
                }
            }
        });
    } else {
        field
            .height(LIST_HEIGHT + 60.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                chosen = long_list(ui, id.with("search"), value, options, objects);
                if chosen.is_some() {
                    ui.memory_mut(|memory| memory.close_popup());
                }
            });
    }
    chosen.filter(|chosen| chosen != value)
}

fn long_list(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &str,
    options: &[String],
    objects: Option<&SceneObjects>,
) -> Option<String> {
    let pass = ui.ctx().cumulative_pass_nr();
    let mut search: Search = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    let opened = search.pass == 0 || search.pass + 1 < pass;
    if opened {
        search = Search::default();
    }
    search.pass = pass;
    ui.set_min_width(240.0);
    let field = ui.add(
        egui::TextEdit::singleline(&mut search.query)
            .hint_text(t("🔍 Поиск"))
            .desired_width(f32::INFINITY),
    );
    if opened {
        field.request_focus();
    }
    let chosen = NAMES.with_borrow(|names| {
        if opened || field.changed() || search.version != names.version {
            let query = search.query.trim().to_lowercase();
            let matches =
                |option: &str| query.is_empty() || t(option).to_lowercase().contains(&query);
            let places = options.iter().enumerate();
            search.options = Arc::new(
                places
                    .filter(|(_, option)| matches(option))
                    .map(|(at, _)| at)
                    .collect(),
            );
            let found = objects.map(|wanted| names.found(wanted, &query));
            search.objects = Arc::new(found.unwrap_or_default());
            search.version = names.version;
        }
        let (first, count) = (
            search.options.len(),
            search.options.len() + search.objects.len(),
        );
        if count == 0 {
            ui.weak(t("Ничего не найдено"));
        }
        let mut chosen = None;
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(LIST_HEIGHT)
            .auto_shrink([false, true])
            .show_rows(ui, height, count, |ui, rows| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                for row in rows {
                    let (label, text) = if row < first {
                        let option = &options[search.options[row]];
                        (option.clone(), t(option).to_string())
                    } else {
                        let label = label(&names.objects[search.objects[row - first]]);
                        (label.clone(), label)
                    };
                    if ui.selectable_label(label == value, text).clicked() {
                        chosen = Some(label);
                    }
                }
            });
        chosen
    });
    ui.data_mut(|data| data.insert_temp(id, search));
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(count: u32) -> Names {
        let mut names = Names::default();
        for id in 1..=count {
            names.places.insert(id, names.objects.len());
            names.objects.push(Object {
                id,
                parent: (id % 10 != 1).then_some(id - 1),
                name: format!("Дверь {id}"),
            });
        }
        names
    }

    #[test]
    fn every_object_is_offered_and_found() {
        let names = names(16_000);
        let all = SceneObjects::default();
        assert_eq!(names.found(&all, "").len(), 16_000);
        assert_eq!(names.found(&all, "дверь 15999"), [15_998]);
        assert_eq!(names.found(&all, "(16000)"), [15_999]);
        assert!(names.found(&all, "окно").is_empty());
        let but = SceneObjects {
            except: Some(5),
            under: None,
        };
        assert_eq!(names.found(&but, "").len(), 15_999);
        let under = SceneObjects {
            except: None,
            under: Some(7),
        };
        assert_eq!(names.found(&under, ""), [7, 8, 9]);
    }

    /// Open a list of `count` objects, look for the last one and click it.
    #[test]
    fn the_last_of_many_objects_can_be_chosen() {
        NAMES.set(Names {
            version: 1,
            ..names(3000)
        });
        let context = egui::Context::default();
        let wanted = SceneObjects::default();
        let run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut chosen = None;
            let output = context.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    // What the plugin calls it does not matter.
                    let none = ["— нет —".to_owned()];
                    chosen = select(ui, "target/1", "? (7)", &none, Some(&wanted), Some(200.0));
                });
            });
            let mut texts = Vec::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    texts.push((text.galley.job.text.clone(), text.pos));
                }
            }
            (chosen, texts)
        };
        let click = |at: egui::Pos2, pressed: bool| {
            let button = egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            vec![egui::Event::PointerMoved(at), button]
        };
        let (_, texts) = run(Vec::new());
        assert_eq!(texts[0].0, "Дверь 7 (7)", "its real name");
        let field = texts[0].1 + egui::vec2(3.0, 5.0);
        run(click(field, true));
        run(click(field, false));
        run(Vec::new());
        let (_, texts) = run(Vec::new());
        assert!(texts.len() < 40, "only rows in sight: {}", texts.len());
        run(vec![egui::Event::Text("дверь 3000".into())]);
        run(Vec::new());
        let (_, texts) = run(Vec::new());
        let row = texts.iter().find(|(text, _)| text == "Дверь 3000 (3000)");
        let row = row.unwrap_or_else(|| panic!("not shown: {texts:?}")).1;
        let row = row + egui::vec2(3.0, 5.0);
        run(click(row, true));
        let (chosen, _) = run(click(row, false));
        assert_eq!(chosen.as_deref(), Some("Дверь 3000 (3000)"));
        run(Vec::new());
        let (_, texts) = run(Vec::new());
        assert_eq!(texts.len(), 1, "closed: {texts:?}");
    }
}
