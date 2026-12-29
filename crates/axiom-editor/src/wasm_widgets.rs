//! Host-drawn widgets of the declarative plugin UI that need native access
//! or rich interaction: the asset browser, file icons and image previews,
//! trees, split panes and breadcrumbs. Plugins describe the model; every
//! interaction becomes an event for `ui_event` (see `axiom_plugin_sdk::ui`).
use crate::authoring::bring::Place;
use crate::file_drops;
use crate::i18n::t;
use crate::wasm_panels::PanelKey;
use axiom_plugin_sdk::ui::Ui;
use axiom_plugin_sdk::ui::{
    AssetItem, AssetView, Assets, AssetsAction, Crumb, MenuItem, Tree, TreeAction, ASSET,
};
use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub(crate) type Event = (PanelKey, String, Value);

const MAX_ITEMS: usize = 4096;

thread_local! {
    // Asset root of the open project, for previews; set before each frame.
    static ASSET_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(crate) fn set_asset_root(root: Option<PathBuf>) {
    ASSET_ROOT.with(|cell| *cell.borrow_mut() = root);
}

fn asset_root() -> Option<PathBuf> {
    ASSET_ROOT.with(|cell| cell.borrow().clone())
}

fn push(events: &mut Vec<Event>, key: &PanelKey, action: String, value: Value) {
    events.push((key.clone(), action, value));
}

/// Drag payload shared by trees and asset browsers.
#[derive(Clone, Debug)]
pub(crate) struct ItemDrag {
    /// Plugin (panel namespace) that owns the widget.
    pub namespace: String,
    /// Widget id.
    pub source: String,
    pub id: String,
    pub label: String,
    pub icon: String,
    /// Project file path, droppable on widgets of any plugin.
    pub asset: Option<String>,
}

/// What a drop on widget `own` of `key` means, if it is accepted.
enum Dropped {
    Move(String),
    Drop { source: String, item: String },
}

fn accept(payload: &ItemDrag, key: &PanelKey, own: &str, accept: &[String]) -> Option<Dropped> {
    if payload.namespace == key.namespace {
        if payload.source == own {
            return Some(Dropped::Move(payload.id.clone()));
        }
        if accept.iter().any(|source| source == &payload.source) {
            return Some(Dropped::Drop {
                source: payload.source.clone(),
                item: payload.id.clone(),
            });
        }
    }
    let asset = payload.asset.as_ref()?;
    accept
        .iter()
        .any(|source| source == ASSET)
        .then(|| Dropped::Drop {
            source: ASSET.into(),
            item: asset.clone(),
        })
}

/// Floating label under the pointer while an item is dragged.
fn paint_drag_preview(ctx: &egui::Context) {
    let Some(payload) = egui::DragAndDrop::payload::<ItemDrag>(ctx) else {
        return;
    };
    let Some(pointer) = ctx.pointer_latest_pos() else {
        return;
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("axiom_item_drag"),
    ));
    let visuals = ctx.style().visuals.clone();
    let galley = painter.layout_no_wrap(
        payload.label.clone(),
        egui::FontId::proportional(13.0),
        visuals.text_color(),
    );
    let rect = Rect::from_min_size(
        pointer + Vec2::new(14.0, 8.0),
        Vec2::new(galley.size().x + 34.0, 24.0),
    );
    painter.rect_filled(rect, 4.0, visuals.window_fill);
    painter.rect_stroke(rect, 4.0, visuals.window_stroke, egui::StrokeKind::Inside);
    paint_icon(
        &painter,
        Rect::from_center_size(
            Pos2::new(rect.left() + 14.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        &payload.icon,
        &visuals,
    );
    painter.galley(
        Pos2::new(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0),
        galley,
        visuals.text_color(),
    );
}

// ---------------------------------------------------------------- icons

fn kind_color(kind: &str) -> Color32 {
    match kind {
        "folder" => Color32::from_rgb(222, 178, 86),
        "scene" => Color32::from_rgb(92, 160, 230),
        "script" => Color32::from_rgb(86, 190, 170),
        "shader" => Color32::from_rgb(178, 128, 226),
        "image" => Color32::from_rgb(112, 186, 120),
        "model" => Color32::from_rgb(120, 170, 235),
        "audio" => Color32::from_rgb(220, 120, 180),
        "material" => Color32::from_rgb(236, 130, 90),
        "data" => Color32::from_rgb(200, 176, 128),
        "camera" => Color32::from_rgb(140, 190, 240),
        "object" | "cube" | "sphere" | "cylinder" | "capsule" | "plane" | "quad" | "circle" => {
            Color32::from_rgb(180, 186, 196)
        }
        "light" | "directional_light" => Color32::from_rgb(250, 200, 70),
        "point_light" => Color32::from_rgb(255, 214, 120),
        "spot_light" => Color32::from_rgb(255, 196, 96),
        "sky" => Color32::from_rgb(110, 180, 240),
        "speaker" => Color32::from_rgb(120, 200, 230),
        "rigidbody" => Color32::from_rgb(240, 150, 90),
        "particles" => Color32::from_rgb(250, 190, 90),
        "halo" => Color32::from_rgb(255, 224, 140),
        "flare" => Color32::from_rgb(255, 200, 120),
        "line" => Color32::from_rgb(130, 200, 255),
        "trail" => Color32::from_rgb(140, 220, 250),
        "projector" => Color32::from_rgb(200, 170, 240),
        "vfx" => Color32::from_rgb(150, 160, 255),
        "event_system" => Color32::from_rgb(120, 200, 255),
        "input_module" => Color32::from_rgb(150, 200, 120),
        "raycaster" => Color32::from_rgb(240, 160, 90),
        "graphic_raycaster" => Color32::from_rgb(230, 130, 200),
        "trigger" => Color32::from_rgb(250, 210, 90),
        "gamepad" | "players" => Color32::from_rgb(150, 200, 120),
        "animator" | "animation" | "avatar" => Color32::from_rgb(120, 210, 160),
        "keyboard" | "axis" => Color32::from_rgb(150, 200, 120),
        "window" => Color32::from_rgb(130, 170, 230),
        "prefab" => Color32::from_rgb(96, 168, 250),
        "post" => Color32::from_rgb(200, 140, 240),
        "quality" => Color32::from_rgb(140, 210, 170),
        "empty" => Color32::from_rgb(150, 200, 230),
        "canvas" => Color32::from_rgb(150, 160, 175),
        "rect_transform" => Color32::from_rgb(120, 190, 240),
        "mesh_filter" | "mesh_renderer" => Color32::from_rgb(150, 190, 235),
        "aim"
        | "look_at"
        | "parent_constraint"
        | "position_constraint"
        | "rotation_constraint"
        | "scale_constraint" => Color32::from_rgb(240, 170, 90),
        "legacy_animation" => Color32::from_rgb(120, 210, 160),
        "billboard" | "sprite_shape" | "sprite_mask" => Color32::from_rgb(170, 210, 120),
        "force_field" | "wind_zone" => Color32::from_rgb(140, 200, 240),
        "grid" => Color32::from_rgb(170, 180, 200),
        "volume" => Color32::from_rgb(200, 150, 240),
        "terrain" => Color32::from_rgb(120, 180, 100),
        "lod" | "occlusion" | "portal" | "streaming" | "sorting" => {
            Color32::from_rgb(170, 200, 230)
        }
        "light_probe" | "anchor" => Color32::from_rgb(250, 210, 110),
        "reflection" => Color32::from_rgb(200, 220, 240),
        "sprite" => Color32::from_rgb(150, 210, 150),
        "tilemap" | "tilemap_renderer" => Color32::from_rgb(150, 200, 130),
        "video" | "director" => Color32::from_rgb(230, 150, 200),
        "ui_document" => Color32::from_rgb(130, 190, 240),
        "box_collider" | "sphere_collider" | "capsule_collider" | "mesh_collider"
        | "terrain_collider" => Color32::from_rgb(120, 220, 140),
        "fixed_joint" | "hinge_joint" | "spring_joint" | "character_joint"
        | "configurable_joint" => Color32::from_rgb(230, 190, 110),
        "articulation_body" => Color32::from_rgb(240, 150, 120),
        "constant_force" => Color32::from_rgb(240, 120, 120),
        "character_controller" => Color32::from_rgb(110, 190, 250),
        "wheel_collider" => Color32::from_rgb(170, 175, 185),
        "cloth" => Color32::from_rgb(220, 140, 200),
        "skinned_mesh" => Color32::from_rgb(230, 170, 120),
        "nav_agent" => Color32::from_rgb(110, 170, 255),
        "nav_obstacle" => Color32::from_rgb(240, 130, 110),
        "nav_link" => Color32::from_rgb(140, 220, 150),
        "canvas_scaler" | "canvas_group" => Color32::from_rgb(170, 180, 200),
        "horizontal_layout" | "vertical_layout" | "grid_layout" => Color32::from_rgb(130, 200, 170),
        "layout_element" | "content_fitter" | "aspect_fitter" => Color32::from_rgb(200, 180, 120),
        "ui_image" | "raw_image" | "ui_text" => Color32::from_rgb(120, 190, 240),
        "ui_mask" | "rect_mask" | "ui_outline" | "ui_shadow" | "position_uv1" => {
            Color32::from_rgb(190, 160, 230)
        }
        "selectable" | "ui_button" | "ui_toggle" | "toggle_group" | "ui_slider" | "scrollbar"
        | "scroll_rect" | "dropdown" | "input_field" => Color32::from_rgb(130, 210, 160),
        _ => Color32::from_rgb(160, 166, 176),
    }
}

/// Vector icon of a resource or object kind filling `rect`.
pub(crate) fn paint_icon(painter: &egui::Painter, rect: Rect, kind: &str, visuals: &egui::Visuals) {
    let size = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), Vec2::splat(size * 0.86));
    let color = kind_color(kind);
    let line = Stroke::new((size / 14.0).clamp(1.0, 2.5), color);
    match kind {
        "transform" => {
            let c = r.center();
            let arm = r.width() * 0.42;
            for (direction, axis) in [
                (Vec2::new(1.0, 0.35), 0usize),
                (Vec2::new(0.0, -1.0), 1),
                (Vec2::new(-0.85, 0.5), 2),
            ] {
                let end = c + direction.normalized() * arm;
                painter.line_segment(
                    [c, end],
                    Stroke::new(line.width * 1.2, crate::gizmo::AXIS_COLORS[axis]),
                );
            }
            painter.circle_filled(c, size * 0.08, Color32::from_gray(220));
        }
        "collider" => {
            let a = r.shrink(size * 0.12);
            let offset = Vec2::new(size * 0.2, -size * 0.2);
            let front = Rect::from_min_max(
                a.min + Vec2::new(0.0, size * 0.2),
                a.max - Vec2::new(size * 0.2, 0.0),
            );
            let back = front.translate(offset);
            let stroke = Stroke::new(line.width, Color32::from_rgb(110, 220, 120));
            painter.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(back, 0.0, stroke, egui::StrokeKind::Middle);
            for corner in [
                front.left_top(),
                front.right_top(),
                front.left_bottom(),
                front.right_bottom(),
            ] {
                painter.line_segment([corner, corner + offset], stroke);
            }
        }
        "info" | "warning" | "error" => {
            let c = r.center();
            let radius = r.width() * 0.42;
            match kind {
                "warning" => {
                    let top = Pos2::new(c.x, c.y - radius);
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            top,
                            Pos2::new(c.x + radius * 1.05, c.y + radius * 0.85),
                            Pos2::new(c.x - radius * 1.05, c.y + radius * 0.85),
                        ],
                        Color32::from_rgb(236, 190, 60),
                        Stroke::NONE,
                    ));
                    painter.text(
                        Pos2::new(c.x, c.y + radius * 0.2),
                        egui::Align2::CENTER_CENTER,
                        "!",
                        egui::FontId::proportional(size * 0.6),
                        Color32::BLACK,
                    );
                }
                "error" => {
                    painter.circle_filled(c, radius, Color32::from_rgb(220, 70, 60));
                    let arm = radius * 0.45;
                    let stroke = Stroke::new(size / 9.0, Color32::WHITE);
                    painter.line_segment([c - Vec2::splat(arm), c + Vec2::splat(arm)], stroke);
                    painter
                        .line_segment([c + Vec2::new(-arm, arm), c + Vec2::new(arm, -arm)], stroke);
                }
                _ => {
                    painter.circle_filled(c, radius, Color32::from_rgb(150, 160, 175));
                    painter.text(
                        c,
                        egui::Align2::CENTER_CENTER,
                        "i",
                        egui::FontId::proportional(size * 0.62),
                        Color32::BLACK,
                    );
                }
            }
        }
        "material" => {
            let c = r.center();
            let radius = r.width() * 0.42;
            painter.circle_filled(c, radius, color.gamma_multiply(0.75));
            painter.circle_filled(c - Vec2::splat(radius * 0.3), radius * 0.45, color);
            painter.circle_filled(
                c - Vec2::splat(radius * 0.42),
                radius * 0.16,
                Color32::from_white_alpha(170),
            );
        }
        "folder" => {
            let tab = Rect::from_min_size(
                r.min + Vec2::new(0.0, r.height() * 0.08),
                Vec2::new(r.width() * 0.45, r.height() * 0.22),
            );
            painter.rect_filled(tab, size * 0.05, color.gamma_multiply(0.75));
            let body = Rect::from_min_max(
                Pos2::new(r.left(), r.top() + r.height() * 0.2),
                Pos2::new(r.right(), r.bottom() - r.height() * 0.08),
            );
            painter.rect_filled(body, size * 0.07, color);
            painter.line_segment(
                [
                    Pos2::new(body.left() + size * 0.05, body.top() + size * 0.1),
                    Pos2::new(body.right() - size * 0.05, body.top() + size * 0.1),
                ],
                Stroke::new(line.width * 0.6, Color32::from_white_alpha(70)),
            );
        }
        "camera" => {
            let body = Rect::from_min_max(
                Pos2::new(r.left(), r.top() + r.height() * 0.28),
                Pos2::new(r.left() + r.width() * 0.66, r.bottom() - r.height() * 0.22),
            );
            painter.rect_filled(body, size * 0.06, color);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(body.right(), body.center().y),
                    Pos2::new(r.right(), body.top()),
                    Pos2::new(r.right(), body.bottom()),
                ],
                color,
                Stroke::NONE,
            ));
        }
        "light" | "directional_light" => {
            // A sun: disc and rays.
            let c = r.center();
            let radius = r.width() * 0.2;
            painter.circle_filled(c, radius, color);
            let ray = Stroke::new(line.width * 1.1, color);
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::FRAC_PI_4;
                let direction = Vec2::angled(angle);
                painter.line_segment(
                    [
                        c + direction * radius * 1.45,
                        c + direction * r.width() * 0.46,
                    ],
                    ray,
                );
            }
        }
        "point_light" => {
            // A bulb with a soft glow.
            let c = r.center() - Vec2::new(0.0, r.height() * 0.08);
            let radius = r.width() * 0.26;
            painter.circle_filled(c, radius * 1.65, color.gamma_multiply(0.18));
            painter.circle_filled(c, radius, color);
            let base = Rect::from_center_size(
                Pos2::new(c.x, c.y + radius * 1.35),
                Vec2::new(radius * 0.95, radius * 0.6),
            );
            painter.rect_filled(base, size * 0.03, Color32::from_gray(150));
        }
        "spot_light" => {
            // A lamp head and its cone of light.
            let top = Pos2::new(r.center().x, r.top() + r.height() * 0.12);
            let half = r.width() * 0.42;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    top,
                    Pos2::new(r.center().x + half, r.bottom()),
                    Pos2::new(r.center().x - half, r.bottom()),
                ],
                color.gamma_multiply(0.35),
                Stroke::NONE,
            ));
            let head = Rect::from_center_size(top, Vec2::new(r.width() * 0.34, r.height() * 0.22));
            painter.rect_filled(head, size * 0.05, color);
        }
        "keyboard" => {
            // A keyboard: a rounded body with two rows of keys and a bar.
            let body = Rect::from_center_size(r.center(), Vec2::new(r.width(), r.height() * 0.62));
            painter.rect_stroke(body, size * 0.08, line, egui::StrokeKind::Inside);
            let key = Vec2::splat(r.width() * 0.11);
            for row in 0..2 {
                for column in 0..4 {
                    let center = Pos2::new(
                        body.left() + body.width() * (0.2 + 0.2 * column as f32),
                        body.top() + body.height() * (0.3 + 0.24 * row as f32),
                    );
                    painter.rect_filled(Rect::from_center_size(center, key), 1.0, color);
                }
            }
            let y = body.top() + body.height() * 0.8;
            painter.line_segment(
                [
                    Pos2::new(body.left() + body.width() * 0.28, y),
                    Pos2::new(body.right() - body.width() * 0.28, y),
                ],
                line,
            );
        }
        "axis" => {
            // A double-headed horizontal arrow.
            let c = r.center();
            let half = r.width() * 0.42;
            let head = r.width() * 0.16;
            painter.line_segment(
                [Pos2::new(c.x - half, c.y), Pos2::new(c.x + half, c.y)],
                line,
            );
            for sign in [-1.0, 1.0] {
                let tip = Pos2::new(c.x + sign * half, c.y);
                painter.line_segment([tip, Pos2::new(tip.x - sign * head, c.y - head)], line);
                painter.line_segment([tip, Pos2::new(tip.x - sign * head, c.y + head)], line);
            }
        }
        "window" => {
            // A window with a title bar.
            let frame = Rect::from_center_size(r.center(), Vec2::new(r.width(), r.height() * 0.8));
            painter.rect_stroke(frame, size * 0.06, line, egui::StrokeKind::Inside);
            let bar =
                Rect::from_min_size(frame.min, Vec2::new(frame.width(), frame.height() * 0.24));
            painter.rect_filled(bar, size * 0.06, color);
        }
        "animator" | "animation" | "avatar" => {
            // A running figure.
            let w = r.width();
            let at = |x: f32, y: f32| Pos2::new(r.left() + w * x, r.top() + r.height() * y);
            painter.circle_filled(at(0.58, 0.16), w * 0.1, color);
            for [a, b] in [
                [(0.55, 0.3), (0.45, 0.6)],
                [(0.45, 0.6), (0.62, 0.78)],
                [(0.62, 0.78), (0.58, 0.96)],
                [(0.45, 0.6), (0.3, 0.75)],
                [(0.3, 0.75), (0.12, 0.72)],
                [(0.53, 0.38), (0.75, 0.5)],
                [(0.53, 0.38), (0.32, 0.36)],
            ] {
                painter.line_segment([at(a.0, a.1), at(b.0, b.1)], line);
            }
        }
        "particles" => {
            // A burst of dots rising from a point.
            let base = Pos2::new(r.center().x, r.bottom() - r.height() * 0.12);
            painter.circle_filled(base, r.width() * 0.07, color);
            for (dx, dy, radius) in [
                (-0.3, -0.55, 0.09),
                (0.0, -0.75, 0.11),
                (0.3, -0.55, 0.09),
                (-0.16, -0.33, 0.06),
                (0.17, -0.36, 0.06),
                (-0.38, -0.85, 0.05),
                (0.36, -0.86, 0.05),
            ] {
                let center = Pos2::new(base.x + r.width() * dx, base.y + r.height() * dy);
                painter.circle_filled(center, r.width() * radius, color.gamma_multiply(0.8));
            }
        }
        "halo" => {
            // A soft glow: a bright core in fading rings.
            let c = r.center();
            for (radius, alpha) in [(0.48, 0.18), (0.36, 0.3), (0.24, 0.5)] {
                painter.circle_filled(c, r.width() * radius, color.gamma_multiply(alpha));
            }
            painter.circle_filled(c, r.width() * 0.13, color);
        }
        "flare" => {
            // A star with a streak and a ghost.
            let c = Pos2::new(r.left() + r.width() * 0.36, r.top() + r.height() * 0.38);
            painter.circle_filled(c, r.width() * 0.13, color);
            painter.line_segment(
                [
                    Pos2::new(c.x - r.width() * 0.34, c.y),
                    Pos2::new(c.x + r.width() * 0.34, c.y),
                ],
                line,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - r.height() * 0.3),
                    Pos2::new(c.x, c.y + r.height() * 0.3),
                ],
                line,
            );
            let ghost = Pos2::new(r.left() + r.width() * 0.8, r.top() + r.height() * 0.8);
            painter.circle_stroke(ghost, r.width() * 0.12, line);
        }
        "line" => {
            // A polyline through three points.
            let points = [(0.05, 0.75), (0.38, 0.3), (0.62, 0.65), (0.95, 0.2)]
                .map(|(x, y)| Pos2::new(r.left() + r.width() * x, r.top() + r.height() * y));
            for pair in points.windows(2) {
                painter.line_segment([pair[0], pair[1]], line);
            }
            for point in &points[1..3] {
                painter.circle_filled(*point, r.width() * 0.07, color);
            }
        }
        "trail" => {
            // A ball leaving a tapering streak.
            let head = Pos2::new(r.left() + r.width() * 0.78, r.top() + r.height() * 0.3);
            painter.circle_filled(head, r.width() * 0.14, color);
            for (index, width) in [0.12, 0.09, 0.06, 0.035].iter().enumerate() {
                let t = index as f32 * 0.16 + 0.12;
                let a = Pos2::new(head.x - r.width() * t, head.y + r.height() * t * 0.85);
                let b = Pos2::new(a.x - r.width() * 0.16, a.y + r.height() * 0.14);
                painter.line_segment(
                    [a, b],
                    Stroke::new(
                        r.width() * width,
                        color.gamma_multiply(0.8 - index as f32 * 0.15),
                    ),
                );
            }
        }
        "projector" => {
            // A lamp casting a cone onto a spot.
            let top = Pos2::new(r.center().x, r.top() + r.height() * 0.15);
            let spot = Rect::from_center_size(
                Pos2::new(r.center().x, r.bottom() - r.height() * 0.15),
                Vec2::new(r.width() * 0.8, r.height() * 0.22),
            );
            painter.add(egui::Shape::convex_polygon(
                vec![top, spot.right_center(), spot.left_center()],
                color.gamma_multiply(0.25),
                Stroke::NONE,
            ));
            painter.line_segment([top, spot.left_center()], line);
            painter.line_segment([top, spot.right_center()], line);
            painter.add(egui::Shape::ellipse_filled(
                spot.center(),
                spot.size() * 0.5,
                color.gamma_multiply(0.7),
            ));
            painter.circle_filled(top, r.width() * 0.1, color);
        }
        "vfx" => {
            // A swirl of sparks.
            let c = r.center();
            for index in 0..9 {
                let t = index as f32 / 9.0;
                let angle = t * std::f32::consts::TAU * 1.4;
                let radius = r.width() * (0.12 + 0.34 * t);
                let at = Pos2::new(c.x + angle.cos() * radius, c.y + angle.sin() * radius);
                painter.circle_filled(
                    at,
                    r.width() * (0.04 + 0.05 * t),
                    color.gamma_multiply(0.5 + 0.5 * t),
                );
            }
        }
        "aim" | "look_at" => {
            // An eye-like target: rings and an arrow into them.
            let c = Pos2::new(r.right() - r.width() * 0.3, r.center().y);
            painter.circle_stroke(c, r.width() * 0.22, line);
            painter.circle_filled(c, r.width() * 0.07, color);
            let from = Pos2::new(r.left() + r.width() * 0.05, r.center().y);
            painter.arrow(from, (c - from) * 0.7, line);
            if kind == "look_at" {
                painter.circle_stroke(c, r.width() * 0.12, line);
            }
        }
        "parent_constraint"
        | "position_constraint"
        | "rotation_constraint"
        | "scale_constraint" => {
            // A chain link to a dot (the source), with the kind's mark.
            let a = Pos2::new(r.left() + r.width() * 0.25, r.bottom() - r.height() * 0.25);
            let b = Pos2::new(r.right() - r.width() * 0.25, r.top() + r.height() * 0.25);
            painter.line_segment([a, b], Stroke::new(line.width, color.gamma_multiply(0.7)));
            painter.circle_filled(b, r.width() * 0.12, color);
            match kind {
                "position_constraint" => {
                    painter.rect_stroke(
                        Rect::from_center_size(a, Vec2::splat(r.width() * 0.3)),
                        1.0,
                        line,
                        egui::StrokeKind::Middle,
                    );
                }
                "rotation_constraint" => {
                    painter.circle_stroke(a, r.width() * 0.17, line);
                }
                "scale_constraint" => {
                    painter.rect_filled(
                        Rect::from_center_size(a, Vec2::splat(r.width() * 0.22)),
                        1.0,
                        color,
                    );
                    painter.rect_stroke(
                        Rect::from_center_size(a, Vec2::splat(r.width() * 0.36)),
                        1.0,
                        line,
                        egui::StrokeKind::Middle,
                    );
                }
                _ => {
                    painter.circle_filled(a, r.width() * 0.12, color.gamma_multiply(0.8));
                    painter.circle_stroke(a, r.width() * 0.2, line);
                }
            }
        }
        "legacy_animation" => {
            // A film strip with a play mark.
            let strip = r.shrink(size * 0.12);
            painter.rect_stroke(strip, 2.0, line, egui::StrokeKind::Inside);
            for k in 0..4 {
                let x = strip.left() + strip.width() * (0.15 + 0.233 * k as f32);
                for y in [strip.top() + size * 0.08, strip.bottom() - size * 0.08] {
                    painter.circle_filled(Pos2::new(x, y), size * 0.03, color);
                }
            }
            let c = strip.center();
            let w = size * 0.14;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + Vec2::new(-w * 0.7, -w),
                    c + Vec2::new(w, 0.0),
                    c + Vec2::new(-w * 0.7, w),
                ],
                color,
                Stroke::NONE,
            ));
        }
        "billboard" => {
            // A tree card on a stick.
            let card = Rect::from_center_size(
                r.center() - Vec2::new(0.0, size * 0.08),
                Vec2::new(r.width() * 0.6, r.height() * 0.6),
            );
            painter.rect_stroke(card, 1.5, line, egui::StrokeKind::Inside);
            painter.circle_filled(
                card.center() - Vec2::new(0.0, size * 0.05),
                card.width() * 0.3,
                color.gamma_multiply(0.7),
            );
            painter.line_segment(
                [card.center_bottom(), Pos2::new(card.center().x, r.bottom())],
                line,
            );
        }
        "sprite_shape" => {
            // A filled blob with a thick edge.
            let c = r.center();
            let points: Vec<Pos2> = (0..10)
                .map(|k| {
                    let angle = k as f32 / 10.0 * std::f32::consts::TAU;
                    let radius = r.width() * (0.34 + 0.08 * (angle * 3.0).sin());
                    c + Vec2::new(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(egui::Shape::convex_polygon(
                points.clone(),
                color.gamma_multiply(0.5),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::closed_line(
                points,
                Stroke::new(line.width * 1.4, color),
            ));
        }
        "sprite_mask" => {
            // A dashed frame showing only its inside.
            let frame = r.shrink(size * 0.14);
            painter.rect_filled(frame.shrink(size * 0.08), 1.0, color.gamma_multiply(0.45));
            for k in 0..8 {
                let t0 = k as f32 / 8.0;
                let t1 = t0 + 0.06;
                for (a, b) in [
                    (frame.left_top(), frame.right_top()),
                    (frame.right_top(), frame.right_bottom()),
                    (frame.right_bottom(), frame.left_bottom()),
                    (frame.left_bottom(), frame.left_top()),
                ] {
                    painter.line_segment([a.lerp(b, t0), a.lerp(b, t1)], line);
                }
            }
        }
        "force_field" => {
            // Arrows pointing into a sphere.
            let c = r.center();
            painter.circle_stroke(
                c,
                r.width() * 0.3,
                Stroke::new(1.0_f32, color.gamma_multiply(0.6)),
            );
            for k in 0..4 {
                let angle = k as f32 / 4.0 * std::f32::consts::TAU + 0.6;
                let out = c + Vec2::new(angle.cos(), angle.sin()) * r.width() * 0.46;
                painter.arrow(out, (c - out) * 0.55, line);
            }
        }
        "wind_zone" => {
            // Three streaks with curled ends.
            for (k, length) in [0.7_f32, 0.9, 0.6].iter().enumerate() {
                let y = r.top() + r.height() * (0.25 + 0.25 * k as f32);
                let start = Pos2::new(r.left() + r.width() * 0.08, y);
                let end = Pos2::new(start.x + r.width() * length * 0.8, y);
                painter.line_segment([start, end], line);
                painter.circle_stroke(end + Vec2::new(0.0, -size * 0.06), size * 0.06, line);
            }
        }
        "grid" => {
            let frame = r.shrink(size * 0.08);
            for k in 0..=3 {
                let t = k as f32 / 3.0;
                let x = frame.left() + frame.width() * t;
                let y = frame.top() + frame.height() * t;
                painter.line_segment(
                    [Pos2::new(x, frame.top()), Pos2::new(x, frame.bottom())],
                    Stroke::new(1.0_f32, color),
                );
                painter.line_segment(
                    [Pos2::new(frame.left(), y), Pos2::new(frame.right(), y)],
                    Stroke::new(1.0_f32, color),
                );
            }
        }
        "volume" => {
            // A box glowing in colour.
            let frame = r.shrink(size * 0.12);
            painter.rect_filled(frame, 2.0, color.gamma_multiply(0.35));
            painter.rect_stroke(frame, 2.0, line, egui::StrokeKind::Inside);
            painter.circle_filled(frame.center(), size * 0.12, color);
        }
        "box_collider" => {
            let a = r.shrink(size * 0.16);
            let shift = Vec2::new(size * 0.14, -size * 0.14);
            let thin = Stroke::new(1.0_f32, color);
            painter.rect_stroke(
                a.translate(-shift * 0.5),
                0.0,
                thin,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                a.translate(shift * 0.5),
                0.0,
                line,
                egui::StrokeKind::Inside,
            );
        }
        "sphere_collider" => {
            painter.circle_stroke(r.center(), size * 0.38, line);
            painter.add(egui::Shape::ellipse_stroke(
                r.center(),
                Vec2::new(size * 0.38, size * 0.12),
                Stroke::new(1.0_f32, color),
            ));
        }
        "capsule_collider" | "character_controller" => {
            let w = size * 0.24;
            let body = Rect::from_center_size(r.center(), Vec2::new(w * 2.0, size * 0.82));
            painter.rect_stroke(body, w, line, egui::StrokeKind::Inside);
            if kind == "character_controller" {
                painter.circle_filled(Pos2::new(r.center().x, body.top() + w), size * 0.08, color);
            }
        }
        "mesh_collider" => {
            let p = |x: f32, y: f32| Pos2::new(r.left() + r.width() * x, r.top() + r.height() * y);
            let points = [p(0.1, 0.8), p(0.4, 0.2), p(0.9, 0.55), p(0.55, 0.9)];
            for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 0), (1, 3)] {
                painter.line_segment([points[a], points[b]], line);
            }
        }
        "terrain_collider" => {
            let base = r.bottom() - r.height() * 0.2;
            let points: Vec<Pos2> = (0..=8)
                .map(|k| {
                    let t = k as f32 / 8.0;
                    Pos2::new(
                        r.left() + r.width() * t,
                        base - r.height() * ((t * 6.0).sin() * 0.15 + 0.3),
                    )
                })
                .collect();
            painter.add(egui::Shape::line(points, line));
            painter.line_segment(
                [Pos2::new(r.left(), base), Pos2::new(r.right(), base)],
                Stroke::new(1.0_f32, color),
            );
        }
        "fixed_joint" | "hinge_joint" | "spring_joint" | "character_joint"
        | "configurable_joint" => {
            // Two links and what joins them.
            let a = Pos2::new(r.left() + size * 0.18, r.bottom() - size * 0.18);
            let b = Pos2::new(r.right() - size * 0.18, r.top() + size * 0.18);
            let middle = a + (b - a) * 0.5;
            painter.circle_stroke(a, size * 0.12, line);
            painter.circle_stroke(b, size * 0.12, line);
            match kind {
                "spring_joint" => {
                    let points: Vec<Pos2> = (0..=10)
                        .map(|k| {
                            let t = 0.2 + 0.6 * k as f32 / 10.0;
                            let side = if k % 2 == 0 { -1.0 } else { 1.0 } * size * 0.08;
                            a + (b - a) * t + Vec2::new(side, side)
                        })
                        .collect();
                    painter.add(egui::Shape::line(points, line));
                }
                "hinge_joint" => {
                    painter.line_segment([a, b], line);
                    painter.circle_filled(middle, size * 0.1, color);
                }
                "character_joint" => {
                    painter.line_segment([a, b], line);
                    painter.circle_stroke(middle, size * 0.16, Stroke::new(1.0_f32, color));
                }
                "configurable_joint" => {
                    painter.line_segment([a, b], line);
                    painter.rect_stroke(
                        Rect::from_center_size(middle, Vec2::splat(size * 0.22)),
                        0.0,
                        line,
                        egui::StrokeKind::Inside,
                    );
                }
                _ => {
                    painter.line_segment([a, b], Stroke::new(line.width * 1.8, color));
                }
            }
        }
        "articulation_body" => {
            let points = [
                Pos2::new(r.left() + size * 0.15, r.bottom() - size * 0.12),
                Pos2::new(r.left() + size * 0.35, r.center().y),
                Pos2::new(r.center().x + size * 0.1, r.top() + size * 0.2),
                Pos2::new(r.right() - size * 0.12, r.top() + size * 0.3),
            ];
            painter.add(egui::Shape::line(points.to_vec(), line));
            for point in points {
                painter.circle_filled(point, size * 0.07, color);
            }
        }
        "constant_force" => {
            for k in 0..3 {
                let y = r.top() + r.height() * (0.25 + 0.25 * k as f32);
                painter.arrow(
                    Pos2::new(r.left() + size * 0.1, y),
                    Vec2::new(r.width() * 0.75, 0.0),
                    line,
                );
            }
        }
        "wheel_collider" => {
            painter.circle_stroke(r.center(), size * 0.4, line);
            painter.circle_stroke(r.center(), size * 0.14, line);
            for k in 0..6 {
                let angle = k as f32 * std::f32::consts::TAU / 6.0;
                let d = Vec2::angled(angle);
                painter.line_segment(
                    [r.center() + d * size * 0.14, r.center() + d * size * 0.4],
                    Stroke::new(1.0_f32, color),
                );
            }
        }
        "cloth" => {
            // A sheet hanging from a rod.
            let top = r.top() + size * 0.15;
            painter.line_segment(
                [
                    Pos2::new(r.left() + size * 0.05, top),
                    Pos2::new(r.right() - size * 0.05, top),
                ],
                line,
            );
            let points: Vec<Pos2> = (0..=8)
                .map(|k| {
                    let t = k as f32 / 8.0;
                    Pos2::new(
                        r.left() + size * 0.15 + r.width() * 0.7 * t,
                        r.bottom() - size * 0.1 - (t * 9.0).sin() * size * 0.06,
                    )
                })
                .collect();
            painter.line_segment([Pos2::new(r.left() + size * 0.15, top), points[0]], line);
            painter.line_segment([Pos2::new(r.right() - size * 0.15, top), points[8]], line);
            painter.add(egui::Shape::line(points, line));
        }
        "tilemap" | "tilemap_renderer" => {
            // A 3 × 3 grid of tiles, some filled.
            let a = r.shrink(size * 0.12);
            let cell = a.width() / 3.0;
            for row in 0..3 {
                for column in 0..3 {
                    let tile = Rect::from_min_size(
                        a.min + Vec2::new(column as f32 * cell, row as f32 * cell),
                        Vec2::splat(cell),
                    )
                    .shrink(cell * 0.08);
                    if (row + column) % 2 == 0 || kind == "tilemap_renderer" && row == 2 {
                        painter.rect_filled(tile, 0.0, color.gamma_multiply(0.6));
                    }
                    painter.rect_stroke(tile, 0.0, line, egui::StrokeKind::Inside);
                }
            }
        }
        "video" => {
            // A screen with a play triangle.
            let a = r.shrink(size * 0.1);
            let screen = Rect::from_min_max(
                a.min + Vec2::new(0.0, a.height() * 0.15),
                a.max - Vec2::new(0.0, a.height() * 0.15),
            );
            painter.rect_stroke(screen, 2.0, line, egui::StrokeKind::Inside);
            let c = screen.center();
            let s = screen.height() * 0.28;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + Vec2::new(-s * 0.7, -s),
                    c + Vec2::new(s, 0.0),
                    c + Vec2::new(-s * 0.7, s),
                ],
                color,
                Stroke::NONE,
            ));
        }
        "director" => {
            // Timeline tracks with clips.
            let a = r.shrink(size * 0.12);
            for (index, (start, end)) in [(0.0, 0.55), (0.3, 1.0), (0.1, 0.7)].iter().enumerate() {
                let y = a.top() + a.height() * (0.2 + index as f32 * 0.3);
                painter.line_segment(
                    [Pos2::new(a.left(), y), Pos2::new(a.right(), y)],
                    Stroke::new(1.0_f32, color.gamma_multiply(0.4)),
                );
                let clip = Rect::from_min_max(
                    Pos2::new(a.left() + a.width() * start, y - a.height() * 0.1),
                    Pos2::new(a.left() + a.width() * end, y + a.height() * 0.1),
                );
                painter.rect_filled(clip, 1.5, color.gamma_multiply(0.75));
            }
            painter.line_segment(
                [
                    Pos2::new(a.center().x, a.top()),
                    Pos2::new(a.center().x, a.bottom()),
                ],
                line,
            );
        }
        "ui_document" => {
            // A page with a header and a button.
            let a = r.shrink(size * 0.14);
            painter.rect_stroke(a, 2.0, line, egui::StrokeKind::Inside);
            let header = Rect::from_min_size(
                a.min + Vec2::splat(a.width() * 0.15),
                Vec2::new(a.width() * 0.7, a.height() * 0.14),
            );
            painter.rect_filled(header, 1.0, color.gamma_multiply(0.7));
            let button = Rect::from_min_size(
                Pos2::new(a.left() + a.width() * 0.25, a.top() + a.height() * 0.58),
                Vec2::new(a.width() * 0.5, a.height() * 0.2),
            );
            painter.rect_filled(button, 2.0, color);
        }
        "terrain" => {
            // Hills over a ground line.
            let base = r.bottom() - r.height() * 0.15;
            let points: Vec<Pos2> = (0..=12)
                .map(|k| {
                    let t = k as f32 / 12.0;
                    let hill = (t * 7.0).sin() * 0.18 + (t * 3.0).sin() * 0.22 + 0.35;
                    Pos2::new(r.left() + r.width() * t, base - r.height() * hill)
                })
                .collect();
            let mut fill = points.clone();
            fill.push(Pos2::new(r.right(), base));
            fill.push(Pos2::new(r.left(), base));
            painter.add(egui::Shape::Path(egui::epaint::PathShape {
                points: fill,
                closed: true,
                fill: color.gamma_multiply(0.45),
                stroke: egui::epaint::PathStroke::NONE,
            }));
            painter.add(egui::Shape::line(points, line));
        }
        "mesh_filter" => {
            // A wireframe cube.
            let a = r.shrink(size * 0.12);
            let shift = Vec2::new(size * 0.18, -size * 0.18);
            let front = Rect::from_min_max(
                a.min + Vec2::new(0.0, size * 0.18),
                a.max - Vec2::new(size * 0.18, 0.0),
            );
            let back = front.translate(shift);
            painter.rect_stroke(front, 0.0, line, egui::StrokeKind::Middle);
            painter.rect_stroke(
                back,
                0.0,
                Stroke::new(line.width * 0.7, color.gamma_multiply(0.6)),
                egui::StrokeKind::Middle,
            );
            for (from, to) in [
                (front.left_top(), back.left_top()),
                (front.right_top(), back.right_top()),
                (front.right_bottom(), back.right_bottom()),
                (front.left_bottom(), back.left_bottom()),
            ] {
                painter.line_segment(
                    [from, to],
                    Stroke::new(line.width * 0.7, color.gamma_multiply(0.6)),
                );
            }
        }
        "mesh_renderer" => {
            // A shaded cube: three lit faces.
            let c = r.center();
            let w = r.width() * 0.4;
            let top = [
                c + Vec2::new(0.0, -w),
                c + Vec2::new(w * 0.87, -w * 0.5),
                c,
                c + Vec2::new(-w * 0.87, -w * 0.5),
            ];
            let left = [
                c + Vec2::new(-w * 0.87, -w * 0.5),
                c,
                c + Vec2::new(0.0, w),
                c + Vec2::new(-w * 0.87, w * 0.5),
            ];
            let right = [
                c,
                c + Vec2::new(w * 0.87, -w * 0.5),
                c + Vec2::new(w * 0.87, w * 0.5),
                c + Vec2::new(0.0, w),
            ];
            for (face, shade) in [(top, 1.0), (left, 0.7), (right, 0.45)] {
                painter.add(egui::Shape::convex_polygon(
                    face.to_vec(),
                    color.gamma_multiply(shade),
                    Stroke::NONE,
                ));
            }
        }
        "skinned_mesh" => {
            // A figure: head, body and limbs on bones.
            let c = r.center();
            let u = r.width();
            painter.circle_filled(c + Vec2::new(0.0, -u * 0.32), u * 0.11, color);
            let hip = c + Vec2::new(0.0, u * 0.1);
            let neck = c + Vec2::new(0.0, -u * 0.2);
            painter.line_segment([neck, hip], line);
            for end in [Vec2::new(-0.3, -0.02), Vec2::new(0.3, -0.08)] {
                painter.line_segment([neck + Vec2::new(0.0, u * 0.06), c + end * u], line);
            }
            for end in [Vec2::new(-0.2, 0.44), Vec2::new(0.2, 0.44)] {
                painter.line_segment([hip, c + end * u], line);
            }
            for joint in [neck, hip] {
                painter.circle_filled(joint, u * 0.05, Color32::from_gray(230));
            }
        }
        "nav_agent" => {
            // A cylinder with a heading arrow.
            let c = r.center();
            let u = r.width();
            let body =
                Rect::from_center_size(c + Vec2::new(0.0, u * 0.06), Vec2::new(u * 0.44, u * 0.56));
            painter.rect_filled(body, u * 0.2, color.gamma_multiply(0.55));
            painter.rect_stroke(body, u * 0.2, line, egui::StrokeKind::Inside);
            let tip = c + Vec2::new(u * 0.44, -u * 0.32);
            painter.arrow(
                c + Vec2::new(0.0, -u * 0.1),
                tip - (c + Vec2::new(0.0, -u * 0.1)),
                line,
            );
        }
        "nav_obstacle" => {
            // A block with a cut-out floor around it.
            let u = r.width();
            let floor = Rect::from_min_max(r.min + Vec2::new(0.0, u * 0.62), r.max);
            painter.rect_filled(
                floor,
                1.0,
                Color32::from_rgb(110, 170, 255).gamma_multiply(0.45),
            );
            let hole = Rect::from_center_size(
                Pos2::new(r.center().x, floor.center().y),
                Vec2::new(u * 0.6, floor.height()),
            );
            painter.rect_filled(hole, 0.0, Color32::from_gray(40));
            let block = Rect::from_center_size(
                Pos2::new(r.center().x, r.top() + u * 0.42),
                Vec2::new(u * 0.4, u * 0.6),
            );
            painter.rect_filled(block, 1.5, color);
        }
        "nav_link" => {
            // Two platforms joined by an arc.
            let u = r.width();
            let low = Pos2::new(r.left() + u * 0.2, r.bottom() - u * 0.15);
            let high = Pos2::new(r.right() - u * 0.2, r.top() + u * 0.4);
            painter.line_segment(
                [
                    low - Vec2::new(u * 0.18, 0.0),
                    low + Vec2::new(u * 0.12, 0.0),
                ],
                Stroke::new(line.width * 1.6, Color32::from_rgb(110, 170, 255)),
            );
            painter.line_segment(
                [
                    high - Vec2::new(u * 0.12, 0.0),
                    high + Vec2::new(u * 0.18, 0.0),
                ],
                Stroke::new(line.width * 1.6, Color32::from_rgb(110, 170, 255)),
            );
            let points: Vec<Pos2> = (0..=10)
                .map(|step| {
                    let t = step as f32 / 10.0;
                    let base = low.lerp(high, t);
                    base - Vec2::new(0.0, (t * (1.0 - t)) * u * 0.9)
                })
                .collect();
            painter.add(egui::Shape::line(points, line));
            painter.circle_filled(low, u * 0.06, color);
            painter.circle_filled(high, u * 0.06, color);
        }
        "rect_transform" => {
            // A rectangle with four anchor triangles at its corners.
            let a = r.shrink(size * 0.16);
            painter.rect_stroke(a, 1.0, line, egui::StrokeKind::Inside);
            let tick = size * 0.14;
            for (corner, dx, dy) in [
                (a.left_top(), -1.0, -1.0),
                (a.right_top(), 1.0, -1.0),
                (a.left_bottom(), -1.0, 1.0),
                (a.right_bottom(), 1.0, 1.0),
            ] {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        corner,
                        corner + Vec2::new(dx * tick, 0.0),
                        corner + Vec2::new(0.0, dy * tick),
                    ],
                    color,
                    Stroke::NONE,
                ));
            }
            painter.circle_stroke(a.center(), size * 0.07, line);
        }
        "canvas_scaler" => {
            // A small and a large frame, one inside the other.
            let big = r.shrink(size * 0.06);
            painter.rect_stroke(big, 1.0, line, egui::StrokeKind::Inside);
            let small = Rect::from_min_size(big.min, big.size() * 0.5);
            painter.rect_filled(small, 1.0, color.gamma_multiply(0.6));
            painter.arrow(
                small.right_bottom(),
                (big.right_bottom() - small.right_bottom()) * 0.8,
                line,
            );
        }
        "canvas_group" => {
            // Overlapping panes fading out.
            for (index, alpha) in [0.9_f32, 0.55, 0.3].iter().enumerate() {
                let offset = Vec2::splat(size * 0.14 * index as f32);
                let pane = Rect::from_min_size(r.min + offset, r.size() * 0.6);
                painter.rect_filled(pane, 1.5, color.gamma_multiply(*alpha));
            }
        }
        "horizontal_layout" | "vertical_layout" => {
            // Three cells in a row or a column inside a frame.
            let frame = r.shrink(size * 0.04);
            painter.rect_stroke(
                frame,
                1.0,
                Stroke::new(1.0_f32, color),
                egui::StrokeKind::Inside,
            );
            let inner = frame.shrink(size * 0.1);
            let horizontal = kind == "horizontal_layout";
            let gap = size * 0.06;
            let length = if horizontal {
                inner.width()
            } else {
                inner.height()
            };
            let cell = (length - gap * 2.0) / 3.0;
            for index in 0..3 {
                let start = index as f32 * (cell + gap);
                let rect = if horizontal {
                    Rect::from_min_size(
                        inner.min + Vec2::new(start, 0.0),
                        Vec2::new(cell, inner.height()),
                    )
                } else {
                    Rect::from_min_size(
                        inner.min + Vec2::new(0.0, start),
                        Vec2::new(inner.width(), cell),
                    )
                };
                painter.rect_filled(rect, 1.0, color.gamma_multiply(0.8));
            }
        }
        "grid_layout" => {
            let frame = r.shrink(size * 0.04);
            painter.rect_stroke(
                frame,
                1.0,
                Stroke::new(1.0_f32, color),
                egui::StrokeKind::Inside,
            );
            let inner = frame.shrink(size * 0.1);
            let gap = size * 0.06;
            let cell = (inner.width() - gap) / 2.0;
            for row in 0..2 {
                for column in 0..2 {
                    let min = inner.min
                        + Vec2::new(column as f32 * (cell + gap), row as f32 * (cell + gap));
                    painter.rect_filled(
                        Rect::from_min_size(min, Vec2::splat(cell)),
                        1.0,
                        color.gamma_multiply(0.8),
                    );
                }
            }
        }
        "layout_element" => {
            // One cell with min/preferred size markers.
            let cell =
                Rect::from_center_size(r.center(), Vec2::new(r.width() * 0.6, r.height() * 0.44));
            painter.rect_filled(cell, 1.5, color.gamma_multiply(0.7));
            let y = r.bottom() - size * 0.1;
            painter.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], line);
            for x in [cell.left(), cell.right()] {
                painter.line_segment(
                    [Pos2::new(x, y - size * 0.08), Pos2::new(x, y + size * 0.04)],
                    line,
                );
            }
        }
        "content_fitter" => {
            // A frame hugging its content, with inward arrows.
            let content = Rect::from_center_size(r.center(), r.size() * 0.36);
            painter.rect_filled(content, 1.0, color.gamma_multiply(0.75));
            let frame = content.expand(size * 0.08);
            painter.rect_stroke(
                frame,
                1.0,
                Stroke::new(1.0_f32, color),
                egui::StrokeKind::Outside,
            );
            for (from, to) in [
                (r.left_center(), frame.left_center()),
                (r.right_center(), frame.right_center()),
                (r.center_top(), frame.center_top()),
                (r.center_bottom(), frame.center_bottom()),
            ] {
                painter.line_segment([from, to], line);
            }
        }
        "ui_image" | "raw_image" => {
            // A picture: a frame with a mountain and a sun.
            let frame = r.shrink(size * 0.06);
            painter.rect_stroke(frame, 1.5, line, egui::StrokeKind::Inside);
            let base = frame.bottom() - size * 0.12;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(frame.left() + size * 0.1, base),
                    Pos2::new(
                        frame.left() + frame.width() * 0.42,
                        frame.top() + frame.height() * 0.38,
                    ),
                    Pos2::new(frame.right() - size * 0.1, base),
                ],
                color.gamma_multiply(if kind == "raw_image" { 0.45 } else { 0.8 }),
                Stroke::NONE,
            ));
            painter.circle_filled(
                Pos2::new(
                    frame.right() - frame.width() * 0.25,
                    frame.top() + frame.height() * 0.28,
                ),
                size * 0.08,
                color,
            );
        }
        "ui_text" => {
            // A capital T over lines.
            let top = r.top() + size * 0.12;
            painter.line_segment(
                [
                    Pos2::new(r.left() + size * 0.18, top),
                    Pos2::new(r.right() - size * 0.18, top),
                ],
                line,
            );
            painter.line_segment(
                [
                    Pos2::new(r.center().x, top),
                    Pos2::new(r.center().x, r.bottom() - size * 0.12),
                ],
                line,
            );
        }
        "ui_mask" | "rect_mask" => {
            // A frame cutting a circle.
            let frame = r.shrink(size * 0.18);
            painter.circle_filled(r.center(), size * 0.4, color.gamma_multiply(0.3));
            painter.rect_filled(frame, 1.0, color.gamma_multiply(0.75));
            if kind == "rect_mask" {
                painter.rect_stroke(r.shrink(size * 0.04), 1.0, line, egui::StrokeKind::Inside);
            }
        }
        "ui_outline" | "ui_shadow" => {
            // A square with a copy behind it.
            let front = Rect::from_min_size(r.min + Vec2::splat(size * 0.08), r.size() * 0.62);
            let back = front.translate(Vec2::splat(size * 0.16));
            if kind == "ui_shadow" {
                painter.rect_filled(back, 1.0, Color32::from_black_alpha(160));
            } else {
                painter.rect_stroke(
                    front.expand(size * 0.06),
                    1.0,
                    line,
                    egui::StrokeKind::Middle,
                );
            }
            painter.rect_filled(front, 1.0, color);
        }
        "position_uv1" => {
            // UV axes with a point.
            let origin = Pos2::new(r.left() + size * 0.14, r.bottom() - size * 0.14);
            painter.line_segment([origin, Pos2::new(r.right() - size * 0.08, origin.y)], line);
            painter.line_segment([origin, Pos2::new(origin.x, r.top() + size * 0.08)], line);
            painter.circle_filled(
                r.center() + Vec2::new(size * 0.08, -size * 0.08),
                size * 0.1,
                color,
            );
        }
        "selectable" | "ui_button" => {
            // A rounded button under a pointer.
            let button =
                Rect::from_center_size(r.center(), Vec2::new(r.width() * 0.9, r.height() * 0.5));
            if kind == "ui_button" {
                painter.rect_filled(button, size * 0.1, color.gamma_multiply(0.75));
            } else {
                painter.rect_stroke(button, size * 0.1, line, egui::StrokeKind::Inside);
            }
            let tip = button.center() + Vec2::new(size * 0.05, 0.0);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    tip,
                    tip + Vec2::new(0.0, size * 0.38),
                    tip + Vec2::new(size * 0.24, size * 0.28),
                ],
                Color32::from_gray(230),
                Stroke::NONE,
            ));
        }
        "ui_toggle" | "toggle_group" => {
            // Check boxes, one ticked.
            let rows = if kind == "toggle_group" { 2 } else { 1 };
            for row in 0..rows {
                let height = r.height() / rows as f32;
                let cell = Rect::from_center_size(
                    Pos2::new(r.center().x, r.top() + height * (row as f32 + 0.5)),
                    Vec2::splat(height.min(r.width()) * 0.7),
                );
                painter.rect_stroke(cell, 1.5, line, egui::StrokeKind::Inside);
                if row == 0 {
                    painter.line_segment(
                        [
                            cell.left_center() + Vec2::new(cell.width() * 0.2, 0.0),
                            cell.center_bottom() - Vec2::new(0.0, cell.height() * 0.2),
                        ],
                        line,
                    );
                    painter.line_segment(
                        [
                            cell.center_bottom() - Vec2::new(0.0, cell.height() * 0.2),
                            cell.right_top() + Vec2::new(-cell.width() * 0.15, cell.height() * 0.2),
                        ],
                        line,
                    );
                }
            }
        }
        "ui_slider" | "scrollbar" => {
            // A track with a handle.
            let track = Rect::from_center_size(r.center(), Vec2::new(r.width() * 0.9, size * 0.14));
            painter.rect_filled(track, 2.0, color.gamma_multiply(0.4));
            if kind == "ui_slider" {
                painter.rect_filled(
                    Rect::from_min_max(track.min, Pos2::new(track.center().x, track.bottom())),
                    2.0,
                    color,
                );
                painter.circle_filled(track.center(), size * 0.16, Color32::from_gray(230));
            } else {
                let handle = Rect::from_center_size(
                    track.center() + Vec2::new(size * 0.12, 0.0),
                    Vec2::new(size * 0.34, size * 0.26),
                );
                painter.rect_filled(handle, 2.0, color);
            }
        }
        "scroll_rect" => {
            // A frame with content and a scrollbar.
            let frame = r.shrink(size * 0.06);
            painter.rect_stroke(frame, 1.0, line, egui::StrokeKind::Inside);
            for row in 0..3 {
                let y = frame.top() + frame.height() * (0.25 + 0.25 * row as f32);
                painter.line_segment(
                    [
                        Pos2::new(frame.left() + size * 0.1, y),
                        Pos2::new(frame.right() - size * 0.24, y),
                    ],
                    Stroke::new(line.width, color.gamma_multiply(0.6)),
                );
            }
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(frame.right() - size * 0.14, frame.top() + size * 0.08),
                    Vec2::new(size * 0.08, frame.height() * 0.4),
                ),
                1.0,
                color,
            );
        }
        "dropdown" => {
            // A field with a down arrow and a list.
            let field = Rect::from_min_size(
                r.min + Vec2::new(0.0, size * 0.06),
                Vec2::new(r.width(), r.height() * 0.32),
            );
            painter.rect_stroke(field, 1.5, line, egui::StrokeKind::Inside);
            let c = Pos2::new(field.right() - size * 0.16, field.center().y);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + Vec2::new(-size * 0.08, -size * 0.04),
                    c + Vec2::new(size * 0.08, -size * 0.04),
                    c + Vec2::new(0.0, size * 0.06),
                ],
                color,
                Stroke::NONE,
            ));
            let list = Rect::from_min_max(
                Pos2::new(r.left() + size * 0.06, field.bottom() + size * 0.06),
                r.max,
            );
            painter.rect_filled(list, 1.0, color.gamma_multiply(0.35));
        }
        "input_field" => {
            // A field with a caret.
            let field = Rect::from_center_size(r.center(), Vec2::new(r.width(), r.height() * 0.5));
            painter.rect_stroke(field, 1.5, line, egui::StrokeKind::Inside);
            let x = field.left() + field.width() * 0.35;
            painter.line_segment(
                [
                    Pos2::new(x, field.top() + size * 0.08),
                    Pos2::new(x, field.bottom() - size * 0.08),
                ],
                line,
            );
        }
        "aspect_fitter" => {
            // A 16:9 box inside a square, with its diagonal.
            let frame = r.shrink(size * 0.04);
            painter.rect_stroke(
                frame,
                1.0,
                Stroke::new(1.0_f32, color.gamma_multiply(0.6)),
                egui::StrokeKind::Inside,
            );
            let wide = Rect::from_center_size(
                frame.center(),
                Vec2::new(frame.width(), frame.width() * 9.0 / 16.0),
            );
            painter.rect_filled(wide, 1.0, color.gamma_multiply(0.55));
            painter.line_segment([wide.left_bottom(), wide.right_top()], line);
        }
        "event_system" => {
            // A pointer arrow sending rings.
            let tip = Pos2::new(r.left() + r.width() * 0.22, r.top() + r.height() * 0.18);
            let arrow = [
                tip,
                Pos2::new(tip.x, tip.y + r.height() * 0.58),
                Pos2::new(tip.x + r.width() * 0.16, tip.y + r.height() * 0.44),
                Pos2::new(tip.x + r.width() * 0.4, tip.y + r.height() * 0.42),
            ];
            painter.add(egui::Shape::convex_polygon(
                arrow.to_vec(),
                color,
                Stroke::NONE,
            ));
            let c = Pos2::new(r.left() + r.width() * 0.68, r.top() + r.height() * 0.68);
            painter.circle_stroke(c, r.width() * 0.12, line);
            painter.circle_stroke(
                c,
                r.width() * 0.26,
                Stroke::new(line.width, color.gamma_multiply(0.6)),
            );
        }
        "input_module" => {
            // A mouse with a key beside it.
            let body = Rect::from_center_size(
                Pos2::new(r.left() + r.width() * 0.34, r.center().y),
                Vec2::new(r.width() * 0.42, r.height() * 0.7),
            );
            painter.rect_stroke(body, r.width() * 0.2, line, egui::StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(body.center().x, body.top()),
                    Pos2::new(body.center().x, body.top() + body.height() * 0.35),
                ],
                line,
            );
            let key = Rect::from_center_size(
                Pos2::new(r.left() + r.width() * 0.8, r.top() + r.height() * 0.66),
                Vec2::splat(r.width() * 0.3),
            );
            painter.rect_stroke(key, 2.0, line, egui::StrokeKind::Inside);
        }
        "raycaster" | "graphic_raycaster" => {
            // A ray from an eye to a target (a box or a square).
            let eye = Pos2::new(r.left() + r.width() * 0.12, r.center().y);
            let hit = Pos2::new(r.left() + r.width() * 0.68, r.center().y);
            painter.circle_filled(eye, r.width() * 0.1, color);
            painter.line_segment([eye, hit], line);
            let target = Rect::from_center_size(
                Pos2::new(r.left() + r.width() * 0.8, r.center().y),
                Vec2::new(r.width() * 0.24, r.height() * 0.6),
            );
            if kind == "raycaster" {
                painter.rect_filled(target, 2.0, color.gamma_multiply(0.45));
            }
            painter.rect_stroke(target, 2.0, line, egui::StrokeKind::Inside);
            painter.circle_filled(hit, r.width() * 0.06, color);
        }
        "gamepad" | "players" => {
            // A gamepad; the manager's has a plus for joining players.
            let body = Rect::from_center_size(
                Pos2::new(r.center().x, r.center().y + r.height() * 0.06),
                Vec2::new(r.width() * 0.9, r.height() * 0.5),
            );
            painter.rect_stroke(body, r.height() * 0.22, line, egui::StrokeKind::Inside);
            let pad = Pos2::new(body.left() + body.width() * 0.27, body.center().y);
            let arm = r.width() * 0.1;
            painter.line_segment([pad - Vec2::new(arm, 0.0), pad + Vec2::new(arm, 0.0)], line);
            painter.line_segment([pad - Vec2::new(0.0, arm), pad + Vec2::new(0.0, arm)], line);
            for (dx, dy) in [(0.68, -0.08), (0.8, 0.1)] {
                painter.circle_filled(
                    Pos2::new(
                        body.left() + body.width() * dx,
                        body.center().y + body.height() * dy,
                    ),
                    r.width() * 0.055,
                    color,
                );
            }
            if kind == "players" {
                let c = Pos2::new(r.right() - r.width() * 0.08, r.top() + r.height() * 0.1);
                painter.line_segment([c - Vec2::new(arm, 0.0), c + Vec2::new(arm, 0.0)], line);
                painter.line_segment([c - Vec2::new(0.0, arm), c + Vec2::new(0.0, arm)], line);
            }
        }
        "trigger" => {
            // A lightning bolt.
            let at = |x: f32, y: f32| Pos2::new(r.left() + r.width() * x, r.top() + r.height() * y);
            painter.add(egui::Shape::convex_polygon(
                vec![at(0.58, 0.05), at(0.22, 0.55), at(0.5, 0.55), at(0.5, 0.45)],
                color,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(0.5, 0.45), at(0.78, 0.45), at(0.42, 0.95), at(0.5, 0.55)],
                color,
                Stroke::NONE,
            ));
        }
        "rigidbody" => {
            // A falling ball with a downward arrow.
            let c = r.center();
            let radius = r.width() * 0.26;
            let ball = Pos2::new(c.x - r.width() * 0.12, c.y - r.height() * 0.14);
            painter.circle_filled(ball, radius, color.gamma_multiply(0.35));
            painter.circle_stroke(ball, radius, line);
            let x = c.x + r.width() * 0.3;
            let top = c.y - r.height() * 0.36;
            let bottom = c.y + r.height() * 0.4;
            painter.line_segment([Pos2::new(x, top), Pos2::new(x, bottom)], line);
            let head = r.width() * 0.12;
            painter.line_segment(
                [Pos2::new(x - head, bottom - head), Pos2::new(x, bottom)],
                line,
            );
            painter.line_segment(
                [Pos2::new(x + head, bottom - head), Pos2::new(x, bottom)],
                line,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + r.width() * 0.1, r.bottom() - r.height() * 0.06),
                    Pos2::new(r.right() - r.width() * 0.3, r.bottom() - r.height() * 0.06),
                ],
                line,
            );
        }
        "speaker" => {
            // A loudspeaker with two sound waves.
            let c = r.center();
            let h = r.height();
            let w = r.width();
            let left = c.x - w * 0.36;
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(left, c.y - h * 0.13),
                    Pos2::new(left + w * 0.16, c.y + h * 0.13),
                ),
                size * 0.02,
                color,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(left + w * 0.14, c.y - h * 0.13),
                    Pos2::new(left + w * 0.4, c.y - h * 0.34),
                    Pos2::new(left + w * 0.4, c.y + h * 0.34),
                    Pos2::new(left + w * 0.14, c.y + h * 0.13),
                ],
                color,
                Stroke::NONE,
            ));
            let center = Pos2::new(left + w * 0.38, c.y);
            for radius in [w * 0.2, w * 0.36] {
                let points: Vec<Pos2> = (-4..=4)
                    .map(|step| {
                        let angle = step as f32 * 0.17;
                        center + Vec2::angled(angle) * radius
                    })
                    .collect();
                painter.add(egui::Shape::line(points, Stroke::new(line.width, color)));
            }
        }
        "lod" => {
            // Three boxes shrinking with distance.
            let a = r.shrink(size * 0.1);
            for (index, side) in [0.42, 0.3, 0.18].iter().enumerate() {
                let x = a.left() + a.width() * (0.18 + index as f32 * 0.33);
                let box_rect = Rect::from_center_size(
                    Pos2::new(x, a.center().y),
                    Vec2::splat(a.width() * side),
                );
                painter.rect_stroke(box_rect, 1.0, line, egui::StrokeKind::Inside);
            }
        }
        "anchor" => {
            // A light on an orbit around a target.
            let c = r.center();
            let radius = r.width() * 0.34;
            painter.circle_stroke(c, radius, Stroke::new(1.0_f32, color.gamma_multiply(0.6)));
            painter.circle_filled(c, size * 0.06, color.gamma_multiply(0.7));
            let light = c + Vec2::new(radius * 0.7, -radius * 0.7);
            painter.circle_filled(light, size * 0.12, color);
            painter.line_segment([light, c], line);
        }
        "light_probe" => {
            // A cube of probe spheres.
            let a = r.shrink(size * 0.18);
            painter.rect_stroke(
                a,
                0.0,
                Stroke::new(1.0_f32, color.gamma_multiply(0.5)),
                egui::StrokeKind::Inside,
            );
            for corner in [
                a.left_top(),
                a.right_top(),
                a.left_bottom(),
                a.right_bottom(),
            ] {
                painter.circle_filled(corner, size * 0.09, color);
            }
        }
        "occlusion" => {
            // A box hiding an object behind it.
            let a = r.shrink(size * 0.14);
            painter.circle_stroke(
                a.center() + Vec2::new(a.width() * 0.2, -a.height() * 0.2),
                a.width() * 0.22,
                Stroke::new(1.0_f32, color.gamma_multiply(0.5)),
            );
            let front = Rect::from_min_size(
                a.min + Vec2::new(0.0, a.height() * 0.3),
                Vec2::new(a.width() * 0.6, a.height() * 0.7),
            );
            painter.rect_filled(front, 1.0, color.gamma_multiply(0.7));
        }
        "portal" => {
            // A doorway.
            let a = r.shrink(size * 0.16);
            let door = Rect::from_min_max(
                Pos2::new(a.left() + a.width() * 0.2, a.top()),
                Pos2::new(a.right() - a.width() * 0.2, a.bottom()),
            );
            painter.rect_stroke(door, 2.0, line, egui::StrokeKind::Inside);
            painter.rect_filled(door.shrink(size * 0.08), 1.0, color.gamma_multiply(0.35));
        }
        "reflection" => {
            // A mirrored sphere.
            let c = r.center();
            let radius = r.width() * 0.36;
            painter.circle_filled(c, radius, color.gamma_multiply(0.5));
            painter.circle_stroke(c, radius, line);
            painter.circle_filled(
                c + Vec2::new(-radius * 0.35, -radius * 0.35),
                radius * 0.25,
                Color32::WHITE,
            );
        }
        "sorting" => {
            // Stacked layers.
            let a = r.shrink(size * 0.12);
            for index in 0..3 {
                let shift = Vec2::new(index as f32 * size * 0.12, index as f32 * size * 0.12);
                let layer = Rect::from_min_size(a.min + shift, a.size() * 0.66);
                painter.rect_filled(layer, 1.5, color.gamma_multiply(0.3 + index as f32 * 0.25));
                painter.rect_stroke(
                    layer,
                    1.5,
                    Stroke::new(1.0_f32, color),
                    egui::StrokeKind::Inside,
                );
            }
        }
        "sprite" => {
            // A picture: a sun over hills.
            let a = r.shrink(size * 0.12);
            painter.rect_stroke(a, 2.0, line, egui::StrokeKind::Inside);
            painter.circle_filled(
                a.center() + Vec2::new(a.width() * 0.2, -a.height() * 0.18),
                size * 0.09,
                color,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(a.left() + 2.0, a.bottom() - 2.0),
                    Pos2::new(a.center().x - a.width() * 0.05, a.center().y),
                    Pos2::new(a.right() - 2.0, a.bottom() - 2.0),
                ],
                color.gamma_multiply(0.7),
                Stroke::NONE,
            ));
        }
        "streaming" => {
            // Arrows streaming down into a box.
            let a = r.shrink(size * 0.14);
            let tray =
                Rect::from_min_max(Pos2::new(a.left(), a.bottom() - a.height() * 0.25), a.max);
            painter.rect_stroke(tray, 1.0, line, egui::StrokeKind::Inside);
            for x in [0.3, 0.7] {
                let px = a.left() + a.width() * x;
                painter.arrow(
                    Pos2::new(px, a.top()),
                    Vec2::new(0.0, a.height() * 0.55),
                    line,
                );
            }
        }
        "sky" => {
            // Sun above a horizon.
            let horizon = r.top() + r.height() * 0.68;
            painter.circle_filled(
                Pos2::new(r.center().x, horizon),
                r.width() * 0.28,
                Color32::from_rgb(250, 200, 70),
            );
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(r.left(), horizon), r.right_bottom()),
                size * 0.04,
                color,
            );
        }
        "post" => {
            // Lens aperture.
            let c = r.center();
            let radius = r.width() * 0.42;
            painter.circle_stroke(c, radius, Stroke::new(line.width, color));
            for step in 0..6 {
                let angle = step as f32 * std::f32::consts::TAU / 6.0;
                let a = c + Vec2::angled(angle) * radius;
                let b = c + Vec2::angled(angle + 2.0) * radius * 0.45;
                painter.line_segment([a, b], Stroke::new(line.width, color));
            }
        }
        "quality" => {
            // Sliders.
            for (row, knob) in [(0.25, 0.65), (0.5, 0.3), (0.75, 0.55)] {
                let y = r.top() + r.height() * row;
                painter.line_segment(
                    [Pos2::new(r.left(), y), Pos2::new(r.right(), y)],
                    Stroke::new(line.width, color.gamma_multiply(0.6)),
                );
                painter.circle_filled(
                    Pos2::new(r.left() + r.width() * knob, y),
                    r.width() * 0.1,
                    color,
                );
            }
        }
        "empty" => {
            // Transform axes in a dashed box.
            let c = r.center();
            let arm = r.width() * 0.36;
            for (direction, axis) in [
                (Vec2::new(1.0, 0.0), 0usize),
                (Vec2::new(0.0, -1.0), 1),
                (Vec2::new(-0.7, 0.7), 2),
            ] {
                painter.line_segment(
                    [c, c + direction.normalized() * arm],
                    Stroke::new(line.width, crate::gizmo::AXIS_COLORS[axis]),
                );
            }
            painter.circle_stroke(
                c,
                r.width() * 0.46,
                Stroke::new(1.0_f32, color.gamma_multiply(0.6)),
            );
        }
        "sphere" => {
            let c = r.center();
            let radius = r.width() * 0.42;
            painter.circle_filled(c, radius, color.gamma_multiply(0.6));
            painter.circle_filled(
                c - Vec2::splat(radius * 0.25),
                radius * 0.62,
                color.gamma_multiply(0.85),
            );
            painter.circle_filled(c - Vec2::splat(radius * 0.4), radius * 0.22, color);
        }
        "cylinder" | "capsule" => {
            let w = r.width() * 0.62;
            let cap = r.height() * 0.14;
            let body = Rect::from_center_size(r.center(), Vec2::new(w, r.height() * 0.66));
            let rounding = if kind == "capsule" {
                w / 2.0
            } else {
                size * 0.04
            };
            painter.rect_filled(
                body.expand2(Vec2::new(0.0, cap * 0.6)),
                rounding,
                color.gamma_multiply(0.6),
            );
            if kind == "cylinder" {
                let top = Rect::from_center_size(
                    Pos2::new(body.center().x, body.top() - cap * 0.1),
                    Vec2::new(w, cap * 1.4),
                );
                painter.add(egui::Shape::ellipse_filled(
                    top.center(),
                    top.size() / 2.0,
                    color,
                ));
            } else {
                painter.rect_filled(
                    Rect::from_center_size(
                        body.center() - Vec2::new(w * 0.18, 0.0),
                        Vec2::new(w * 0.16, body.height() * 0.8),
                    ),
                    w * 0.08,
                    color.gamma_multiply(0.95),
                );
            }
        }
        "plane" => {
            let c = r.center();
            let w = r.width() * 0.48;
            let h = r.height() * 0.22;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x, c.y - h),
                    Pos2::new(c.x + w, c.y),
                    Pos2::new(c.x, c.y + h),
                    Pos2::new(c.x - w, c.y),
                ],
                color.gamma_multiply(0.75),
                Stroke::new(1.0_f32, color),
            ));
        }
        "quad" | "canvas" => {
            let quad = Rect::from_center_size(r.center(), Vec2::splat(r.width() * 0.7));
            painter.rect_filled(quad, size * 0.04, color.gamma_multiply(0.6));
            painter.rect_stroke(
                quad,
                size * 0.04,
                Stroke::new(1.0_f32, color),
                egui::StrokeKind::Inside,
            );
        }
        "circle" => {
            painter.circle_filled(r.center(), r.width() * 0.38, color.gamma_multiply(0.6));
            painter.circle_stroke(r.center(), r.width() * 0.38, Stroke::new(1.0_f32, color));
        }
        "object" | "model" | "cube" | "prefab" => {
            // Isometric cube.
            let c = r.center();
            let w = r.width() * 0.42;
            let h = r.height() * 0.24;
            let top = Pos2::new(c.x, c.y - h * 1.7);
            let left = Pos2::new(c.x - w, c.y - h * 0.7);
            let right = Pos2::new(c.x + w, c.y - h * 0.7);
            let center = Pos2::new(c.x, c.y + h * 0.3);
            let bottom = Pos2::new(c.x, c.y + h * 2.0);
            let left_bottom = Pos2::new(c.x - w, c.y + h);
            let right_bottom = Pos2::new(c.x + w, c.y + h);
            painter.add(egui::Shape::convex_polygon(
                vec![top, right, center, left],
                color.gamma_multiply(1.0),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![left, center, bottom, left_bottom],
                color.gamma_multiply(0.7),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![center, right, right_bottom, bottom],
                color.gamma_multiply(0.5),
                Stroke::NONE,
            ));
        }
        _ => {
            // A page with a folded corner and a kind mark.
            let page = Rect::from_center_size(r.center(), Vec2::new(r.width() * 0.74, r.height()));
            let fold = page.width() * 0.3;
            let paper = if visuals.dark_mode {
                Color32::from_rgb(214, 218, 226)
            } else {
                Color32::from_rgb(246, 247, 250)
            };
            painter.add(egui::Shape::convex_polygon(
                vec![
                    page.left_top(),
                    Pos2::new(page.right() - fold, page.top()),
                    Pos2::new(page.right(), page.top() + fold),
                    page.right_bottom(),
                    page.left_bottom(),
                ],
                paper,
                Stroke::new(1.0_f32, Color32::from_black_alpha(60)),
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(page.right() - fold, page.top()),
                    Pos2::new(page.right(), page.top() + fold),
                    Pos2::new(page.right() - fold, page.top() + fold),
                ],
                Color32::from_gray(170),
                Stroke::NONE,
            ));
            let mark = Rect::from_min_max(
                Pos2::new(page.left(), page.bottom() - page.height() * 0.42),
                Pos2::new(page.right(), page.bottom()),
            );
            let badge = |text: &str| {
                painter.rect_filled(mark.shrink(size * 0.04), size * 0.05, color);
                painter.text(
                    mark.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional((size * 0.24).clamp(6.0, 22.0)),
                    Color32::WHITE,
                );
            };
            match kind {
                "scene" => badge("SCN"),
                "script" => badge("</>"),
                "shader" => badge("FX"),
                "audio" => badge("♪"),
                "data" => badge("{ }"),
                "material" => badge("MAT"),
                "image" => {
                    let area = page.shrink2(Vec2::new(page.width() * 0.14, page.height() * 0.2));
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            area.left_bottom(),
                            Pos2::new(
                                area.left() + area.width() * 0.4,
                                area.top() + area.height() * 0.35,
                            ),
                            Pos2::new(area.left() + area.width() * 0.7, area.bottom()),
                        ],
                        color,
                        Stroke::NONE,
                    ));
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(area.left() + area.width() * 0.45, area.bottom()),
                            Pos2::new(
                                area.left() + area.width() * 0.72,
                                area.top() + area.height() * 0.55,
                            ),
                            area.right_bottom(),
                        ],
                        color.gamma_multiply(0.7),
                        Stroke::NONE,
                    ));
                    painter.circle_filled(
                        Pos2::new(
                            area.right() - area.width() * 0.18,
                            area.top() + area.height() * 0.15,
                        ),
                        area.width() * 0.1,
                        Color32::from_rgb(240, 200, 90),
                    );
                }
                _ => {
                    for row in 0..3 {
                        let y = page.top() + page.height() * (0.42 + row as f32 * 0.17);
                        painter.line_segment(
                            [
                                Pos2::new(page.left() + page.width() * 0.18, y),
                                Pos2::new(page.right() - page.width() * 0.18, y),
                            ],
                            Stroke::new(line.width * 0.7, Color32::from_gray(140)),
                        );
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------- thumbnails

const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TEXTURES: usize = 128;
const PREVIEW_PIXELS: u32 = 256;
const RECHECK: Duration = Duration::from_secs(2);

type Stamp = (u64, Option<SystemTime>);

struct Thumbnail {
    texture: Option<egui::TextureHandle>,
    stamp: Stamp,
    checked: Instant,
}

struct Job {
    path: String,
    stamp: Stamp,
    result: mpsc::Receiver<Option<egui::ColorImage>>,
}

#[derive(Default)]
struct Thumbnails {
    root: Option<PathBuf>,
    entries: HashMap<String, Thumbnail>,
    order: VecDeque<String>,
    pending: Option<Job>,
}

fn stamp(root: &Path, path: &str) -> Option<Stamp> {
    let target = crate::authoring::files::resolve(root, path, false).ok()?;
    let meta = target.metadata().ok()?;
    meta.is_file().then(|| (meta.len(), meta.modified().ok()))
}

fn decode(root: &Path, path: &str) -> Option<egui::ColorImage> {
    let format = match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => image::ImageFormat::Png,
        "jpg" | "jpeg" => image::ImageFormat::Jpeg,
        "ppm" | "pnm" => image::ImageFormat::Pnm,
        _ => return None,
    };
    let target = crate::authoring::files::resolve(root, path, false).ok()?;
    let file = std::fs::File::open(target).ok()?;
    if file.metadata().ok()?.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .ok()?
        .thumbnail(PREVIEW_PIXELS, PREVIEW_PIXELS)
        .to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

impl Thumbnails {
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.pending else {
            return;
        };
        let image = match job.result.try_recv() {
            Ok(image) => image,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(30));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(job) = self.pending.take() else {
            return;
        };
        let texture = image.map(|image| {
            ctx.load_texture(
                format!("axiom-preview:{}", job.path),
                image,
                egui::TextureOptions::LINEAR,
            )
        });
        if self.entries.len() >= MAX_TEXTURES {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
        self.order.retain(|path| path != &job.path);
        self.order.push_back(job.path.clone());
        self.entries.insert(
            job.path,
            Thumbnail {
                texture,
                stamp: job.stamp,
                checked: Instant::now(),
            },
        );
        ctx.request_repaint();
    }

    fn get(&mut self, ctx: &egui::Context, path: &str) -> Option<egui::TextureHandle> {
        let root = asset_root()?;
        if self.root.as_ref() != Some(&root) {
            self.entries.clear();
            self.order.clear();
            self.root = Some(root.clone());
        }
        self.poll(ctx);
        if let Some(entry) = self.entries.get_mut(path) {
            if entry.checked.elapsed() < RECHECK {
                return entry.texture.clone();
            }
            entry.checked = Instant::now();
            if stamp(&root, path) == Some(entry.stamp) {
                return entry.texture.clone();
            }
        }
        let current = self
            .entries
            .get(path)
            .and_then(|entry| entry.texture.clone());
        if self.pending.is_none() {
            let stamp = stamp(&root, path)?;
            let (sender, receiver) = mpsc::channel();
            let worker = ctx.clone();
            let owned = path.to_owned();
            let started = std::thread::Builder::new()
                .name("axiom-preview".into())
                .spawn(move || {
                    let _ = sender.send(decode(&root, &owned));
                    worker.request_repaint();
                });
            if started.is_ok() {
                self.pending = Some(Job {
                    path: path.to_owned(),
                    stamp,
                    result: receiver,
                });
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        current
    }
}

/// Preview texture of a project image, decoded off the UI thread. Each
/// egui context (detached windows) has its own cache.
fn preview(ctx: &egui::Context, path: &str) -> Option<egui::TextureHandle> {
    let cache = ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Thumbnails>>>(egui::Id::new("axiom_previews"))
            .clone()
    });
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.get(ctx, path)
}

fn paint_texture(painter: &egui::Painter, rect: Rect, texture: &egui::TextureHandle) {
    let size = texture.size_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    painter.image(
        texture.id(),
        Rect::from_center_size(rect.center(), size * scale),
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// `Ui::Image`: a project image preview.
pub(crate) fn image(ui: &mut egui::Ui, path: &str, size: f32) {
    let size = size.clamp(16.0, 1024.0);
    match preview(ui.ctx(), path) {
        Some(texture) => {
            let natural = texture.size_vec2();
            let scale = (size / natural.x.max(natural.y)).min(4.0);
            let (rect, _) = ui.allocate_exact_size(natural * scale, Sense::hover());
            paint_texture(ui.painter(), rect, &texture);
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(size.min(96.0)), Sense::hover());
            paint_icon(ui.painter(), rect, "image", ui.visuals());
        }
    }
}

/// Steps of a ruler, in seconds.
const RULER: [f32; 12] = [
    0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0,
];
const TIMELINE_ROW: f32 = 18.0;
const TIMELINE_NAMES: f32 = 170.0;

/// What a drag on a time line does.
#[derive(Clone, Copy, PartialEq)]
enum TimelineDrag {
    Seek,
    /// Keys, from the time where they were taken.
    Keys(f32),
    /// A frame around keys, from a time and a height.
    Frame(f32, f32),
}

/// How much of a time line is seen.
#[derive(Clone, Copy)]
struct TimelineView {
    /// 1: all of it.
    zoom: f32,
    start: f32,
    scroll: f32,
}

/// `Ui::Timeline`: a ruler, a line for the time and rows of keys.
pub(crate) fn timeline(
    ui: &mut egui::Ui,
    timeline: &axiom_plugin_sdk::ui::Timeline,
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    use axiom_plugin_sdk::ui::TimelineAction;
    let id = ui.id().with(("timeline", &timeline.id));
    let width = ui.available_width().max(260.0);
    let height = timeline.height.clamp(60.0, 2000.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
    let mut view = ui
        .data(|data| data.get_temp::<TimelineView>(id))
        .unwrap_or(TimelineView {
            zoom: 1.0,
            start: 0.0,
            scroll: 0.0,
        });
    let duration = timeline.duration.max(timeline.time).max(0.05);
    let left = rect.left() + TIMELINE_NAMES;
    let across = (rect.right() - left - 12.0).max(40.0);
    let top = rect.top() + 22.0;
    let below = (timeline.rows.len() as f32 * TIMELINE_ROW - (rect.bottom() - top)).max(0.0);
    let pointer = response.hover_pos().or(response.interact_pointer_pos());
    if let Some(at) = response.hover_pos() {
        let (wheel, zooms) = ui.input(|input| {
            (
                input.smooth_scroll_delta.y,
                input.modifiers.ctrl || input.modifiers.command,
            )
        });
        let zoomed = ui.input(|input| input.zoom_delta());
        if zoomed != 1.0 || wheel != 0.0 && zooms {
            let under = view.start + (at.x - left) / across * duration / view.zoom;
            let by = if zoomed != 1.0 {
                zoomed
            } else {
                (wheel * 0.005).exp()
            };
            view.zoom = (view.zoom * by).clamp(1.0, 200.0);
            view.start = under - (at.x - left) / across * duration / view.zoom;
        } else if wheel != 0.0 {
            view.scroll -= wheel;
        }
    }
    let span = duration / view.zoom;
    view.start = view.start.clamp(0.0, (duration - span).max(0.0));
    view.scroll = view.scroll.clamp(0.0, below);
    ui.data_mut(|data| data.insert_temp(id, view));
    let x = |time: f32| left + 6.0 + (time - view.start) / span * (across - 6.0);
    let rate = if timeline.rate.is_finite() {
        timeline.rate.clamp(1.0, 240.0)
    } else {
        30.0
    };
    let time_at = |x: f32| {
        let time = view.start + (x - left - 6.0) / (across - 6.0) * span;
        ((time * rate).round() / rate).max(0.0)
    };
    let row_at = |index: usize| top + index as f32 * TIMELINE_ROW - view.scroll;
    let picked = |row: &str, time: f32| {
        let mut keys = timeline.selected.iter();
        keys.any(|(own, key)| own == row && (key - time).abs() < 5e-4)
    };
    // The key under the pointer.
    let found = |at: Pos2| {
        let index = ((at.y - top + view.scroll) / TIMELINE_ROW).floor();
        if at.y < top || at.x < left || index < 0.0 {
            return None;
        }
        let row = timeline.rows.get(index as usize)?;
        let near = row.times.iter().map(|time| (time, (x(*time) - at.x).abs()));
        let (time, _) = near
            .filter(|(_, far)| *far <= 6.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        Some((row.id.clone(), *time))
    };
    let send = |events: &mut Vec<Event>, action: TimelineAction| {
        let (action, value) = action.to_event(&timeline.id);
        crate::wasm_panels::push(events, key, &action, value);
    };
    let more = ui.input(|input| input.modifiers.ctrl || input.modifiers.command);
    let memory = id.with("drag");
    let mut drag = ui.data(|data| data.get_temp::<TimelineDrag>(memory));
    if response.is_pointer_button_down_on() || response.clicked() {
        response.request_focus();
    }
    if response.drag_started_by(egui::PointerButton::Primary) {
        let press = ui.input(|input| input.pointer.press_origin());
        drag = press.filter(|at| at.x >= left).map(|at| match found(at) {
            _ if at.y < top => TimelineDrag::Seek,
            Some((row, time)) => {
                if !picked(&row, time) {
                    send(events, TimelineAction::Select(vec![(row, time)]));
                }
                TimelineDrag::Keys(time)
            }
            None => TimelineDrag::Frame(at.x, at.y),
        });
    }
    if let (Some(at), true) = (pointer, response.clicked()) {
        if at.y < top && at.x >= left {
            send(events, TimelineAction::Seek(time_at(at.x)));
        } else if at.x >= left {
            let mut keys = if more {
                timeline.selected.clone()
            } else {
                Vec::new()
            };
            if let Some((row, time)) = found(at) {
                if more && picked(&row, time) {
                    keys.retain(|(own, key)| *own != row || (key - time).abs() >= 5e-4);
                } else {
                    keys.push((row, time));
                }
            }
            send(events, TimelineAction::Select(keys));
        }
    }
    let at = ui.input(|input| input.pointer.latest_pos());
    let mut shift = 0.0;
    let mut frame = None;
    if let (Some(kind), Some(at)) = (drag, at) {
        let ended = !ui.input(|input| input.pointer.primary_down());
        match kind {
            TimelineDrag::Seek => {
                let time = time_at(at.x.max(left));
                if (time - timeline.time).abs() > 1e-4 {
                    send(events, TimelineAction::Seek(time));
                }
            }
            TimelineDrag::Keys(from) => {
                shift = time_at(at.x) - from;
                // From frame to frame, also for keys between them.
                shift = (shift * rate).round() / rate;
                if ended && shift != 0.0 {
                    send(events, TimelineAction::Move(shift));
                }
            }
            TimelineDrag::Frame(fx, fy) => {
                let around = egui::Rect::from_two_pos(Pos2::new(fx, fy), at);
                frame = Some(around);
                if ended {
                    let mut keys = if more {
                        timeline.selected.clone()
                    } else {
                        Vec::new()
                    };
                    for (index, row) in timeline.rows.iter().enumerate() {
                        let middle = row_at(index) + TIMELINE_ROW / 2.0;
                        for time in &row.times {
                            let inside = around.contains(Pos2::new(x(*time), middle));
                            if inside && !keys.contains(&(row.id.clone(), *time)) {
                                keys.push((row.id.clone(), *time));
                            }
                        }
                    }
                    send(events, TimelineAction::Select(keys));
                }
            }
        }
        if ended {
            drag = None;
        }
        ui.ctx().request_repaint();
    }
    ui.data_mut(|data| match drag {
        Some(drag) => data.insert_temp(memory, drag),
        None => data.remove::<TimelineDrag>(memory),
    });
    if response.has_focus() && !timeline.selected.is_empty() {
        let delete =
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
        if delete {
            send(events, TimelineAction::Delete);
        }
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, visuals.extreme_bg_color);
    let inside = ui.painter_at(egui::Rect::from_min_max(
        Pos2::new(left, rect.top()),
        rect.max,
    ));
    // The end of the clip.
    let end = x(timeline.duration);
    if end < rect.right() {
        let after = egui::Rect::from_min_max(Pos2::new(end, rect.top()), rect.max);
        inside.rect_filled(after, 0.0, Color32::from_black_alpha(70));
    }
    let weak = visuals.weak_text_color();
    let step = RULER.into_iter().find(|step| step / span * across >= 55.0);
    let step = step.unwrap_or(duration);
    let first = (view.start / step).floor() as i32;
    for tick in first..first + 200 {
        let time = tick as f32 * step;
        if time > view.start + span {
            break;
        }
        let at = x(time);
        let line = Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color);
        inside.line_segment(
            [
                Pos2::new(at, rect.top() + 14.0),
                Pos2::new(at, rect.bottom()),
            ],
            line,
        );
        inside.text(
            Pos2::new(at + 2.0, rect.top() + 1.0),
            egui::Align2::LEFT_TOP,
            format!("{time:.*}", if step < 0.1 { 2 } else { 1 }),
            egui::FontId::proportional(10.0),
            weak,
        );
    }
    let list = egui::Rect::from_min_max(Pos2::new(rect.left(), top), rect.max);
    let names = ui.painter_at(egui::Rect::from_min_max(
        list.min,
        Pos2::new(left, list.bottom()),
    ));
    let keys = ui.painter_at(egui::Rect::from_min_max(Pos2::new(left, top), list.max));
    for (index, row) in timeline.rows.iter().enumerate() {
        let y = row_at(index);
        if y + TIMELINE_ROW < top || y > rect.bottom() {
            continue;
        }
        let middle = y + TIMELINE_ROW / 2.0;
        names.text(
            Pos2::new(rect.left() + 6.0, middle),
            egui::Align2::LEFT_CENTER,
            &row.label,
            egui::FontId::proportional(12.0),
            visuals.text_color(),
        );
        for time in &row.times {
            let on = picked(&row.id, *time);
            let at = Pos2::new(x(*time + if on { shift } else { 0.0 }), middle);
            if at.x < left - 6.0 || at.x > rect.right() + 6.0 {
                continue;
            }
            let color = if on {
                Color32::from_rgb(255, 200, 70)
            } else {
                Color32::from_gray(170)
            };
            let size = 4.5;
            let points = [(0.0, -size), (size, 0.0), (0.0, size), (-size, 0.0)];
            let points = points.map(|(x, y)| at + Vec2::new(x, y));
            keys.add(egui::Shape::convex_polygon(
                points.into(),
                color,
                Stroke::NONE,
            ));
        }
    }
    if let Some(frame) = frame {
        let line = Stroke::new(1.0_f32, visuals.selection.stroke.color);
        let fill = visuals.selection.bg_fill.gamma_multiply(0.25);
        inside.rect(frame, 0.0, fill, line, egui::StrokeKind::Inside);
    }
    let now = x(timeline.time);
    let line = Stroke::new(1.5_f32, Color32::from_rgb(235, 90, 80));
    inside.line_segment(
        [Pos2::new(now, rect.top()), Pos2::new(now, rect.bottom())],
        line,
    );
}

/// `Ui::Plot`: a line chart filling the width, with an optional dashed
/// reference line and the latest value at the top right.
pub(crate) fn plot(
    ui: &mut egui::Ui,
    values: &[f32],
    min: f32,
    max: f32,
    marker: Option<f32>,
    height: f32,
) {
    let height = height.clamp(24.0, 400.0);
    let width = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let visuals = ui.visuals();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, visuals.extreme_bg_color);
    let (min, max) = if min.is_finite() && max.is_finite() && max > min {
        (min, max)
    } else {
        (0.0, 1.0)
    };
    let values = &values[values.len().saturating_sub(1024)..];
    let y = |value: f32| {
        let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
        rect.bottom() - 2.0 - t * (rect.height() - 4.0)
    };
    if let Some(marker) = marker.filter(|value| value.is_finite()) {
        let at = y(marker);
        let stroke = Stroke::new(1.0_f32, Color32::from_rgb(230, 180, 80).gamma_multiply(0.7));
        let mut x = rect.left();
        while x < rect.right() {
            painter.line_segment(
                [Pos2::new(x, at), Pos2::new((x + 5.0).min(rect.right()), at)],
                stroke,
            );
            x += 9.0;
        }
    }
    if values.len() >= 2 {
        let step = rect.width() / (values.len() - 1) as f32;
        let points: Vec<Pos2> = values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let value = if value.is_finite() { *value } else { min };
                Pos2::new(rect.left() + index as f32 * step, y(value))
            })
            .collect();
        painter.add(egui::Shape::line(
            points,
            Stroke::new(1.5_f32, visuals.selection.bg_fill.gamma_multiply(1.4)),
        ));
    }
    if let Some(last) = values.last().filter(|value| value.is_finite()) {
        painter.text(
            rect.right_top() + Vec2::new(-4.0, 2.0),
            egui::Align2::RIGHT_TOP,
            format!("{last:.2}"),
            egui::FontId::monospace(11.0),
            visuals.weak_text_color(),
        );
    }
    painter.text(
        rect.left_top() + Vec2::new(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        format!("{max:.0}"),
        egui::FontId::monospace(10.0),
        visuals.weak_text_color(),
    );
}

// --------------------------------------------------------- simple ones

/// `Ui::Split`: two panes with a draggable divider filling the height.
pub(crate) fn split(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) {
    let memory = ui.id().with(("wasm_split", id));
    let available = ui.available_size();
    let height = available.y.max(80.0);
    let stored = ui.data(|data| data.get_temp::<f32>(memory));
    let width = stored
        .unwrap_or(width)
        .clamp(60.0, (available.x - 120.0).max(60.0));
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            Vec2::new(width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(Vec2::new(width, height));
                ui.set_max_width(width);
                egui::ScrollArea::both()
                    .id_salt(memory.with("left"))
                    .auto_shrink([false, false])
                    .drag_to_scroll(false)
                    .show(ui, left);
            },
        );
        let (rect, response) = ui.allocate_exact_size(Vec2::new(6.0, height), Sense::drag());
        let color = if response.hovered() || response.dragged() {
            ui.visuals().widgets.hovered.bg_stroke.color
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        ui.painter()
            .vline(rect.center().x, rect.y_range(), Stroke::new(1.0_f32, color));
        let response = response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if response.dragged() {
            let width = width + response.drag_delta().x;
            ui.data_mut(|data| data.insert_temp(memory, width));
        }
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(Vec2::new(ui.available_width(), height));
                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 6,
                        top: 2,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(ui.available_width(), height - 2.0));
                        right(ui);
                    });
            },
        );
    });
}

