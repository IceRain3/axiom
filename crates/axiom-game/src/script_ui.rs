//! What scripts read and change of the interface: `button.color`,
//! `icon.picture`, `panel.alpha`, `label.ui_position`. The elements are
//! changed in place, so it costs next to nothing; a restart brings the
//! settings of the scene back.
use crate::growth::Kind;
use crate::script_host::Host;
use crate::script_math::{fail, number, screen_color, vector, Color, Outcome, Tone};
use crate::ui::UiComponents;
use rhai::{Array, Dynamic, ImmutableString};

/// The properties here; `color` too, on what draws in a canvas.
pub(crate) const UI_KEYS: [&str; 11] = [
    "alpha",
    "picture",
    "fill",
    "interactable",
    "font",
    "font_size",
    "ui_position",
    "ui_size",
    "ui_scale",
    "ui_rotation",
    "ui_anchors",
];

pub(crate) fn graphic(ui: &UiComponents, node: u32) -> Option<[f32; 4]> {
    let image = ui.images.get(&node).map(|image| image.color);
    image
        .or_else(|| ui.raw_images.get(&node).map(|image| image.color))
        .or_else(|| ui.texts.get(&node).map(|text| text.color))
}

fn graphic_mut(ui: &mut UiComponents, node: u32) -> Option<&mut [f32; 4]> {
    if let Some(image) = ui.images.get_mut(&node) {
        return Some(&mut image.color);
    }
    if let Some(image) = ui.raw_images.get_mut(&node) {
        return Some(&mut image.color);
    }
    ui.texts.get_mut(&node).map(|text| &mut text.color)
}

/// Whether `color` of an object is that of its element.
pub(crate) fn draws(ui: Option<&UiComponents>, node: u32) -> bool {
    ui.is_some_and(|ui| graphic(ui, node).is_some())
}

/// Whether `alpha` of an object is that of its element.
pub(crate) fn fades(ui: Option<&UiComponents>, node: u32) -> bool {
    draws(ui, node) || ui.is_some_and(|ui| ui.canvas_groups.contains_key(&node))
}

fn pair([x, y]: [f32; 2]) -> Dynamic {
    Dynamic::from(glam::Vec3::new(x, y, 0.0))
}

/// `vec3(x, y, 0)`, `[x, y]`, or a number for both.
fn want_pair(key: &str, value: &Dynamic) -> Outcome<[f32; 2]> {
    if let Some(vector) = vector(value) {
        return Ok([vector.x, vector.y]);
    }
    if let Some(items) = value.read_lock::<Array>() {
        if let [x, y] = &items[..] {
            if let (Some(x), Some(y)) = (number(x), number(y)) {
                return Ok([x, y]);
            }
        }
    }
    match number(value) {
        Some(both) => Ok([both; 2]),
        None => fail(format!("{key} must be [x, y] or vec3(x, y, 0)")),
    }
}

/// A property of an element; `()` when it has no such part.
pub(crate) fn get(ui: Option<&UiComponents>, node: u32, key: &str) -> Dynamic {
    let Some(ui) = ui else {
        return Dynamic::UNIT;
    };
    let rect = ui.rect_transforms.get(&node);
    let text = |text: &str| Dynamic::from(ImmutableString::from(text));
    let value = match key {
        "color" => graphic(ui, node).map(|color| Dynamic::from(Color(color, Tone::Screen))),
        "alpha" => ui
            .canvas_groups
            .get(&node)
            .map(|group| group.alpha)
            .or_else(|| graphic(ui, node).map(|color| color[3]))
            .map(Dynamic::from),
        "picture" => {
            let image = ui.images.get(&node).map(|image| &image.sprite);
            image
                .or_else(|| ui.raw_images.get(&node).map(|image| &image.texture))
                .map(|path| text(path))
        }
        "fill" => ui
            .images
            .get(&node)
            .map(|image| Dynamic::from(image.fill_amount)),
        "interactable" => crate::ui_widgets::selectable(ui, node)
            .map(|control| control.interactable)
            .or_else(|| ui.canvas_groups.get(&node).map(|group| group.interactable))
            .map(Dynamic::from),
        "font" => ui.texts.get(&node).map(|label| text(&label.font)),
        "font_size" => ui
            .texts
            .get(&node)
            .map(|label| Dynamic::from(label.font_size)),
        "ui_position" => rect.map(|rect| pair(rect.anchored_position)),
        "ui_size" => rect.map(|rect| pair(rect.size_delta)),
        "ui_scale" => rect.map(|rect| pair(rect.scale)),
        "ui_rotation" => rect.map(|rect| Dynamic::from(rect.rotation)),
        "ui_anchors" => rect.map(|rect| {
            let all = rect.anchor_min.iter().chain(&rect.anchor_max);
            Dynamic::from(all.map(|part| Dynamic::from(*part)).collect::<Array>())
        }),
        _ => None,
    };
    value.unwrap_or(Dynamic::UNIT)
}

