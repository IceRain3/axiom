//! Files dragged from the system's file manager over the editor's windows:
//! which widget they are over, and where the cursor is meanwhile. Paths go to
//! [`crate::authoring::bring`] alone, never to a plugin.
use crate::authoring::bring::Place;
use winit::dpi::PhysicalPosition;
use winit::window::Window;

fn place_id() -> egui::Id {
    egui::Id::new("axiom_file_drop")
}

/// Whether files are over the window or were just dropped on it.
pub(crate) fn carried(ctx: &egui::Context) -> bool {
    ctx.input(|input| !input.raw.hovered_files.is_empty() || !input.raw.dropped_files.is_empty())
}

/// A widget that takes files: it lights up under them, and they go to
/// `place`. One drawn later over it goes first.
pub(crate) fn offer(ui: &egui::Ui, rect: egui::Rect, place: impl FnOnce() -> Place) {
    if !carried(ui.ctx()) || !ui.rect_contains_pointer(rect) {
        return;
    }
    let stroke = egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color);
    ui.painter()
        .rect_stroke(rect.shrink(1.0), 3.0, stroke, egui::StrokeKind::Inside);
    let place = place();
    ui.data_mut(|data| data.insert_temp(place_id(), place));
}

/// The place the last frame offered, once.
pub(crate) fn take_place(ctx: &egui::Context) -> Option<Place> {
    ctx.data_mut(|data| {
        let place = data.get_temp(place_id());
        data.remove::<Place>(place_id());
        place
    })
}

/// The cursor in a window while files are dragged. Windows tells the window
/// nothing of its moves then, so the system is asked; elsewhere the last
/// place that was told holds.
pub(crate) fn cursor(window: &Window) -> Option<PhysicalPosition<f64>> {
    let at = system_cursor()?;
    let corner = window.inner_position().ok()?;
    Some(PhysicalPosition::new(
        f64::from(at[0] - corner.x),
        f64::from(at[1] - corner.y),
    ))
}

#[cfg(windows)]
fn system_cursor() -> Option<[i32; 2]> {
    let at = winsafe::GetCursorPos().ok()?;
    Some([at.x, at.y])
}

#[cfg(not(windows))]
fn system_cursor() -> Option<[i32; 2]> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files over a folder in a list go into the folder, beside it into the
    /// list's; nothing is offered without files or away from both.
    #[test]
    fn the_widget_under_the_pointer_gets_the_files() {
        let ctx = egui::Context::default();
        let list = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(200.0, 200.0));
        let tile = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(50.0, 50.0));
        let frame = |at: [f32; 2], files: bool, dropped: bool| {
            let mut input = egui::RawInput {
                events: vec![egui::Event::PointerMoved(at.into())],
                ..Default::default()
            };
            if files && dropped {
                input.dropped_files.push(Default::default());
            } else if files {
                input.hovered_files.push(Default::default());
            }
            for input in [input.clone(), input] {
                let _ = take_place(&ctx);
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        offer(ui, list, || Place::Folder("Models".into()));
                        offer(ui, tile, || Place::Folder("Models/Trees".into()));
                    });
                });
            }
            take_place(&ctx)
        };
        let folder = |name: &str| Some(Place::Folder(name.into()));
        for dropped in [false, true] {
            assert_eq!(frame([30.0, 30.0], true, dropped), folder("Models/Trees"));
            assert_eq!(frame([150.0, 150.0], true, dropped), folder("Models"));
            assert_eq!(frame([400.0, 400.0], true, dropped), None);
        }
        assert_eq!(frame([30.0, 30.0], false, false), None);
    }
}