/// `Ui::Breadcrumbs`.
pub(crate) fn breadcrumbs(
    ui: &mut egui::Ui,
    items: &[Crumb],
    action: &str,
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let last = items.len().saturating_sub(1);
        for (index, item) in items.iter().take(64).enumerate() {
            if index > 0 {
                ui.weak("›");
            }
            let text = if index == last {
                egui::RichText::new(&item.label).strong()
            } else {
                egui::RichText::new(&item.label)
            };
            if ui.add(egui::Button::new(text).frame(false)).clicked() {
                push(
                    events,
                    key,
                    action.to_owned(),
                    Value::String(item.id.clone()),
                );
            }
        }
    });
}

/// `Ui::Menu`: a drop-down button; optionally full width with a filter
/// field (Add Component).
#[allow(clippy::too_many_arguments)]
pub(crate) fn menu(
    ui: &mut egui::Ui,
    text: &str,
    items: &[MenuItem],
    search: bool,
    wide: bool,
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    if !search && !wide && text == "⋮" {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(22.0, 20.0), Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, 3.0, ui.visuals().widgets.hovered.bg_fill);
        }
        paint_dots(ui.painter(), rect.center(), ui.visuals().text_color());
        let popup = ui.id().with(("wasm_more", key.namespace.as_str()));
        if response.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup));
        }
        egui::popup_below_widget(
            ui,
            popup,
            &response,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(160.0);
                for item in items.iter().take(64) {
                    if ui.button(t(&item.label)).clicked() {
                        push(events, key, item.action.clone(), Value::Null);
                    }
                }
            },
        );
        return;
    }
    if !search && !wide {
        ui.menu_button(t(text), |ui| {
            for item in items.iter().take(64) {
                if ui.button(t(&item.label)).clicked() {
                    push(events, key, item.action.clone(), Value::Null);
                    ui.close_menu();
                }
            }
        });
        return;
    }
    let popup = ui.id().with(("wasm_menu", text));
    let button = if wide {
        let width = ui.available_width().clamp(120.0, 260.0);
        let response = ui
            .vertical_centered(|ui| ui.add_sized([width, 26.0], egui::Button::new(t(text))))
            .inner;
        response
    } else {
        ui.button(t(text))
    };
    let filter_id = popup.with("filter");
    if button.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(popup));
        ui.data_mut(|data| data.insert_temp(filter_id, String::new()));
    }
    egui::popup_below_widget(
        ui,
        popup,
        &button,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(button.rect.width().max(180.0));
            let mut filter = ui
                .data(|data| data.get_temp::<String>(filter_id))
                .unwrap_or_default();
            if search {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text(t("🔍 Поиск"))
                        .desired_width(f32::INFINITY),
                );
                if !edit.has_focus() && filter.is_empty() {
                    edit.request_focus();
                }
                ui.separator();
            }
            let needle = filter.trim().to_lowercase();
            let mut shown = 0;
            for item in items.iter().take(128) {
                if !needle.is_empty() && !crate::i18n::matches(&item.label, &needle) {
                    continue;
                }
                shown += 1;
                let pressed = ui
                    .add_sized(
                        [ui.available_width(), 22.0],
                        egui::Button::new(t(&item.label)).frame(false),
                    )
                    .clicked();
                let enter = shown == 1
                    && !needle.is_empty()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if pressed || enter {
                    push(events, key, item.action.clone(), Value::Null);
                    ui.memory_mut(|memory| memory.close_popup());
                }
            }
            if shown == 0 {
                ui.weak(if items.is_empty() {
                    t("Нечего добавить")
                } else {
                    t("Ничего не найдено")
                });
            }
            ui.data_mut(|data| data.insert_temp(filter_id, filter));
        },
    );
}