impl Host {
    /// Change a property of an element.
    pub fn ui_set(&mut self, node: u32, key: &str, value: &Dynamic) -> Outcome<()> {
        let none = |what: &str| fail(format!("{key}: the object has no {what}"));
        // Checked before anything is touched.
        let has = |test: &dyn Fn(&UiComponents) -> bool| self.stage.ui.as_deref().is_some_and(test);
        let within = |value: f32, low: f32, high: f32| {
            if (low..=high).contains(&value) {
                Ok(value)
            } else {
                fail(format!("{key} is out of range"))
            }
        };
        let one = |low: f32, high: f32| match number(value) {
            Some(value) => within(value, low, high),
            None => fail(format!("{key} must be a number")),
        };
        let flag = || {
            let on = value.as_bool();
            on.or_else(|_| fail(format!("{key} must be true or false")))
        };
        let both = |low: f32, high: f32| {
            let [x, y] = want_pair(key, value)?;
            Ok::<_, Box<rhai::EvalAltResult>>([within(x, low, high)?, within(y, low, high)?])
        };
        match key {
            "color" => {
                let Some(new) = screen_color(value) else {
                    return fail("color must be a color(r, g, b) or color(r, g, b, a)");
                };
                let new = new.map(|part| part.clamp(0.0, 1.0));
                // A list of three keeps how transparent it is.
                let three = value
                    .read_lock::<Array>()
                    .is_some_and(|items| items.len() == 3)
                    || vector(value).is_some();
                if let Some(color) = graphic_mut(self.ui_look(node), node) {
                    let alpha = if three { color[3] } else { new[3] };
                    *color = [new[0], new[1], new[2], alpha];
                }
            }
            "alpha" => {
                let alpha = one(0.0, 1.0)?;
                self.stage.fade_ui(node, alpha);
            }
            "picture" => {
                let path = crate::script_host::file(key, value)?;
                let path = path.as_deref().unwrap_or("");
                if !has(&|ui| ui.images.contains_key(&node) || ui.raw_images.contains_key(&node)) {
                    return none("Image");
                }
                let ui = self.ui_look(node);
                if let Some(image) = ui.images.get_mut(&node) {
                    path.clone_into(&mut image.sprite);
                } else if let Some(image) = ui.raw_images.get_mut(&node) {
                    path.clone_into(&mut image.texture);
                }
            }
            "fill" => {
                let amount = one(0.0, 1.0)?;
                if !has(&|ui| ui.images.contains_key(&node)) {
                    return none("Image");
                }
                if let Some(image) = self.ui_look(node).images.get_mut(&node) {
                    image.fill_amount = amount;
                }
            }
            "interactable" => {
                let on = flag()?;
                let control = has(&|ui| crate::ui_widgets::selectable(ui, node).is_some());
                if !control && !has(&|ui| ui.canvas_groups.contains_key(&node)) {
                    return none("control or Canvas Group");
                }
                let ui = self.ui_edit(node);
                if let Some(control) = crate::ui_widgets::selectable_mut(ui, node) {
                    control.interactable = on;
                } else if let Some(group) = ui.canvas_groups.get_mut(&node) {
                    group.interactable = on;
                }
            }
            "font" | "font_size" => {
                let path = match key {
                    "font" => crate::script_host::file(key, value)?,
                    _ => None,
                };
                let size = match key {
                    "font_size" => one(1.0, 512.0)?,
                    _ => 0.0,
                };
                if !has(&|ui| ui.texts.contains_key(&node)) {
                    return none("Text");
                }
                if let Some(text) = self.ui_look(node).texts.get_mut(&node) {
                    if key == "font" {
                        path.as_deref().unwrap_or("").clone_into(&mut text.font);
                    } else {
                        text.font_size = size;
                    }
                }
            }
            _ => {
                let far = 1e5;
                let place = match key {
                    "ui_position" => both(-far, far)?,
                    "ui_size" => both(-far, far)?,
                    "ui_scale" => both(-1000.0, 1000.0)?,
                    "ui_rotation" => [one(-far, far)?; 2],
                    _ => [0.0; 2],
                };
                let mut anchors = [0.0; 4];
                if key == "ui_anchors" {
                    let items = value.read_lock::<Array>();
                    let items = items.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                    if items.len() != 4 {
                        return fail("ui_anchors must be [left, bottom, right, top] of 0…1");
                    }
                    for (anchor, item) in anchors.iter_mut().zip(items) {
                        *anchor = match number(item) {
                            Some(value) => within(value, 0.0, 1.0)?,
                            None => return fail("ui_anchors must be numbers of 0…1"),
                        };
                    }
                    if anchors[0] > anchors[2] || anchors[1] > anchors[3] {
                        return fail("ui_anchors: left and bottom come before right and top");
                    }
                }
                if self.stage.ui.is_none() {
                    return none("canvas");
                }
                // One without a Rect Transform is laid out by the default.
                let rects = &mut self.ui_edit(node).rect_transforms;
                let rect = rects.entry(node).or_default();
                match key {
                    "ui_position" => rect.anchored_position = place,
                    "ui_size" => rect.size_delta = place,
                    "ui_scale" => rect.scale = place,
                    "ui_rotation" => rect.rotation = place[0],
                    _ => {
                        rect.anchor_min = [anchors[0], anchors[1]];
                        rect.anchor_max = [anchors[2], anchors[3]];
                    }
                }
            }
        }
        Ok(())
    }