/// One choice of a component menu: an item of the panel's plugin or an
/// entry of another plugin.
enum Choice<'a> {
    Item(&'a MenuItem),
    Entry(&'a str, &'a axiom_wasm::MenuEntry),
}

/// A full-width row with an optional icon (the component's Inspector
/// icon), a label, an optional note and a "›" arrow.
fn menu_row(
    ui: &mut egui::Ui,
    icon: Option<&str>,
    label: &str,
    note: &str,
    arrow: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    let visuals = ui.visuals();
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 2.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let painter = ui.painter().with_clip_rect(rect);
    let mut x = rect.left() + 8.0;
    if let Some(icon) = icon {
        if !icon.is_empty() {
            paint_icon(
                &painter,
                Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0)),
                icon,
                visuals,
            );
        }
        // Rows without an icon keep the column so the labels line up.
        x += 22.0;
    }
    painter.text(
        Pos2::new(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        t(label),
        egui::FontId::proportional(13.0),
        visuals.text_color(),
    );
    let right = if arrow {
        painter.text(
            Pos2::new(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            "›",
            egui::FontId::proportional(15.0),
            visuals.weak_text_color(),
        );
        rect.right() - 22.0
    } else {
        rect.right() - 8.0
    };
    if !note.is_empty() {
        painter.text(
            Pos2::new(right, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            t(note),
            egui::FontId::proportional(11.5),
            // The weak color is lost on the highlight.
            if response.hovered() {
                visuals.text_color()
            } else {
                visuals.weak_text_color()
            },
        );
    }
    response
}

/// `Ui::Menu` with groups: Unity's Add Component. Pages of components by
/// category (all listed, also empty ones), a search over every component,
/// and components that other plugins add with `"Компонент/<group>"` menu
/// entries.
/// Height of the Add Component list: about 18 rows.
const COMPONENT_LIST_HEIGHT: f32 = 400.0;

pub(crate) fn component_menu(
    ui: &mut egui::Ui,
    text: &str,
    items: &[MenuItem],
    groups: &[String],
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    let popup = ui.id().with(("wasm_component_menu", text));
    let width = ui.available_width().clamp(120.0, 260.0);
    let button = ui
        .vertical_centered(|ui| ui.add_sized([width, 26.0], egui::Button::new(t(text))))
        .inner;
    let state_id = popup.with("state");
    if button.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(popup));
        ui.data_mut(|data| data.insert_temp(state_id, ComponentMenuState::default()));
    }
    if !ui.memory(|memory| memory.is_popup_open(popup)) {
        return;
    }
    let entries = crate::wasm_panels::component_entries();
    let mut rows: Vec<ComponentRow<'_>> = items
        .iter()
        .take(1200)
        .map(|item| ComponentRow {
            choice: Choice::Item(item),
            label: &item.label,
            group: &item.group,
            icon: &item.icon,
            section: &item.section,
            note: &item.note,
            order: item.order,
            hint: &item.hint,
            star: item.star.as_ref(),
            disabled: item.disabled,
        })
        .collect();
    rows.extend(
        entries
            .iter()
            .map(|(namespace, entry, group)| ComponentRow {
                choice: Choice::Entry(namespace.as_str(), entry),
                label: &entry.label,
                group,
                icon: entry.icon.as_deref().unwrap_or_default(),
                section: "",
                note: "",
                order: 0,
                hint: "",
                star: None,
                disabled: false,
            }),
    );
    // Pages list their sections in order, each sorted by name.
    rows.sort_by_key(|row| {
        (
            row.order,
            t(row.section).to_lowercase(),
            t(row.label).to_lowercase(),
        )
    });
    // Stars and options clicked: the menu stays open.
    let mut kept: Vec<(String, Value)> = Vec::new();
    let mut chosen: Option<(&Choice<'_>, Value)> = None;
    // Like Unity's popup: a fixed-height list (about 18 rows), opened on
    // the side of the button with more room so it is never squeezed.
    let screen = ui.ctx().screen_rect();
    let below = screen.bottom() - button.rect.bottom();
    let above = button.rect.top() - screen.top();
    let side = if below >= COMPONENT_LIST_HEIGHT + 90.0 || below >= above {
        egui::AboveOrBelow::Below
    } else {
        egui::AboveOrBelow::Above
    };
    let list_height = (below.max(above) - 90.0).clamp(140.0, COMPONENT_LIST_HEIGHT);
    egui::popup_above_or_below_widget(
        ui,
        popup,
        &button,
        side,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(button.rect.width().max(240.0));
            let mut state = ui
                .data(|data| data.get_temp::<ComponentMenuState>(state_id))
                .unwrap_or_default();
            // A name asked for by a prompt item (Unity's New Script page).
            if let Some(index) = state.prompt {
                let wanted = items.get(index);
                let Some(row) = rows.iter().find(|row| match (row.choice.item(), wanted) {
                    (Some(item), Some(wanted)) => std::ptr::eq(item, wanted),
                    _ => false,
                }) else {
                    state.prompt = None;
                    ui.data_mut(|data| data.insert_temp(state_id, state));
                    return;
                };
                ui.horizontal(|ui| {
                    if ui.small_button("‹").on_hover_text(t("Назад")).clicked() {
                        state.prompt = None;
                    }
                    ui.centered_and_justified(|ui| ui.strong(t(row.label).trim_end_matches('…')));
                });
                ui.add_space(4.0);
                ui.label(t("Имя"));
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut state.name)
                        .desired_width(f32::INFINITY)
                        .char_limit(64),
                );
                if !state.focused {
                    edit.request_focus();
                    state.focused = true;
                }
                ui.add_space(6.0);
                let name = state.name.trim().to_owned();
                let submit = ui
                    .add_enabled(
                        !name.is_empty(),
                        egui::Button::new(t("Создать и добавить"))
                            .min_size(Vec2::new(ui.available_width(), 24.0)),
                    )
                    .clicked()
                    || (edit.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        && !name.is_empty());
                if submit {
                    chosen = Some((&row.choice, Value::String(name)));
                }
                if state.prompt.is_some() {
                    ui.data_mut(|data| data.insert_temp(state_id, state));
                    return;
                }
            }
            // Header: the page title, with a way back to the categories.
            ui.horizontal(|ui| {
                if state.page.is_some() && ui.small_button("‹").on_hover_text(t("Назад")).clicked()
                {
                    state.page = None;
                }
                let title = state.page.as_deref().unwrap_or("Компонент");
                ui.centered_and_justified(|ui| ui.strong(t(title)));
            });
            let edit = ui.add(
                egui::TextEdit::singleline(&mut state.filter)
                    .hint_text(t("🔍 Поиск"))
                    .desired_width(f32::INFINITY),
            );
            if !edit.has_focus() && state.filter.is_empty() && state.page.is_none() {
                edit.request_focus();
            }
            ui.separator();
            let needle = state.filter.trim().to_lowercase();
            let mut open_prompt = None;
            egui::ScrollArea::vertical()
                .min_scrolled_height(list_height)
                .max_height(list_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if !needle.is_empty() {
                        let mut shown = 0;
                        // An item listed on two pages is found once.
                        let mut seen = std::collections::BTreeSet::new();
                        for row in &rows {
                            if !crate::i18n::matches(row.label, &needle) {
                                continue;
                            }
                            if let Some(item) = row.choice.item() {
                                if item.option || !seen.insert(item.action.as_str()) {
                                    continue;
                                }
                            }
                            shown += 1;
                            let enter = shown == 1
                                && !row.disabled
                                && ui.input(|input| input.key_pressed(egui::Key::Enter));
                            let note = if !row.hint.is_empty() {
                                row.hint
                            } else if row.section.is_empty() {
                                row.group
                            } else {
                                row.section
                            };
                            if component_row(ui, row, note, &mut kept).clicked() || enter {
                                match prompt_of(items, row) {
                                    Some(index) => open_prompt = Some(index),
                                    None => chosen = Some((&row.choice, Value::Null)),
                                }
                            }
                        }
                        if shown == 0 {
                            ui.weak(t("Ничего не найдено"));
                        }
                    } else if let Some(group) = &state.page {
                        let mut shown = 0;
                        let mut section = None;
                        for row in rows.iter().filter(|row| row.group == group) {
                            if !row.section.is_empty() && section != Some(row.section) {
                                ui.add_space(if shown == 0 { 0.0 } else { 4.0 });
                                ui.label(
                                    egui::RichText::new(t(row.section))
                                        .small()
                                        .color(ui.visuals().weak_text_color()),
                                );
                            }
                            section = Some(row.section);
                            shown += 1;
                            if component_row(ui, row, row.note, &mut kept).clicked() {
                                match prompt_of(items, row) {
                                    Some(index) => open_prompt = Some(index),
                                    None => chosen = Some((&row.choice, Value::Null)),
                                }
                            }
                        }
                        if shown == 0 {
                            ui.add_space(4.0);
                            ui.weak(t("Пока нет компонентов этой категории"));
                        }
                    } else {
                        for group in groups {
                            if menu_row(ui, None, group, "", true).clicked() {
                                state.page = Some(group.clone());
                            }
                        }
                        // Items outside the listed categories come last
                        // (Unity's New Script).
                        for row in rows
                            .iter()
                            .filter(|row| !groups.iter().any(|known| known == row.group))
                        {
                            if component_row(ui, row, row.note, &mut kept).clicked() {
                                match prompt_of(items, row) {
                                    Some(index) => open_prompt = Some(index),
                                    None => chosen = Some((&row.choice, Value::Null)),
                                }
                            }
                        }
                    }
                });
            if let Some(index) = open_prompt {
                state.name = items[index].prompt.clone().unwrap_or_default();
                state.prompt = Some(index);
                state.focused = false;
            }
            ui.data_mut(|data| data.insert_temp(state_id, state));
        },
    );
    for (action, value) in kept {
        push(events, key, action, value);
    }
    if let Some((choice, value)) = chosen {
        match choice {
            Choice::Item(item) if item.option => {
                push(events, key, item.action.clone(), value);
                return;
            }
            Choice::Item(item) => push(events, key, item.action.clone(), value),
            Choice::Entry(namespace, entry) => {
                crate::wasm_panels::run_component_entry(namespace, entry)
            }
        }
        ui.memory_mut(|memory| memory.close_popup());
    }
}