    /// The elements, once what `node` had at the start is kept.
    fn ui_edit(&mut self, node: u32) -> &mut UiComponents {
        self.stage.keep_ui(node);
        let ui = self.stage.ui.get_or_insert_with(Default::default);
        ui.place_mut(node)
    }

    /// The same for what an element looks like, not where it is.
    fn ui_look(&mut self, node: u32) -> &mut UiComponents {
        self.stage.keep_ui(node);
        let ui = self.stage.ui.get_or_insert_with(Default::default);
        ui.look_mut(node)
    }
}

impl crate::stage::Stage {
    /// How solid an element is, or all of its Canvas Group.
    pub(crate) fn fade_ui(&mut self, node: u32, alpha: f32) {
        self.keep_ui(node);
        let ui = self.ui.get_or_insert_with(Default::default);
        if ui.canvas_groups.contains_key(&node) {
            if let Some(group) = ui.place_mut(node).canvas_groups.get_mut(&node) {
                group.alpha = alpha;
            }
        } else if let Some(color) = graphic_mut(ui.look_mut(node), node) {
            color[3] = alpha;
        }
    }

    pub(crate) fn paint_ui(&mut self, node: u32, to: [f32; 4]) {
        self.keep_ui(node);
        let ui = self.ui.get_or_insert_with(Default::default);
        if let Some(color) = graphic_mut(ui.look_mut(node), node) {
            *color = to;
        }
    }

    /// Keep the interface components an object had at the start.
    pub(crate) fn keep_ui(&mut self, node: u32) {
        if self.changed.contains_key(&(node, Kind::Ui)) {
            return;
        }
        let ui = self.ui.get_or_insert_with(Default::default);
        let own = ui.only(node);
        self.changed
            .insert((node, Kind::Ui), crate::growth::Pieces::Ui(Box::new(own)));
    }
}

#[cfg(test)]
mod tests {
    use crate::script_tests::{game_with, scene, script, steps, text};
    use crate::ui::UiComponents;
    use crate::ui_edit::TextEdit;
    use crate::{Game, GameSetup, Result};
    use serde_json::json;