/// The Add Component popup's page, search text and open name prompt.
#[derive(Clone, Default)]
struct ComponentMenuState {
    filter: String,
    page: Option<String>,
    /// Index of the prompt item whose name is being entered.
    prompt: Option<usize>,
    name: String,
    focused: bool,
}

/// One component of the Add Component popup.
struct ComponentRow<'a> {
    choice: Choice<'a>,
    label: &'a str,
    group: &'a str,
    icon: &'a str,
    section: &'a str,
    note: &'a str,
    order: u32,
    hint: &'a str,
    star: Option<&'a (bool, String)>,
    disabled: bool,
}

impl Choice<'_> {
    fn item(&self) -> Option<&MenuItem> {
        match self {
            Choice::Item(item) => Some(item),
            Choice::Entry(..) => None,
        }
    }
}

/// The index of a prompt item (one that asks for a name first).
fn prompt_of(items: &[MenuItem], row: &ComponentRow<'_>) -> Option<usize> {
    match row.choice {
        Choice::Item(item) if item.prompt.is_some() => {
            items.iter().position(|known| std::ptr::eq(known, item))
        }
        _ => None,
    }
}

/// Width of the star at the right of a component row.
const STAR_WIDTH: f32 = 22.0;

/// A component row; a disabled one is dimmed and not clickable. Clicking
/// its star goes to `kept` and does not choose the row.
fn component_row(
    ui: &mut egui::Ui,
    row: &ComponentRow<'_>,
    note: &str,
    kept: &mut Vec<(String, Value)>,
) -> egui::Response {
    if row.disabled {
        let response = ui
            .add_enabled_ui(false, |ui| {
                menu_row(ui, Some(row.icon), row.label, note, false)
            })
            .inner;
        return response.on_disabled_hover_text(t(row.note));
    }
    let Some((lit, action)) = row.star else {
        return hinted(menu_row(ui, Some(row.icon), row.label, note, false), row);
    };
    // The star's column stays free of the note on every row that has one.
    let response = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let width = (ui.available_width() - STAR_WIDTH).max(40.0);
            let response = ui
                .allocate_ui(Vec2::new(width, 22.0), |ui| {
                    menu_row(ui, Some(row.icon), row.label, note, false)
                })
                .inner;
            let (rect, star) = ui.allocate_exact_size(Vec2::new(STAR_WIDTH, 22.0), Sense::click());
            let visuals = ui.visuals();
            // An unlit star shows on the row under the pointer only.
            if *lit || star.hovered() || response.hovered() {
                let color = if *lit {
                    Color32::from_rgb(232, 184, 72)
                } else if star.hovered() {
                    visuals.strong_text_color()
                } else {
                    visuals.weak_text_color()
                };
                paint_star(ui.painter(), rect.center(), 6.5, *lit, color);
            }
            if star
                .on_hover_text(if *lit {
                    t("Убрать из избранного")
                } else {
                    t("В избранное")
                })
                .clicked()
            {
                kept.push((action.clone(), Value::Bool(!lit)));
            }
            response
        })
        .inner;
    hinted(response, row)
}