    fn components() -> UiComponents {
        let rect = |x: f32, y: f32| {
            json!({"anchor_min": [0.0, 0.0], "anchor_max": [0.0, 0.0], "pivot": [0.0, 0.0],
                "anchored_position": [x, y], "size_delta": [100.0, 40.0]})
        };
        // Buttons in a square, a slider under them, a field at the side.
        serde_json::from_value(json!({
            "canvases": {"2": {}},
            "rect_transforms": {
                "3": rect(0.0, 400.0), "4": rect(200.0, 400.0), "5": rect(0.0, 300.0),
                "6": rect(200.0, 300.0), "7": rect(0.0, 200.0), "8": rect(500.0, 400.0),
                "9": rect(500.0, 400.0)
            },
            "buttons": {"3": {"on_click": [{"target": 1, "function": "chosen"}]}, "4": {}, "5": {},
                "6": {"on_click": [{"target": 1, "function": "chosen"}]}},
            "images": {"3": {"color": [1.0, 1.0, 1.0, 0.5]}, "4": {}},
            "sliders": {"7": {"value": 0.5}},
            "input_fields": {"8": {"text_component": 9, "text": "one two"}},
            "texts": {"9": {"text": ""}},
            "canvas_groups": {"5": {}}
        }))
        .unwrap()
    }