fn hinted(response: egui::Response, row: &ComponentRow<'_>) -> egui::Response {
    if row.hint.is_empty() {
        response
    } else {
        response.on_hover_text(t(row.hint))
    }
}

/// A five-pointed star: filled, or its outline.
fn paint_star(painter: &egui::Painter, center: Pos2, radius: f32, filled: bool, color: Color32) {
    let point = |index: usize, radius: f32| {
        let angle = std::f32::consts::PI * (index as f32 / 5.0 - 0.5);
        center + Vec2::new(angle.cos(), angle.sin()) * radius
    };
    let outline: Vec<Pos2> = (0..10)
        .map(|index| {
            point(
                index,
                if index % 2 == 0 {
                    radius
                } else {
                    radius * 0.45
                },
            )
        })
        .collect();
    if filled {
        // A star is not convex: fill it as a fan of triangles.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(center, color);
        for point in &outline {
            mesh.colored_vertex(*point, color);
        }
        for index in 0..10u32 {
            mesh.add_triangle(0, 1 + index, 1 + (index + 1) % 10);
        }
        painter.add(mesh);
    }
    painter.add(egui::Shape::closed_line(
        outline,
        Stroke::new(1.0_f32, color),
    ));
}

// ----------------------------------------------------------- inspector

/// `Ui::Component`: header bar (fold arrow, icon, title, ⋮ menu) and the
/// body when open. The open state is remembered per plugin and `id`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn component(
    ui: &mut egui::Ui,
    key: &PanelKey,
    id: &str,
    title: &str,
    icon: &str,
    open_default: bool,
    menu: &[MenuItem],
    enabled: Option<&(bool, String)>,
    events: &mut Vec<Event>,
    body: impl FnOnce(&mut egui::Ui, &mut Vec<Event>),
) {
    let shown_title = t(title);
    let state = egui::Id::new(("wasm_component", &key.namespace, id));
    let mut open = ui
        .data(|data| data.get_temp::<bool>(state))
        .unwrap_or(open_default);
    let visuals = ui.visuals().clone();
    let width = ui.available_width().max(80.0);
    let (rect, header) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::click());
    let menu_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0, rect.center().y),
        Vec2::new(20.0, 20.0),
    );
    let menu_response =
        (!menu.is_empty()).then(|| ui.interact(menu_rect, state.with("menu"), Sense::click()));
    // Unity's enabled box, after the icon.
    let toggle_rect = Rect::from_center_size(
        Pos2::new(
            rect.left() + if icon.is_empty() { 28.0 } else { 50.0 },
            rect.center().y,
        ),
        Vec2::splat(14.0),
    );
    let toggle_response = enabled.map(|_| {
        ui.interact(
            toggle_rect.expand(2.0),
            state.with("enabled"),
            Sense::click(),
        )
    });
    if ui.is_rect_visible(rect) {
        let fill = if header.hovered() {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            visuals.widgets.inactive.weak_bg_fill
        };
        ui.painter().rect_filled(rect, 2.0, fill);
        ui.painter().hline(
            rect.x_range(),
            rect.top(),
            Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        );
        let c = Pos2::new(rect.left() + 9.0, rect.center().y);
        let arrow = if open {
            vec![
                Pos2::new(c.x - 4.0, c.y - 2.0),
                Pos2::new(c.x + 4.0, c.y - 2.0),
                Pos2::new(c.x, c.y + 3.0),
            ]
        } else {
            vec![
                Pos2::new(c.x - 2.0, c.y - 4.0),
                Pos2::new(c.x + 3.0, c.y),
                Pos2::new(c.x - 2.0, c.y + 4.0),
            ]
        };
        ui.painter().add(egui::Shape::convex_polygon(
            arrow,
            visuals.text_color(),
            Stroke::NONE,
        ));
        let mut x = rect.left() + 20.0;
        if !icon.is_empty() {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0)),
                icon,
                &visuals,
            );
            x += 22.0;
        }
        if let Some((on, _)) = enabled {
            let hovered = toggle_response
                .as_ref()
                .is_some_and(egui::Response::hovered);
            let box_visuals = if hovered {
                &visuals.widgets.hovered
            } else {
                &visuals.widgets.inactive
            };
            ui.painter()
                .rect_filled(toggle_rect, 2.0, box_visuals.bg_fill);
            ui.painter().rect_stroke(
                toggle_rect,
                2.0,
                Stroke::new(1.0_f32, visuals.text_color().gamma_multiply(0.55)),
                egui::StrokeKind::Inside,
            );
            if *on {
                let stroke = Stroke::new(1.8_f32, visuals.strong_text_color());
                let r = toggle_rect.shrink(3.0);
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left(), r.center().y),
                        Pos2::new(r.left() + r.width() * 0.4, r.bottom()),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + r.width() * 0.4, r.bottom()),
                        r.right_top(),
                    ],
                    stroke,
                );
            }
            x = toggle_rect.right() + 6.0;
        }
        let title_color = if enabled.is_some_and(|(on, _)| !on) {
            visuals.weak_text_color()
        } else {
            visuals.strong_text_color()
        };
        ui.painter()
            .with_clip_rect(
                rect.shrink2(Vec2::new(0.0, 0.0))
                    .with_max_x(menu_rect.left() - 2.0),
            )
            .text(
                Pos2::new(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &shown_title,
                egui::FontId::proportional(13.5),
                title_color,
            );
        if let Some(response) = &menu_response {
            if response.hovered() {
                ui.painter()
                    .rect_filled(menu_rect, 3.0, visuals.widgets.hovered.bg_fill);
            }
            paint_dots(ui.painter(), menu_rect.center(), visuals.text_color());
        }
    }
    if let Some(response) = &menu_response {
        let popup = state.with("popup");
        if response.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup));
        }
        egui::popup_below_widget(
            ui,
            popup,
            response,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(160.0);
                for item in menu.iter().take(64) {
                    if ui.button(t(&item.label)).clicked() {
                        push(events, key, item.action.clone(), Value::Null);
                    }
                }
            },
        );
    }
    let on_toggle = toggle_response
        .as_ref()
        .is_some_and(egui::Response::hovered);
    if let (Some(response), Some((on, action))) = (&toggle_response, enabled) {
        if response.clicked() {
            push(events, key, action.clone(), Value::Bool(!on));
        }
    }
    if header.clicked()
        && !on_toggle
        && !menu_response.as_ref().is_some_and(egui::Response::hovered)
    {
        open = !open;
        ui.data_mut(|data| data.insert_temp(state, open));
    }
    // Unity's name of a component shown under another one.
    if shown_title != title {
        header.on_hover_text(title);
    }
    if open {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 8,
                right: 4,
                top: 4,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                body(ui, events);
            });
    } else {
        ui.add_space(2.0);
    }
}

/// Three vertical dots (a "more" menu); the font has no ⋮.
pub(crate) fn paint_dots(painter: &egui::Painter, center: Pos2, color: Color32) {
    for offset in [-4.5, 0.0, 4.5] {
        painter.circle_filled(center + Vec2::new(0.0, offset), 1.6, color);
    }
}

/// Label column width of inspector rows.
fn label_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() * 0.42).clamp(70.0, 190.0)
}

/// Width of a widget that keeps its natural size in a property row.
fn fixed_width(child: &Ui) -> Option<f32> {
    match child {
        Ui::Icon { .. } => Some(22.0),
        Ui::Checkbox { .. } => Some(22.0),
        Ui::Menu { wide: false, .. } => Some(26.0),
        _ => None,
    }
}

/// Width of a checkbox at the end of a property's label column.
const LEADING: f32 = 26.0;

/// `Ui::Property`: label column (none when the text is empty), then the
/// value widgets: icons, checkboxes and small menus keep their size, the
/// others share the rest of the row. A leading checkbox of a labelled row
/// sits at the end of the label column (Unity's scale lock).
pub(crate) fn property(
    ui: &mut egui::Ui,
    text: String,
    children: &[Ui],
    mut field: impl FnMut(&mut egui::Ui, &Ui),
) {
    let label = if text.is_empty() {
        0.0
    } else {
        label_width(ui)
    };
    ui.horizontal(|ui| {
        // Narrow fields may be smaller than egui's default minimum.
        ui.spacing_mut().interact_size.x = 16.0;
        let leading = match children.first() {
            Some(checkbox @ Ui::Checkbox { .. }) if label > 40.0 => Some(checkbox),
            _ => None,
        };
        let children = if leading.is_some() {
            &children[1..]
        } else {
            children
        };
        if label > 0.0 {
            let text_width = if leading.is_some() {
                label - LEADING
            } else {
                label
            };
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(text_width, 20.0), Sense::hover());
            let font = egui::FontId::proportional(13.0);
            let full = ui
                .painter()
                .layout_no_wrap(text.clone(), font.clone(), Color32::WHITE)
                .size()
                .x;
            if full > text_width - 2.0 {
                response.on_hover_text(&text);
            }
            ui.painter().with_clip_rect(rect).text(
                Pos2::new(rect.left(), rect.center().y),
                egui::Align2::LEFT_CENTER,
                text,
                font,
                ui.visuals().text_color(),
            );
            if let Some(checkbox) = leading {
                // Takes the rest of the label column, like the gap it replaces.
                let width = LEADING - ui.spacing().item_spacing.x;
                ui.allocate_ui_with_layout(
                    Vec2::new(width, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(width);
                        field(ui, checkbox);
                    },
                );
            }
        }
        let children = &children[..children.len().min(16)];
        let spacing = ui.spacing().item_spacing.x;
        let fixed: f32 = children.iter().filter_map(fixed_width).sum();
        let flexible = children
            .iter()
            .filter(|child| fixed_width(child).is_none())
            .count();
        // Gaps between the children, and after the label column.
        let gaps = spacing * (children.len().saturating_sub(1) + usize::from(label > 0.0)) as f32;
        let each = if flexible == 0 {
            0.0
        } else {
            ((ui.available_width() - fixed - gaps) / flexible as f32).max(30.0)
        };
        for child in children {
            let width = fixed_width(child).unwrap_or(each);
            ui.allocate_ui_with_layout(
                Vec2::new(width, 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(width);
                    field(ui, child);
                },
            );
        }
    });
}

/// `Ui::Vector`: X/Y/Z(/W) fields with coloured axis labels.
/// A drag value that shows "—" while the selected objects differ.
/// Typed into a number field: a decimal comma or point (`1,7`, `,7`),
/// and arithmetic with + - * / and brackets (`1-0,5`, `2*(3+1)`), as in
/// Unity's fields.
pub(crate) fn parse_number(text: &str) -> Option<f64> {
    struct Parser<'a> {
        chars: std::iter::Peekable<std::str::Chars<'a>>,
        depth: u32,
    }
    impl Parser<'_> {
        fn skip(&mut self) {
            while self.chars.next_if(|c| c.is_whitespace()).is_some() {}
        }
        fn peek(&mut self) -> Option<char> {
            self.skip();
            self.chars.peek().copied()
        }
        fn expression(&mut self) -> Option<f64> {
            let mut value = self.term()?;
            while let Some(op @ ('+' | '-')) = self.peek() {
                self.chars.next();
                let right = self.term()?;
                value = if op == '+' {
                    value + right
                } else {
                    value - right
                };
            }
            Some(value)
        }
        fn term(&mut self) -> Option<f64> {
            let mut value = self.factor()?;
            while let Some(op @ ('*' | '/')) = self.peek() {
                self.chars.next();
                let right = self.factor()?;
                value = if op == '*' {
                    value * right
                } else {
                    value / right
                };
            }
            Some(value)
        }
        fn factor(&mut self) -> Option<f64> {
            match self.peek()? {
                '-' => {
                    self.chars.next();
                    Some(-self.factor()?)
                }
                '+' => {
                    self.chars.next();
                    self.factor()
                }
                '(' => {
                    self.depth += 1;
                    if self.depth > 32 {
                        return None;
                    }
                    self.chars.next();
                    let value = self.expression()?;
                    (self.peek()? == ')').then_some(())?;
                    self.chars.next();
                    self.depth -= 1;
                    Some(value)
                }
                _ => {
                    let mut number = String::new();
                    while let Some(c) = self
                        .chars
                        .next_if(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | 'e' | 'E'))
                    {
                        number.push(if c == ',' { '.' } else { c });
                    }
                    if number.starts_with('.') {
                        number.insert(0, '0');
                    }
                    number.parse().ok()
                }
            }
        }
    }
    if text.len() > 256 {
        return None;
    }
    let mut parser = Parser {
        chars: text.chars().peekable(),
        depth: 0,
    };
    let value = parser.expression()?;
    (parser.peek().is_none() && value.is_finite()).then_some(value)
}

pub(crate) fn mixed_drag(drag: egui::DragValue<'_>, mixed: bool) -> egui::DragValue<'_> {
    let drag = drag.custom_parser(parse_number);
    if mixed {
        drag.custom_formatter(|_, _| "—".to_owned())
    } else {
        drag
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn vector(
    ui: &mut egui::Ui,
    values: &[f64],
    mixed: &[bool],
    labels: &[String],
    speed: f64,
    action: &str,
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    if values.is_empty()
        || values.len() > 4
        || values.iter().any(|value| !value.is_finite())
        || !speed.is_finite()
    {
        ui.colored_label(ui.visuals().error_fg_color, "invalid vector");
        return;
    }
    const NAMES: [&str; 4] = ["X", "Y", "Z", "W"];
    let colors = [
        crate::gizmo::AXIS_COLORS[0],
        crate::gizmo::AXIS_COLORS[1],
        crate::gizmo::AXIS_COLORS[2],
        Color32::from_gray(170),
    ];
    let count = values.len() as f32;
    let spacing = 4.0;
    let width = ((ui.available_width() - spacing * (count - 1.0)) / count).max(28.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing;
        ui.spacing_mut().interact_size.x = 12.0;
        // Tight padding so "-12.50" fits a third of a narrow Inspector.
        ui.spacing_mut().button_padding.x = 1.0;
        for (axis, value) in values.iter().enumerate() {
            ui.allocate_ui_with_layout(
                Vec2::new(width, 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(11.0, 18.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 2.0, colors[axis].gamma_multiply(0.85));
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        labels.get(axis).map_or(NAMES[axis], |label| {
                            // One or two characters fit the box.
                            let end = label
                                .char_indices()
                                .nth(2)
                                .map_or(label.len(), |(index, _)| index);
                            &label[..end]
                        }),
                        egui::FontId::proportional(10.0),
                        Color32::BLACK,
                    );
                    let mut current = *value;
                    let response = ui.add_sized(
                        [(width - 13.0).max(14.0), 18.0],
                        mixed_drag(
                            egui::DragValue::new(&mut current)
                                .speed(speed)
                                .max_decimals(3),
                            mixed.get(axis).copied().unwrap_or(false),
                        ),
                    );
                    if response.changed() {
                        push(
                            events,
                            key,
                            action.to_owned(),
                            serde_json::json!({"axis": axis, "value": current}),
                        );
                    }
                },
            );
        }
    });
}

/// `Ui::Icon`.
pub(crate) fn icon(ui: &mut egui::Ui, kind: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    paint_icon(ui.painter(), rect, kind, ui.visuals());
}

// --------------------------------------------------------------- trees

fn tree_send(events: &mut Vec<Event>, key: &PanelKey, tree: &str, action: TreeAction) {
    let (name, value) = action.to_event(tree);
    push(events, key, name, value);
}

/// A click that changes what is selected. Rows of scene objects
/// ([`Tree::objects`]) are selected with the project's own commands.
fn tree_select(events: &mut Vec<Event>, key: &PanelKey, tree: &Tree, action: TreeAction) {
    if !tree.objects {
        return tree_send(events, key, &tree.id, action);
    }
    let number = |id: &str| id.parse::<u32>().ok();
    let (command, input) = match &action {
        TreeAction::Extend { id, range: true } => {
            // Shift+click: the rows from the primary object to this one.
            let place = |id: &str| tree.rows.iter().position(|row| row.id == id);
            let anchor = tree.selected.as_deref().unwrap_or(id);
            let (Some(from), Some(to)) = (place(anchor).or(place(id)), place(id)) else {
                return;
            };
            let rows = &tree.rows[from.min(to)..=from.max(to)];
            let mut ids: Vec<u32> = rows.iter().filter_map(|row| number(&row.id)).collect();
            if from > to {
                ids.reverse();
            }
            ("select_many", serde_json::json!({ "ids": ids }))
        }
        TreeAction::Extend { id, range: false } => (
            "select",
            serde_json::json!({"id": number(id), "mode": "toggle"}),
        ),
        TreeAction::Select(id) => (
            "select",
            serde_json::json!({"id": id.as_deref().and_then(number)}),
        ),
        _ => return tree_send(events, key, &tree.id, action),
    };
    let project = PanelKey {
        namespace: crate::wasm_panels::PROJECT_COMMANDS.into(),
        id: String::new(),
    };
    push(events, &project, command.into(), input);
}

fn tree_drop(
    events: &mut Vec<Event>,
    key: &PanelKey,
    tree: &Tree,
    payload: &ItemDrag,
    target: Option<&str>,
) {
    match accept(payload, key, &tree.id, &tree.accept) {
        Some(Dropped::Move(id)) if target != Some(id.as_str()) => tree_send(
            events,
            key,
            &tree.id,
            TreeAction::Move {
                id,
                parent: target.map(str::to_owned),
            },
        ),
        Some(Dropped::Drop { source, item }) => tree_send(
            events,
            key,
            &tree.id,
            TreeAction::Drop {
                id: target.map(str::to_owned),
                source,
                item,
            },
        ),
        _ => {}
    }
}

/// Unity's prefab-instance blue.
const ACCENT: Color32 = Color32::from_rgb(110, 168, 250);

/// Inline rename state of one tree: (row, edited text, focused yet).
#[derive(Clone, Default)]
struct TreeRename(Option<(String, String, bool)>);

/// The empty-area entries of a tree's context menu.
fn area_menu(ui: &mut egui::Ui, tree: &Tree, key: &PanelKey, events: &mut Vec<Event>) {
    for item in tree.menu.iter().filter(|item| !item.item_only) {
        if ui.button(t(&item.label)).clicked() {
            tree_send(
                events,
                key,
                &tree.id,
                TreeAction::Menu {
                    action: item.action.clone(),
                    id: None,
                },
            );
            ui.close_menu();
        }
    }
}

/// The search field above a tree (`Tree::filter`).
fn tree_filter(
    ui: &mut egui::Ui,
    tree: &Tree,
    text: &str,
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    ui.horizontal(|ui| {
        if tree.menu.iter().any(|item| !item.item_only) {
            ui.menu_button(" + ", |ui| area_menu(ui, tree, key, events))
                .response
                .on_hover_text(t("Создать"));
        }
        let id = ui.id().with(("wasm_tree_filter", &tree.id));
        let mut edited = ui
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| text.to_owned());
        let clear = !edited.is_empty();
        let button = 20.0 + ui.spacing().item_spacing.x;
        let width = ui.available_width() - if clear { button + 4.0 } else { 4.0 };
        let response = ui.add(
            egui::TextEdit::singleline(&mut edited)
                .hint_text(t("🔍 Поиск"))
                .desired_width(width.max(60.0)),
        );
        let mut changed = response.changed();
        if clear
            && ui
                .add_sized([20.0, 18.0], egui::Button::new("×"))
                .on_hover_text(t("Очистить"))
                .clicked()
        {
            edited.clear();
            changed = true;
        }
        if changed {
            tree_send(events, key, &tree.id, TreeAction::Filter(edited.clone()));
        }
        if response.has_focus() || changed {
            ui.data_mut(|data| data.insert_temp(id, edited));
        } else {
            ui.data_mut(|data| data.remove::<String>(id));
        }
    });
    ui.add_space(2.0);
}