    fn play(source: &str) -> Game {
        let places = [
            (1, "Main", None, [0.0; 3]),
            (2, "Canvas", None, [0.0; 3]),
            (3, "A", Some(2), [0.0; 3]),
            (4, "B", Some(2), [0.0; 3]),
            (5, "C", Some(2), [0.0; 3]),
            (6, "D", Some(2), [0.0; 3]),
            (7, "Bar", Some(2), [0.0; 3]),
            (8, "Field", Some(2), [0.0; 3]),
            (9, "Words", Some(8), [0.0; 3]),
            (10, "Events", None, [0.0; 3]),
        ];
        let events: crate::events::EventComponents = serde_json::from_value(json!({
            "event_systems": {"10": {}}, "input_modules": {"10": {"repeat_delay": 10.0}},
            "graphic_raycasters": {"2": {}}
        }))
        .unwrap();
        game_with(
            &scene(&places),
            vec![],
            &[script(1, "Main", source)],
            |setup: &mut GameSetup<'_>| -> Result<()> {
                setup.set_ui(components())?;
                setup.set_events(events.clone(), Default::default(), Default::default())
            },
        )
    }

    #[test]
    fn elements_are_changed_from_code_and_come_back() {
        let mut game = play(
            r#"fn start(ctx) {
                let a = ctx.find("A");
                ctx.state.was = [a.alpha, a.interactable, a.ui_position.x, a.picture];
                a.color = color(1, 0, 0, 1);
                a.alpha = 0.25;
                a.picture = "Images/on.png";
                a.fill = 0.5;
                a.interactable = false;
                a.ui_position = [30, 40];
                a.ui_size = vec3(50, 60, 0);
                a.ui_scale = 2;
                a.ui_anchors = [0, 0, 1, 1];
                let words = ctx.find("Words");
                words.font_size = 30;
                words.font = "Fonts/Own.ttf";
                let c = ctx.find("C");
                c.alpha = 0.5;
                ctx.state.now = [a.color.r, a.alpha, a.picture, a.fill, a.interactable,
                    a.ui_position.y, a.ui_size.x, a.ui_scale.x, words.font_size, ctx.find("C").alpha];
                ctx.state.none = ctx.fill == ();
                ctx.state.why = "";
                for change in [|x| x.fill = 2, |x| x.picture = 5, |x| x.ui_size = "big"] {
                    try { change.call(a); } catch (error) { ctx.state.why += error + "; "; }
                }
                try { ctx.picture = "a.png"; } catch (error) { ctx.state.why += error; }
            }"#,
        );
        for _ in 0..2 {
            steps(&mut game, 1);
            assert_eq!(text(&game, 1, "was"), "[0.5, true, 0.0, \"\"]");
            assert_eq!(
                text(&game, 1, "now"),
                "[1.0, 0.25, \"Images/on.png\", 0.5, false, 40.0, 50.0, 2.0, 30.0, 0.5]"
            );
            assert_eq!(text(&game, 1, "none"), "true");
            let why = text(&game, 1, "why");
            for part in [
                "fill is out of range",
                "picture must be the path",
                "ui_size must be [x, y]",
                "picture: the object has no Image",
            ] {
                assert!(why.contains(part), "{part}: {why}");
            }
            let image = &game.ui_components().unwrap().images[&3];
            assert_eq!(image.color, [1.0, 0.0, 0.0, 0.25]);
            game.reset().unwrap();
            assert_eq!(game.ui_components(), Some(&components()));
        }
    }

    fn keys() -> axiom_input::InputState {
        let action = |name: &str, control: u16| axiom_input::Action {
            name: name.into(),
            bindings: vec![axiom_input::Binding {
                control,
                scale: 1.0,
            }],
        };
        axiom_input::InputState::new(axiom_input::ActionMap {
            version: 1,
            actions: vec![action("move_x", 0), action("move_z", 1), action("jump", 2)],
        })
        .unwrap()
    }

    /// Hold a direction or press submit for a tick, then let go.
    fn press(game: &mut Game, input: &mut axiom_input::InputState, x: f32, z: f32, jump: bool) {
        for held in [1.0, 0.0, 0.0] {
            for (control, value) in [(0, x), (1, z), (2, f32::from(jump))] {
                input.set_control(control, value * held).unwrap();
            }
            input.sample().unwrap();
            game.step_sampled(input).unwrap();
        }
    }

    /// Whatever the player makes of the actions, menus go by those of the
    /// project, the arrows and Enter.
    #[test]
    fn no_choice_of_keys_breaks_a_menu() {
        let mut game = play(
            r#"fn start(ctx) { ctx.state.got = []; ctx.state.at = ""; }
            fn chosen(ctx, button) { ctx.state.got.push(button.name); }
            fn update(ctx) {
                if ctx.frame == 3 { ctx.select = ctx.find("A"); }
                if ctx.frame == 1 {
                    ctx.set_bindings("jump", ["F"]);
                    ctx.set_bindings("move_x", []);
                    ctx.set_bindings("move_z", #{ minus: [], plus: [] });
                }
                ctx.state.at = if ctx.selected == -1 { "" } else { ctx.selected.name };
            }"#,
        );
        let mut input = keys();
        let names = ["D", "S", "Space", "F"].map(str::to_owned);
        game.name_controls(names.into(), input.map().clone())
            .unwrap();
        let step = |game: &mut Game, input: &mut axiom_input::InputState| {
            input.sample().unwrap();
            game.step_sampled(input).unwrap();
            if let Some(map) = game.take_action_map() {
                input.rebind(map).unwrap();
            }
        };
        (0..8).for_each(|_| step(&mut game, &mut input));
        assert_eq!(text(&game, 1, "at"), "A");
        assert!(input.map().actions[0].bindings.is_empty());
        // The keys of the project, which do nothing in the game now.
        let mut tap = |game: &mut Game, key: &str, control: Option<u16>| {
            for value in [1.0, 0.0] {
                game.set_key(key, value > 0.5);
                if let Some(control) = control {
                    let values = [axiom_input::ControlValue { control, value }];
                    let map = input.map().clone();
                    let merged = game.set_device_controls(0, &values, &map).unwrap();
                    input.set_controls(&merged).unwrap();
                }
                step(game, &mut input);
                step(game, &mut input);
            }
            text(game, 1, "at")
        };
        assert_eq!(tap(&mut game, "D", Some(0)), "B");
        assert_eq!(tap(&mut game, "ArrowDown", None), "D");
        assert_eq!(tap(&mut game, "ArrowLeft", None), "C");
        assert_eq!(tap(&mut game, "ArrowUp", None), "A");
        assert_eq!(text(&game, 1, "got"), "[]");
        tap(&mut game, "ArrowRight", None);
        tap(&mut game, "ArrowDown", None);
        tap(&mut game, "Enter", None);
        tap(&mut game, "NumpadEnter", None);
        tap(&mut game, "Space", Some(2));
        assert_eq!(text(&game, 1, "got"), r#"["D", "D", "D"]"#);
        // The key of the player does not submit.
        tap(&mut game, "F", Some(3));
        assert_eq!(text(&game, 1, "got"), r#"["D", "D", "D"]"#);
    }

    #[test]
    fn keys_go_from_control_to_control_once_one_is_selected() {
        let mut game = play(
            r#"fn start(ctx) { ctx.state.got = []; ctx.state.at = ""; }
            fn chosen(ctx, button) { ctx.state.got.push(button.name); }
            fn update(ctx) {
                if ctx.frame == 6 { ctx.select = ctx.find("A"); }
                ctx.state.at = if ctx.selected == -1 { "" } else { ctx.selected.name };
                ctx.state.bar = ctx.find("Bar").value;
            }"#,
        );
        let mut input = keys();
        // Nothing is selected: the keys are the game's alone.
        press(&mut game, &mut input, 1.0, 0.0, false);
        press(&mut game, &mut input, 0.0, 0.0, true);
        assert_eq!(text(&game, 1, "at"), "");
        steps(&mut game, 8);
        assert_eq!(text(&game, 1, "at"), "A");
        let mut way = Vec::new();
        for (x, z) in [
            (1.0, 0.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (1.0, 0.0),
            (0.0, -1.0),
        ] {
            press(&mut game, &mut input, x, z, false);
            way.push(text(&game, 1, "at"));
        }
        // Right, down, left, down to the slider, which takes the next one.
        assert_eq!(way, ["B", "D", "C", "Bar", "Bar", "C"]);
        assert_eq!(text(&game, 1, "bar"), "0.6");
        press(&mut game, &mut input, 1.0, 0.0, false);
        press(&mut game, &mut input, 0.0, 0.0, true);
        assert_eq!(text(&game, 1, "got"), "[\"D\"]");
    }

    /// Press and let go of the mouse, with several steps to a frame.
    fn click(game: &mut Game, x: f32, y: f32) {
        for down in [false, true, false] {
            game.set_pointer(crate::events::PointerInput {
                position: [x, y],
                size: [800.0, 600.0],
                inside: true,
                buttons: [down, false, false],
                pressed: [down, false, false],
                ..Default::default()
            });
            steps(game, 3);
        }
    }

    #[test]
    fn a_click_takes_the_selection_along_and_starts_typing_once() {
        let mut game = play(
            r#"fn update(ctx) {
                if ctx.frame == 30 { ctx.select = ctx.find("A"); }
                ctx.state.at = if ctx.selected == -1 { "" } else { ctx.selected.name };
            }"#,
        );
        steps(&mut game, 1);
        // B, before anything is selected: the keys stay the game's.
        click(&mut game, 250.0, 180.0);
        steps(&mut game, 1);
        assert_eq!(text(&game, 1, "at"), "");
        steps(&mut game, 25);
        assert_eq!(text(&game, 1, "at"), "A");
        click(&mut game, 250.0, 180.0);
        steps(&mut game, 1);
        assert_eq!(text(&game, 1, "at"), "B");
        // The press does not count again in the later steps of its frame.
        click(&mut game, 550.0, 180.0);
        assert!(game.typing());
        assert!(game.take_caret_request().is_some());
        click(&mut game, 700.0, 550.0);
        assert!(!game.typing());
    }

    #[test]
    fn scripts_read_letters_and_start_typing_themselves() {
        let mut game = play(
            r#"fn start(ctx) { ctx.state.said = ""; ctx.state.out = 0; }
            fn update(ctx) {
                ctx.state.said += ctx.typed;
                let field = ctx.find("Field");
                if ctx.typed == "/" { field.typing = true; field.value = ""; }
                if ctx.key_down("Escape") { ctx.state.out += 1; field.typing = false; }
                ctx.state.here = [field.typing, field.value, ctx.find("A").typing];
                ctx.state.why = "";
                let a = ctx.find("A");
                try { a.typing = true; } catch (error) { ctx.state.why = error; }
            }"#,
        );
        steps(&mut game, 1);
        // What the keyboard layout gives, no control characters.
        game.type_letters("Привет\u{8}\r");
        steps(&mut game, 2);
        assert_eq!(text(&game, 1, "said"), "Привет");
        game.type_letters("/");
        steps(&mut game, 1);
        assert!(game.typing());
        game.type_text("го", 0, false);
        steps(&mut game, 2);
        assert_eq!(text(&game, 1, "here"), "[true, \"го\", ()]");
        assert!(text(&game, 1, "why").contains("no Input Field"));
        assert!(game.uses_escape());
        game.set_key("Escape", true);
        steps(&mut game, 1);
        assert!(!game.typing());
        assert_eq!(text(&game, 1, "out"), "1");
        assert_eq!(text(&game, 1, "here"), "[false, \"го\", ()]");
    }

    #[test]
    fn fields_are_edited_with_caret_selection_and_clipboard() {
        let mut game = play("fn update(ctx) { ctx.state.text = ctx.find(\"Field\").value; }");
        steps(&mut game, 1);
        // As one that a script added: its text is only in the settings.
        game.stage.widgets.inputs.clear();
        let ui = game.ui_components().unwrap().clone();
        game.stage.widgets.focus(&ui, 8);
        let word = |select| TextEdit::Left { word: true, select };
        let one = |select| TextEdit::Left {
            word: false,
            select,
        };
        let insert = |text: &str| TextEdit::Insert(text.into());
        let caret = |game: &Game| game.widgets().caret().map(|(_, c)| (c.at, c.selection()));
        // All is selected first, an arrow goes to its end.
        assert_eq!(caret(&game), Some((7, 0..7)));
        game.edit_text(&one(false));
        assert_eq!(caret(&game), Some((0, 0..0)));
        let end = TextEdit::End { select: false };
        for (edit, result) in [
            (end.clone(), "one two"),
            (word(true), "one two"),
            (TextEdit::Cut, "one "),
            (insert("ТРИ"), "one ТРИ"),
            (one(false), "one ТРИ"),
            (TextEdit::Backspace, "one ТИ"),
            (TextEdit::Delete, "one Т"),
            (TextEdit::Home { select: true }, "one Т"),
            (insert("[]"), "[]"),
            (one(false), "[]"),
            (insert("two"), "[two]"),
        ] {
            game.edit_text(&edit);
            assert_eq!(game.widgets().inputs[&8], result, "{edit:?}");
        }
        assert_eq!(game.take_copied().as_deref(), Some("two"));
        assert_eq!(caret(&game), Some((4, 4..4)));
        game.edit_text(&TextEdit::SelectAll);
        game.edit_text(&TextEdit::Copy);
        assert_eq!(game.take_copied().as_deref(), Some("[two]"));
        game.place_caret(99, false);
        assert_eq!(caret(&game), Some((5, 5..5)));
        game.edit_text(&TextEdit::Submit);
        assert_eq!(caret(&game), None);
        steps(&mut game, 1);
        assert_eq!(text(&game, 1, "text"), "[two]");
    }

    /// Changes of a field are taken back one after another, a word that was
    /// typed at once, and come again until something else is typed.
    #[test]
    fn typing_is_taken_back() {
        use crate::ui_widgets::WidgetRuntime;
        let ui = components();
        let mut widgets = WidgetRuntime::new(&ui);
        widgets.focus(&ui, 8);
        let mut go = |edits: &[TextEdit]| {
            for edit in edits {
                widgets.edit(&ui, edit);
            }
            let caret = widgets.caret().unwrap().1;
            (widgets.inputs[&8].clone(), caret.at)
        };
        let letter = |text: &str| TextEdit::Insert(text.into());
        let end = TextEdit::End { select: false };
        let (undo, redo) = (TextEdit::Undo, TextEdit::Redo);
        go(&[end, letter("a"), letter("b"), letter(" "), letter("c")]);
        let (text, _) = go(&[TextEdit::Backspace, TextEdit::Backspace]);
        assert_eq!(text, "one twoab");
        assert_eq!(go(std::slice::from_ref(&undo)).0, "one twoab ");
        assert_eq!(go(std::slice::from_ref(&undo)).0, "one twoab c");
        assert_eq!(go(&[undo.clone(), undo.clone()]).0, "one twoab");
        assert_eq!(go(std::slice::from_ref(&undo)), ("one two".into(), 7));
        assert_eq!(go(&[undo.clone(), undo.clone()]).0, "one two", "no more");
        assert_eq!(go(&[redo.clone(), redo.clone()]).0, "one twoab ");
        // Something new: what was taken back is gone.
        assert_eq!(go(&[letter("x"), redo.clone()]).0, "one twoab x");
        assert_eq!(go(&[TextEdit::SelectAll, letter("y")]).0, "y");
        let (text, at) = go(&[undo]);
        assert_eq!((text.as_str(), at), ("one twoab x", 11));
        // Another time it is typed into it begins anew.
        widgets.end_edit(&ui);
        widgets.focus(&ui, 8);
        widgets.edit(&ui, &redo);
        assert_eq!(widgets.inputs[&8], "one twoab x");
    }
}