/// The scene row above a tree (`Tree::header`): bold, with an icon and a ⋮
/// menu; the root drop zone, labelled with `root` while an item is dragged.
fn tree_header(
    ui: &mut egui::Ui,
    tree: &Tree,
    header: &str,
    key: &PanelKey,
    events: &mut Vec<Event>,
) {
    let visuals = ui.visuals().clone();
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(80.0), 22.0),
        Sense::click(),
    );
    let dragging = egui::DragAndDrop::payload::<ItemDrag>(ui.ctx())
        .is_some_and(|payload| accept(&payload, key, &tree.id, &tree.accept).is_some());
    let hovered_drop = tree.root.is_some()
        && response
            .dnd_hover_payload::<ItemDrag>()
            .is_some_and(|payload| accept(&payload, key, &tree.id, &tree.accept).is_some());
    let fill = if hovered_drop {
        visuals.selection.bg_fill.gamma_multiply(0.6)
    } else {
        visuals.faint_bg_color
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    if dragging && tree.root.is_some() {
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            2.0,
            Stroke::new(1.0_f32, visuals.selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }
    let icon = if tree.header_icon.is_empty() {
        "scene"
    } else {
        tree.header_icon.as_str()
    };
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.left() + 12.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        icon,
        &visuals,
    );
    let menu_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 11.0, rect.center().y),
        Vec2::new(18.0, 20.0),
    );
    let painter = ui.painter().with_clip_rect(rect);
    if let (true, Some(root)) = (dragging, &tree.root) {
        // The «universal button»: drop here to move to the scene root.
        painter.text(
            Pos2::new(rect.left() + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            t(root),
            egui::FontId::proportional(12.5),
            visuals.selection.stroke.color,
        );
    } else {
        painter.text(
            Pos2::new(rect.left() + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            header,
            egui::FontId::proportional(13.5),
            visuals.strong_text_color(),
        );
    }
    let drop_hint = dragging && tree.root.is_some();
    if !drop_hint && tree.menu.iter().any(|item| !item.item_only) {
        let menu = ui.interact(
            menu_rect,
            ui.id().with(("wasm_tree_header_menu", &tree.id)),
            Sense::click(),
        );
        let color = if menu.hovered() {
            visuals.strong_text_color()
        } else {
            visuals.weak_text_color()
        };
        // ⋮ (the glyph is missing from the default fonts).
        for dy in [-4.5, 0.0, 4.5] {
            painter.circle_filled(menu_rect.center() + Vec2::new(0.0, dy), 1.6, color);
        }
        let popup = ui.id().with(("wasm_tree_header_popup", &tree.id));
        if menu.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup));
        }
        egui::popup_below_widget(
            ui,
            popup,
            &menu,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(160.0);
                area_menu(ui, tree, key, events);
            },
        );
        response.context_menu(|ui| area_menu(ui, tree, key, events));
    }
    if let (Some(_), Some(payload)) = (&tree.root, response.dnd_release_payload::<ItemDrag>()) {
        tree_drop(events, key, tree, &payload, None);
    }
    if tree.root.is_some() {
        response.on_hover_text(t(
            "Перетащите объект сюда, чтобы отцепить его в корень сцены",
        ));
    }
}

/// `Ui::Tree`: rows with expand arrows, icons, selection, drag and drop,
/// a context menu, the Delete key, and optionally a scene header, a
/// search field and inline rename (F2).
pub(crate) fn tree(ui: &mut egui::Ui, tree: &Tree, key: &PanelKey, events: &mut Vec<Event>) {
    // Registered first so that the widgets drawn over it get the clicks.
    // Below what stands over the tree, like the bar of an open prefab.
    let below = ui.max_rect().with_min_y(ui.cursor().min.y);
    let background = ui.interact(
        below,
        ui.id().with(("wasm_tree_background", &tree.id)),
        Sense::click(),
    );
    if let Some(text) = &tree.filter {
        tree_filter(ui, tree, text, key, events);
    }
    match (&tree.header, &tree.root) {
        (Some(header), _) => tree_header(ui, tree, header, key, events),
        (None, Some(root)) => {
            let (_, dropped) = ui.dnd_drop_zone::<ItemDrag, _>(
                egui::Frame::group(ui.style()).inner_margin(egui::Margin::same(3)),
                |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(t(root));
                },
            );
            if let Some(payload) = dropped {
                tree_drop(events, key, tree, &payload, None);
            }
        }
        (None, None) => {}
    }
    let rename_id = ui.id().with(("wasm_tree_rename", &tree.id));
    let mut rename = ui
        .data(|data| data.get_temp::<TreeRename>(rename_id))
        .unwrap_or_default();
    if tree.header.is_some() || tree.filter.is_some() {
        // The search field and the scene row stay on top; the rows scroll.
        egui::ScrollArea::vertical()
            .id_salt(("wasm_tree_rows", &tree.id))
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| tree_rows(ui, tree, key, events, &mut rename));
    } else {
        tree_rows(ui, tree, key, events, &mut rename);
    }
    // A renamed row that scrolled away or vanished stops editing.
    if rename
        .0
        .as_ref()
        .is_some_and(|(id, ..)| !tree.rows.iter().any(|row| row.id == *id))
    {
        rename.0 = None;
    }
    ui.data_mut(|data| data.insert_temp(rename_id, rename));
    if tree.menu.iter().any(|item| !item.item_only) {
        background.context_menu(|ui| area_menu(ui, tree, key, events));
    }
    paint_drag_preview(ui.ctx());
}

/// Height of a tree row (Hierarchy, Project).
const TREE_ROW_HEIGHT: f32 = 18.0;

fn tree_row_id(ui: &egui::Ui, tree: &Tree, row: &axiom_plugin_sdk::ui::TreeRow) -> egui::Id {
    ui.id().with(("wasm_tree_row", &tree.id, &row.id))
}

/// The rows of a tree (see [`tree`]).
fn tree_rows(
    ui: &mut egui::Ui,
    tree: &Tree,
    key: &PanelKey,
    events: &mut Vec<Event>,
    rename: &mut TreeRename,
) {
    if tree.rows.is_empty() && !tree.empty.is_empty() {
        ui.add_space(4.0);
        ui.weak(t(&tree.empty));
    }
    let visuals = ui.visuals().clone();
    // Compact rows like Unity's Hierarchy: 18 px, no gap between them.
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    // The whole height at once; only the rows in sight are drawn.
    let count = if tree.scene.is_some() {
        tree.rows.len()
    } else {
        tree.rows.len().min(MAX_ITEMS)
    };
    let width = ui.available_width().max(80.0);
    let (area, _) = ui.allocate_exact_size(
        Vec2::new(width, TREE_ROW_HEIGHT * count as f32),
        Sense::hover(),
    );
    let clip = ui.clip_rect();
    let seen = |y: f32| ((y - area.top()) / TREE_ROW_HEIGHT).clamp(0.0, count as f32);
    let first = seen(clip.top()).floor() as usize;
    let last = (seen(clip.bottom()).ceil() as usize).max(first);
    // A focused row out of sight keeps the focus (Delete, F2): egui takes
    // it from widgets that are not there.
    if let Some(focused) = ui.memory(|memory| memory.focused()) {
        let hidden = tree.rows[..count].iter().enumerate().find(|(index, row)| {
            !(first..last).contains(index)
                && tree.selected.as_deref() == Some(row.id.as_str())
                && tree_row_id(ui, tree, row) == focused
        });
        if let Some((index, _)) = hidden {
            let at = area.min + Vec2::new(0.0, index as f32 * TREE_ROW_HEIGHT);
            let rect = Rect::from_min_size(at, Vec2::new(width, TREE_ROW_HEIGHT));
            ui.interact(rect, focused, Sense::click_and_drag());
        }
    }
    for (index, row) in tree.rows[..count].iter().enumerate().take(last).skip(first) {
        let selected =
            tree.selected.as_deref() == Some(row.id.as_str()) || tree.selection.contains(&row.id);
        let rect = Rect::from_min_size(
            area.min + Vec2::new(0.0, index as f32 * TREE_ROW_HEIGHT),
            Vec2::new(width, TREE_ROW_HEIGHT),
        );
        let row_id = tree_row_id(ui, tree, row);
        let response = ui.interact(rect, row_id, Sense::click_and_drag());
        let hovered_drop = response
            .dnd_hover_payload::<ItemDrag>()
            .is_some_and(|payload| accept(&payload, key, &tree.id, &tree.accept).is_some());
        let fill = if selected {
            visuals.selection.bg_fill
        } else if hovered_drop || response.hovered() {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        if tree.folders {
            file_drops::offer(ui, rect, || Place::Folder(row.id.clone()));
        }
        if hovered_drop {
            ui.painter().rect_stroke(
                rect,
                0.0,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let mut x = rect.left() + 4.0 + row.depth.min(64) as f32 * 14.0;
        if row.expandable {
            let arrow =
                Rect::from_center_size(Pos2::new(x + 7.0, rect.center().y), Vec2::splat(14.0));
            let arrow_response = ui.interact(arrow, row_id.with("arrow"), Sense::click());
            let color = if arrow_response.hovered() {
                visuals.strong_text_color()
            } else {
                visuals.weak_text_color()
            };
            let c = arrow.center();
            let points = if row.expanded {
                vec![
                    Pos2::new(c.x - 4.0, c.y - 2.0),
                    Pos2::new(c.x + 4.0, c.y - 2.0),
                    Pos2::new(c.x, c.y + 3.0),
                ]
            } else {
                vec![
                    Pos2::new(c.x - 2.0, c.y - 4.0),
                    Pos2::new(c.x + 3.0, c.y),
                    Pos2::new(c.x - 2.0, c.y + 4.0),
                ]
            };
            ui.painter()
                .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
            if arrow_response.clicked() {
                tree_send(events, key, &tree.id, TreeAction::Toggle(row.id.clone()));
            }
        }
        x += 16.0;
        if !row.icon.is_empty() {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(14.0)),
                &row.icon,
                &visuals,
            );
            x += 20.0;
        }
        let text_color = if selected {
            visuals.selection.stroke.color
        } else if row.dim && row.accent {
            ACCENT.gamma_multiply(0.55)
        } else if row.dim {
            visuals.weak_text_color()
        } else if row.accent {
            ACCENT
        } else {
            visuals.text_color()
        };
        let editing = rename.0.as_ref().is_some_and(|(id, ..)| *id == row.id);
        if editing {
            if let Some((_, text, focused)) = &mut rename.0 {
                let field = Rect::from_min_max(
                    Pos2::new(x - 2.0, rect.top() + 1.0),
                    Pos2::new(rect.right() - 2.0, rect.bottom() - 1.0),
                );
                let edit = ui.put(
                    field,
                    egui::TextEdit::singleline(text).margin(egui::Margin::symmetric(2, 0)),
                );
                if !*focused {
                    edit.request_focus();
                    *focused = true;
                } else if edit.lost_focus() {
                    let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
                    let name = text.trim().to_owned();
                    if !cancelled && !name.is_empty() && name != row.label {
                        tree_send(
                            events,
                            key,
                            &tree.id,
                            TreeAction::Rename {
                                id: row.id.clone(),
                                name,
                            },
                        );
                    }
                    rename.0 = None;
                }
            }
        } else {
            ui.painter().with_clip_rect(rect).text(
                Pos2::new(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &row.label,
                egui::FontId::proportional(13.0),
                text_color,
            );
        }
        if response.clicked() {
            // Focus the row's own (focusable) widget: egui drops focus from
            // ids that no widget registers, so Delete would never arrive.
            response.request_focus();
            let modifiers = ui.input(|input| input.modifiers);
            let multi = !tree.selection.is_empty();
            let action = if multi && modifiers.command {
                TreeAction::Extend {
                    id: row.id.clone(),
                    range: false,
                }
            } else if multi && modifiers.shift {
                TreeAction::Extend {
                    id: row.id.clone(),
                    range: true,
                }
            } else {
                TreeAction::Select(Some(row.id.clone()))
            };
            tree_select(events, key, tree, action);
        }
        if response.double_clicked() && tree.opens {
            tree_send(events, key, &tree.id, TreeAction::Open(row.id.clone()));
        } else if response.double_clicked() && row.expandable {
            tree_send(events, key, &tree.id, TreeAction::Toggle(row.id.clone()));
        }
        if row.draggable && !editing {
            response.dnd_set_drag_payload(ItemDrag {
                namespace: key.namespace.clone(),
                source: tree.id.clone(),
                id: row.id.clone(),
                label: row.label.clone(),
                icon: row.icon.clone(),
                asset: None,
            });
        }
        if let Some(payload) = response.dnd_release_payload::<ItemDrag>() {
            tree_drop(events, key, tree, &payload, Some(&row.id));
        }
        // The Hierarchy also lists object entries of other plugins (Edit
        // tools); right-clicking an unselected row selects it first.
        let hierarchy = key.namespace == crate::wasm_panels::HIERARCHY_TOOL;
        if hierarchy && response.secondary_clicked() && !selected {
            tree_select(events, key, tree, TreeAction::Select(Some(row.id.clone())));
        }
        if !tree.menu.is_empty() || hierarchy || tree.rename {
            response.context_menu(|ui| {
                if tree.rename
                    && ui
                        .add(egui::Button::new(t("Переименовать")).shortcut_text("F2"))
                        .clicked()
                {
                    rename.0 = Some((row.id.clone(), row.label.clone(), false));
                    ui.close_menu();
                }
                for item in &tree.menu {
                    if ui.button(t(&item.label)).clicked() {
                        tree_send(
                            events,
                            key,
                            &tree.id,
                            TreeAction::Menu {
                                action: item.action.clone(),
                                id: Some(row.id.clone()),
                            },
                        );
                        ui.close_menu();
                    }
                }
                if hierarchy {
                    let entries = crate::wasm_panels::plugin_context_entries();
                    if !entries.is_empty() {
                        ui.separator();
                        crate::wasm_panels::menu_buttons(ui, &entries);
                    }
                }
            });
        }
        let focused = selected && ui.memory(|memory| memory.has_focus(response.id));
        if focused && ui.input(|input| input.key_pressed(egui::Key::Delete)) {
            tree_send(events, key, &tree.id, TreeAction::Delete(row.id.clone()));
        }
        if focused && tree.rename && ui.input(|input| input.key_pressed(egui::Key::F2)) {
            rename.0 = Some((row.id.clone(), row.label.clone(), false));
        }
    }
    ui.spacing_mut().item_spacing.y = spacing;
}

// -------------------------------------------------------------- assets

/// Inline rename and plugin rename requests of one asset browser.
#[derive(Clone, Default)]
struct AssetsState {
    /// (item, edited text, whether the editor got focus yet)
    editing: Option<(String, String, bool)>,
    /// The plugin's last `renaming` request that was started.
    started: Option<String>,
}

fn assets_send(events: &mut Vec<Event>, key: &PanelKey, assets: &str, action: AssetsAction) {
    let (name, value) = action.to_event(assets);
    push(events, key, name, value);
}

struct ItemResponse {
    response: egui::Response,
    /// Rect of the label, where the inline rename editor goes.
    label: Rect,
}

fn tile(
    ui: &mut egui::Ui,
    item: &AssetItem,
    size: f32,
    selected: bool,
    drop_hover: bool,
) -> ItemResponse {
    let label_height = 30.0;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(size + 12.0, size + label_height + 8.0),
        Sense::click_and_drag(),
    );
    let icon = Rect::from_min_size(rect.min + Vec2::new(6.0, 4.0), Vec2::splat(size));
    let label = Rect::from_min_max(
        Pos2::new(rect.left() + 1.0, icon.bottom() + 2.0),
        Pos2::new(rect.right() - 1.0, rect.bottom() - 2.0),
    );
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        if response.hovered() || drop_hover {
            ui.painter()
                .rect_filled(rect, 4.0, visuals.widgets.hovered.weak_bg_fill);
        }
        if drop_hover {
            ui.painter().rect_stroke(
                rect,
                4.0,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        if selected {
            ui.painter().rect_filled(
                icon.expand(3.0),
                4.0,
                visuals.selection.bg_fill.gamma_multiply(0.45),
            );
        }
        let texture = item
            .preview
            .as_deref()
            .and_then(|path| preview(ui.ctx(), path));
        match texture {
            Some(texture) => paint_texture(ui.painter(), icon.shrink(size * 0.06), &texture),
            None => paint_icon(ui.painter(), icon, &item.icon, visuals),
        }
        let font = egui::FontId::proportional(12.0);
        let color = if selected {
            visuals.selection.stroke.color
        } else {
            visuals.text_color()
        };
        let mut job = egui::text::LayoutJob::simple(item_label(item), font, color, label.width());
        job.wrap.max_rows = 2;
        // File names may be one long word; names of kinds break at spaces.
        job.wrap.break_anywhere = item.draggable;
        job.halign = egui::Align::Center;
        let galley = ui.painter().layout_job(job);
        let text_rect = Rect::from_center_size(
            Pos2::new(label.center().x, label.top() + galley.size().y / 2.0 + 1.0),
            galley.size() + Vec2::new(8.0, 2.0),
        );
        if selected {
            ui.painter()
                .rect_filled(text_rect, 3.0, visuals.selection.bg_fill);
        }
        ui.painter().galley(
            Pos2::new(label.center().x, text_rect.top() + 1.0),
            galley,
            color,
        );
    }
    ItemResponse { response, label }
}

fn list_row(ui: &mut egui::Ui, item: &AssetItem, selected: bool, drop_hover: bool) -> ItemResponse {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(120.0), 22.0),
        Sense::click_and_drag(),
    );
    let label = Rect::from_min_max(
        Pos2::new(rect.left() + 26.0, rect.top()),
        Pos2::new(rect.left() + (rect.width() * 0.6).max(140.0), rect.bottom()),
    );
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let fill = if selected {
            visuals.selection.bg_fill
        } else if response.hovered() || drop_hover {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 3.0, fill);
        if drop_hover {
            ui.painter().rect_stroke(
                rect,
                3.0,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let icon = Rect::from_center_size(
            Pos2::new(rect.left() + 12.0, rect.center().y),
            Vec2::splat(18.0),
        );
        match item
            .preview
            .as_deref()
            .and_then(|path| preview(ui.ctx(), path))
        {
            Some(texture) => paint_texture(ui.painter(), icon, &texture),
            None => paint_icon(ui.painter(), icon, &item.icon, visuals),
        }
        let color = if selected {
            visuals.selection.stroke.color
        } else {
            visuals.text_color()
        };
        let painter = ui.painter().with_clip_rect(rect);
        // Detail on the right; the label gets the rest and ends with "…".
        let detail = (!item.detail.is_empty()).then(|| {
            painter.layout_no_wrap(
                t(&item.detail),
                egui::FontId::proportional(12.0),
                if selected {
                    color.gamma_multiply(0.75)
                } else {
                    visuals.weak_text_color()
                },
            )
        });
        let detail_width = detail.as_ref().map_or(0.0, |galley| galley.size().x + 20.0);
        let mut job = egui::text::LayoutJob::single_section(
            item_label(item),
            egui::TextFormat::simple(egui::FontId::proportional(13.0), color),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            (rect.right() - label.left() - detail_width).max(24.0),
        );
        let galley = painter.layout_job(job);
        painter.galley(
            Pos2::new(label.left(), rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
        if let Some(galley) = detail {
            painter.galley(
                Pos2::new(
                    rect.right() - 8.0 - galley.size().x,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                color,
            );
        }
    }
    ItemResponse { response, label }
}

/// The inline rename editor; returns the finished edit.
fn rename_editor(
    ui: &mut egui::Ui,
    rect: Rect,
    id: egui::Id,
    state: &mut (String, String, bool),
) -> Option<bool> {
    let edit_id = id.with(("rename", &state.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(rect.min, Vec2::new(rect.width(), 20.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let output = egui::TextEdit::singleline(&mut state.1)
        .id(edit_id)
        .desired_width(rect.width())
        .font(egui::FontId::proportional(12.0))
        .show(&mut child);
    if !state.2 {
        state.2 = true;
        output.response.request_focus();
        let mut text_state = output.state.clone();
        text_state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(state.1.chars().count()),
            )));
        text_state.store(ui.ctx(), edit_id);
        return None;
    }
    if output.response.lost_focus() {
        let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
        return Some(!cancelled);
    }
    None
}

/// The name under an item: of a file as it is, of a kind of object (Add
/// Object's cards, which stand for no file) in the editor's language.
fn item_label(item: &AssetItem) -> String {
    if item.asset.is_none() && !item.folder && !item.draggable {
        t(&item.label)
    } else {
        item.label.clone()
    }
}

/// `Ui::Assets`: the asset browser.
pub(crate) fn assets(ui: &mut egui::Ui, assets: &Assets, key: &PanelKey, events: &mut Vec<Event>) {
    let id = ui.id().with(("wasm_assets", &assets.id));
    let mut state = ui
        .data(|data| data.get_temp::<AssetsState>(id))
        .unwrap_or_default();
    match &assets.renaming {
        Some(target) if state.started.as_ref() != Some(target) => {
            state.started = Some(target.clone());
            if let Some(item) = assets.items.iter().find(|item| &item.id == target) {
                state.editing = Some((item.id.clone(), item.label.clone(), false));
            }
        }
        None => state.started = None,
        _ => {}
    }
    let items = &assets.items[..assets.items.len().min(MAX_ITEMS)];
    let footer = if assets.footer.is_empty() { 0.0 } else { 22.0 };
    let height = (ui.available_height() - footer).max(60.0);
    // The grid takes keyboard focus under this id; egui drops focus from
    // ids that no widget uses in a frame, so register an empty one.
    ui.interact(
        egui::Rect::from_min_size(ui.max_rect().min, Vec2::ZERO),
        id,
        Sense::focusable_noninteractive(),
    );
    let focused = ui.memory(|memory| memory.has_focus(id));
    let mut clicked_any = false;
    egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .max_height(height)
        .auto_shrink([false, false])
        .drag_to_scroll(false)
        .show(ui, |ui| {
            ui.set_min_height(height);
            let background = ui.interact(ui.max_rect(), id.with("background"), Sense::click());
            let area = ui.max_rect().intersect(ui.clip_rect());
            if let Some(folder) = &assets.folder {
                file_drops::offer(ui, area, || Place::Folder(folder.clone()));
            }
            if items.is_empty() && !assets.empty.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| ui.weak(t(&assets.empty)));
            }
            let size = assets.size.clamp(32.0, 192.0);
            let cell = size + 12.0 + ui.spacing().item_spacing.x;
            let columns = match assets.view {
                AssetView::Grid => ((ui.available_width() + ui.spacing().item_spacing.x) / cell)
                    .floor()
                    .max(1.0) as usize,
                AssetView::List => 1,
            };
            let mut index = 0;
            while index < items.len() {
                let row = &items[index..(index + columns).min(items.len())];
                let mut draw = |ui: &mut egui::Ui| {
                    for item in row {
                        let selected = assets.selected.as_deref() == Some(item.id.as_str());
                        let payload = egui::DragAndDrop::payload::<ItemDrag>(ui.ctx());
                        let accepted = item.folder
                            && payload.as_deref().is_some_and(|payload| {
                                payload.id != item.id
                                    && accept(payload, key, &assets.id, &assets.accept).is_some()
                            });
                        let mut shown = match assets.view {
                            AssetView::Grid => tile(ui, item, size, selected, false),
                            AssetView::List => list_row(ui, item, selected, false),
                        };
                        let drop_hover = accepted && shown.response.contains_pointer();
                        if drop_hover {
                            ui.painter().rect_stroke(
                                shown.response.rect,
                                4.0,
                                ui.visuals().selection.stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                        if item.folder && assets.folder.is_some() {
                            let place = || Place::Folder(item.id.clone());
                            file_drops::offer(ui, shown.response.rect, place);
                        }
                        let response = &mut shown.response;
                        if response.clicked() || response.secondary_clicked() {
                            clicked_any = true;
                            ui.memory_mut(|memory| memory.request_focus(id));
                            if !selected {
                                assets_send(
                                    events,
                                    key,
                                    &assets.id,
                                    AssetsAction::Select(Some(item.id.clone())),
                                );
                            }
                        }
                        if response.double_clicked() {
                            assets_send(
                                events,
                                key,
                                &assets.id,
                                AssetsAction::Open(item.id.clone()),
                            );
                        }
                        if item.draggable {
                            response.dnd_set_drag_payload(ItemDrag {
                                namespace: key.namespace.clone(),
                                source: assets.id.clone(),
                                id: item.id.clone(),
                                label: item.label.clone(),
                                icon: item.icon.clone(),
                                asset: item.asset.clone(),
                            });
                        }
                        if item.folder {
                            if let Some(payload) = response.dnd_release_payload::<ItemDrag>() {
                                match accept(&payload, key, &assets.id, &assets.accept) {
                                    Some(Dropped::Move(moved)) if moved != item.id => assets_send(
                                        events,
                                        key,
                                        &assets.id,
                                        AssetsAction::Move {
                                            id: moved,
                                            to: item.id.clone(),
                                        },
                                    ),
                                    Some(Dropped::Drop {
                                        source,
                                        item: dropped,
                                    }) => assets_send(
                                        events,
                                        key,
                                        &assets.id,
                                        AssetsAction::Drop {
                                            to: item.id.clone(),
                                            source,
                                            item: dropped,
                                        },
                                    ),
                                    _ => {}
                                }
                            }
                        }
                        if !item.detail.is_empty() && assets.view == AssetView::Grid {
                            *response = response.clone().on_hover_text(format!(
                                "{}\n{}",
                                item_label(item),
                                t(&item.detail)
                            ));
                        }
                        if !assets.menu.is_empty() {
                            response.context_menu(|ui| {
                                for entry in &assets.menu {
                                    if ui.button(t(&entry.label)).clicked() {
                                        assets_send(
                                            events,
                                            key,
                                            &assets.id,
                                            AssetsAction::Menu {
                                                action: entry.action.clone(),
                                                id: Some(item.id.clone()),
                                            },
                                        );
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                let (label, text) = match &item.asset {
                                    Some(path) => ("Копировать путь", path.clone()),
                                    None => ("Копировать текст", item.label.clone()),
                                };
                                if ui.button(t(label)).clicked() {
                                    ui.ctx().copy_text(text);
                                    ui.close_menu();
                                }
                            });
                        }
                        if let Some(editing) = state
                            .editing
                            .as_mut()
                            .filter(|(target, _, _)| target == &item.id)
                        {
                            if let Some(commit) = rename_editor(ui, shown.label, id, editing) {
                                let (target, name, _) = editing.clone();
                                let action = if commit
                                    && name.trim() != item.label
                                    && !name.trim().is_empty()
                                {
                                    AssetsAction::Rename {
                                        id: target,
                                        name: name.trim().to_owned(),
                                    }
                                } else {
                                    AssetsAction::RenameCancel(target)
                                };
                                assets_send(events, key, &assets.id, action);
                                state.editing = None;
                                ui.memory_mut(|memory| memory.request_focus(id));
                            }
                        }
                    }
                };
                match assets.view {
                    AssetView::Grid => {
                        ui.horizontal(|ui| draw(ui));
                    }
                    AssetView::List => draw(ui),
                }
                index += columns;
            }
            if background.clicked() && !clicked_any {
                ui.memory_mut(|memory| memory.request_focus(id));
                if assets.selected.is_some() {
                    assets_send(events, key, &assets.id, AssetsAction::Select(None));
                }
            }
            if assets.menu.iter().any(|item| !item.item_only) {
                background.context_menu(|ui| {
                    for entry in assets.menu.iter().filter(|item| !item.item_only) {
                        if ui.button(t(&entry.label)).clicked() {
                            assets_send(
                                events,
                                key,
                                &assets.id,
                                AssetsAction::Menu {
                                    action: entry.action.clone(),
                                    id: None,
                                },
                            );
                            ui.close_menu();
                        }
                    }
                });
            }
            // Keyboard: arrows move the selection; Enter opens; F2 renames;
            // Delete deletes; Ctrl+D duplicates.
            if focused && state.editing.is_none() {
                ui.memory_mut(|memory| {
                    memory.set_focus_lock_filter(
                        id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            ..Default::default()
                        },
                    )
                });
                let position = assets
                    .selected
                    .as_ref()
                    .and_then(|selected| items.iter().position(|item| &item.id == selected));
                let (step, open, rename, delete, duplicate) = ui.input(|input| {
                    let step: isize = if input.key_pressed(egui::Key::ArrowRight) {
                        1
                    } else if input.key_pressed(egui::Key::ArrowLeft) {
                        -1
                    } else if input.key_pressed(egui::Key::ArrowDown) {
                        columns as isize
                    } else if input.key_pressed(egui::Key::ArrowUp) {
                        -(columns as isize)
                    } else {
                        0
                    };
                    (
                        step,
                        input.key_pressed(egui::Key::Enter),
                        input.key_pressed(egui::Key::F2),
                        input.key_pressed(egui::Key::Delete),
                        input.modifiers.command && input.key_pressed(egui::Key::D),
                    )
                });
                if step != 0 && !items.is_empty() {
                    let next = match position {
                        Some(current) => {
                            (current as isize + step).clamp(0, items.len() as isize - 1) as usize
                        }
                        None => 0,
                    };
                    if Some(next) != position {
                        assets_send(
                            events,
                            key,
                            &assets.id,
                            AssetsAction::Select(Some(items[next].id.clone())),
                        );
                    }
                }
                if let Some(item) = position.map(|index| &items[index]) {
                    if open {
                        assets_send(events, key, &assets.id, AssetsAction::Open(item.id.clone()));
                    } else if rename {
                        state.editing = Some((item.id.clone(), item.label.clone(), false));
                    } else if delete {
                        assets_send(
                            events,
                            key,
                            &assets.id,
                            AssetsAction::Delete(item.id.clone()),
                        );
                    } else if duplicate {
                        assets_send(
                            events,
                            key,
                            &assets.id,
                            AssetsAction::Duplicate(item.id.clone()),
                        );
                    }
                }
            }
        });
    if !assets.footer.is_empty() {
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(t(&assets.footer)).small().weak()).truncate(),
            );
        });
    }
    ui.data_mut(|data| data.insert_temp(id, state));
    paint_drag_preview(ui.ctx());
}

#[cfg(test)]
mod number_tests {
    use super::parse_number;

    #[test]
    fn number_fields_take_commas_and_arithmetic() {
        for (text, value) in [
            ("1.7", 1.7),
            ("1,7", 1.7),
            (",7", 0.7),
            (".7", 0.7),
            ("-,5", -0.5),
            ("1-0.5", 0.5),
            ("1-0,5", 0.5),
            (" 2 * (3 + 1) ", 8.0),
            ("-2", -2.0),
            ("10/4", 2.5),
            ("1e2", 100.0),
        ] {
            assert_eq!(parse_number(text), Some(value), "{text}");
        }
        for text in ["", "abc", "1+", "(1", "1/0", "1,2,3"] {
            assert_eq!(parse_number(text), None, "{text}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(namespace: &str) -> PanelKey {
        PanelKey {
            namespace: namespace.into(),
            id: "p".into(),
        }
    }

    fn payload(namespace: &str, source: &str, asset: Option<&str>) -> ItemDrag {
        ItemDrag {
            namespace: namespace.into(),
            source: source.into(),
            id: "x".into(),
            label: "x".into(),
            icon: String::new(),
            asset: asset.map(str::to_owned),
        }
    }

    /// Only the rows in sight cost anything, clicks on objects select them
    /// without the plugin, and a focused row scrolled away keeps the focus.
    #[test]
    fn long_trees_draw_the_rows_in_sight() {
        let rows = (1..=3000)
            .map(|id| axiom_plugin_sdk::ui::TreeRow::new(id.to_string(), format!("Row {id}"), 0))
            .collect();
        let mut tree = Tree {
            id: "nodes".into(),
            rows,
            filter: Some(String::new()),
            objects: true,
            ..Default::default()
        };
        let key = PanelKey {
            namespace: "hierarchy_view".into(),
            id: "hierarchy".into(),
        };
        let context = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |tree: &Tree, input: Vec<egui::Event>| {
            time += 0.1;
            let mut events = Vec::new();
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 400.0))),
                    time: Some(time),
                    events: input,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| super::tree(ui, tree, &key, &mut events));
                },
            );
            (output.shapes.len(), events)
        };
        let press = |pos: Pos2, pressed: bool, shift: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers {
                shift,
                ..Default::default()
            },
        };
        frame(&tree, Vec::new());
        assert!(frame(&tree, Vec::new()).0 < 200, "3000 rows, 20 in sight");
        let at = Pos2::new(120.0, 200.0);
        frame(&tree, vec![egui::Event::PointerMoved(at)]);
        frame(&tree, vec![press(at, true, false)]);
        let (_, events) = frame(&tree, vec![press(at, false, false)]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0.namespace, "project_session");
        assert_eq!(events[0].1, "select");
        let id = events[0].2["id"].as_u64().unwrap();
        assert!((2..20).contains(&id), "{id}");
        tree.selected = Some(id.to_string());
        tree.selection = vec![id.to_string()];
        // The wheel moves the row out of sight; Delete still finds it.
        for _ in 0..20 {
            frame(
                &tree,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -200.0),
                    modifiers: Default::default(),
                }],
            );
        }
        assert!(context.memory(|memory| memory.focused()).is_some());
        // Shift+click selects from it to a row far below.
        let mut select = Vec::new();
        tree_select(
            &mut select,
            &key,
            &tree,
            TreeAction::Extend {
                id: "1000".into(),
                range: true,
            },
        );
        let ids = select[0].2["ids"].as_array().unwrap();
        assert_eq!(ids.len() as u64, 1000 - id + 1);
        assert_eq!(ids.last().unwrap(), 1000);
        // Other trees still ask their plugin.
        tree.objects = false;
        tree_select(&mut select, &key, &tree, TreeAction::Select(None));
        assert_eq!(select[1].0, key);
    }

    #[test]
    fn drops_follow_the_accept_list() {
        let none: Vec<String> = Vec::new();
        let folders = vec!["folders".to_string()];
        let assets = vec![ASSET.to_string()];
        assert!(matches!(
            accept(&payload("a", "files", None), &key("a"), "files", &none),
            Some(Dropped::Move(_))
        ));
        assert!(accept(&payload("a", "folders", None), &key("a"), "files", &none).is_none());
        assert!(matches!(
            accept(&payload("a", "folders", None), &key("a"), "files", &folders),
            Some(Dropped::Drop { .. })
        ));
        // Another plugin's widget with the same id is not a move.
        assert!(accept(&payload("b", "files", None), &key("a"), "files", &none).is_none());
        assert!(accept(&payload("b", "files", None), &key("a"), "tree", &assets).is_none());
        match accept(
            &payload("b", "files", Some("S/a.rhai")),
            &key("a"),
            "tree",
            &assets,
        ) {
            Some(Dropped::Drop { source, item }) => {
                assert_eq!((source.as_str(), item.as_str()), (ASSET, "S/a.rhai"));
            }
            _ => panic!("asset drop expected"),
        }
    }

    #[test]
    fn previews_stay_inside_the_root() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .canonicalize()
            .unwrap();
        assert!(decode(&root, "missing.png").is_none());
        assert!(decode(&root, "../README.md").is_none());
        assert!(decode(&root, "demo.json").is_none());
        assert!(stamp(&root, "../Cargo.toml").is_none());
    }

    /// Keys of a time line are picked, dragged from frame to frame, framed
    /// and deleted, and the ruler sets the time.
    #[test]
    fn a_time_line_is_worked_with_the_mouse() {
        use axiom_plugin_sdk::ui::{timeline_action, Timeline, TimelineAction, TimelineRow};
        let row = |id: &str, times: &[f32]| TimelineRow {
            id: id.into(),
            label: id.into(),
            times: times.into(),
        };
        let mut line = Timeline {
            id: "keys".into(),
            rows: vec![row("1", &[0.0, 1.0, 2.0]), row("2", &[1.0])],
            duration: 2.0,
            rate: 10.0,
            height: 100.0,
            ..Default::default()
        };
        let key = PanelKey {
            namespace: "animation_window".into(),
            id: "animation".into(),
        };
        let context = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |line: &Timeline, input: Vec<egui::Event>| {
            time += 0.1;
            let mut events = Vec::new();
            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 200.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events: input,
                ..Default::default()
            };
            let _ = context.run(input, |ctx| {
                let bare = egui::CentralPanel::default().frame(egui::Frame::NONE);
                bare.show(ctx, |ui| super::timeline(ui, line, &key, &mut events));
            });
            let events = events.into_iter();
            events
                .map(|(_, action, value)| timeline_action(&action, &value).unwrap().1)
                .collect::<Vec<_>>()
        };
        // Names take 170; from there 6 to the left and 12 to the right.
        let across = 600.0 - 170.0 - 12.0;
        let x = |time: f32| 176.0 + time / 2.0 * (across - 6.0);
        let press = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut drag = |line: &Timeline, from: Pos2, to: Pos2| {
            let mut all = frame(line, vec![egui::Event::PointerMoved(from)]);
            all.extend(frame(line, vec![press(from, true)]));
            for step in 1..=4 {
                let at = from + (to - from) * (step as f32 / 4.0);
                all.extend(frame(line, vec![egui::Event::PointerMoved(at)]));
            }
            all.extend(frame(line, vec![press(to, false)]));
            all.extend(frame(line, Vec::new()));
            all
        };
        let near = |action: Option<&TimelineAction>, wanted: f32| match action {
            Some(TimelineAction::Seek(time) | TimelineAction::Move(time)) => {
                assert!((time - wanted).abs() < 1e-4, "{time} is not {wanted}");
            }
            other => panic!("{other:?}"),
        };
        let [first, second] = [22.0 + 9.0, 22.0 + 18.0 + 9.0];
        // The ruler, on whole frames.
        let sought = drag(&line, Pos2::new(x(0.2), 8.0), Pos2::new(x(1.52), 8.0));
        near(sought.last(), 1.5);
        assert!(sought
            .iter()
            .all(|action| matches!(action, TimelineAction::Seek(_))));
        // A click picks a key; one on nothing picks none.
        let at = Pos2::new(x(1.0), second);
        let picked = vec![("2".to_owned(), 1.0)];
        assert_eq!(
            drag(&line, at, at),
            [TimelineAction::Select(picked.clone())]
        );
        let off = Pos2::new(x(1.5), second);
        assert_eq!(drag(&line, off, off), [TimelineAction::Select(Vec::new())]);
        // A drag takes the key along; picked ones go together.
        let moved = drag(&line, at, Pos2::new(x(1.42), second));
        assert_eq!(moved[0], TimelineAction::Select(picked.clone()));
        near(moved.get(1), 0.4);
        line.selected = picked;
        let moved = drag(&line, at, Pos2::new(x(0.7), first));
        assert_eq!(moved.len(), 1);
        near(moved.first(), -0.3);
        // A frame around the first row from 0.5 on.
        let framed = drag(
            &line,
            Pos2::new(x(0.5), 24.0),
            Pos2::new(x(2.0) + 8.0, 38.0),
        );
        let wanted = [1.0, 2.0].map(|time| ("1".to_owned(), time));
        assert_eq!(framed, [TimelineAction::Select(wanted.into())]);
        let delete = egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        assert_eq!(frame(&line, vec![delete]), [TimelineAction::Delete]);
    }
}
