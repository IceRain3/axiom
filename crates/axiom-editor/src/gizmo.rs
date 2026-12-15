//! Unity-style transform gizmos for the Scene View: move (axes, planes,
//! screen-plane centre), rotate (axis rings and a view ring) and scale.
//! Hit testing is in screen space; dragging constrains the pointer ray to an
//! axis line, a plane or a ring plane and rebuilds the object's local
//! transform from the state at drag start, so long drags do not drift.
use axiom_scene::Transform;
use egui::{Color32, Pos2, Stroke};
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};

/// Gizmo length on screen.
const SIZE_PX: f32 = 96.0;
const PICK_PX: f32 = 8.0;
const RING_SEGMENTS: usize = 72;
pub const MOVE_SNAP: f32 = 0.25;
pub const ROTATE_SNAP: f32 = 15.0;
pub const SCALE_SNAP: f32 = 0.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Q: the left button pans the view.
    Hand,
    /// W
    #[default]
    Move,
    /// E
    Rotate,
    /// R (uniform: the scene format has one scale value).
    Scale,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Space {
    #[default]
    Global,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// Along an axis (move, scale).
    Axis(usize),
    /// In the plane whose normal is this axis (move).
    Plane(usize),
    /// Screen plane (move) or uniform (scale).
    Center,
    /// Around an axis (rotate).
    Ring(usize),
    /// Around the view direction (rotate).
    ViewRing,
}

pub const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(232, 72, 62),
    Color32::from_rgb(120, 206, 70),
    Color32::from_rgb(64, 132, 238),
];
const ACTIVE: Color32 = Color32::from_rgb(255, 220, 64);

/// The camera and the screen rectangle the scene is drawn into.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub view_projection: Mat4,
    pub rect: egui::Rect,
    pub eye: Vec3,
    pub forward: Vec3,
    pub fov_y: f32,
}

impl View {
    pub fn screen(&self, point: Vec3) -> Option<Pos2> {
        let uv = crate::viewport::project(self.view_projection, point)?;
        Some(self.rect.min + egui::vec2(uv.x * self.rect.width(), uv.y * self.rect.height()))
    }

    /// World ray through a screen point.
    pub fn ray(&self, point: Pos2) -> Option<(Vec3, Vec3)> {
        let x = (point.x - self.rect.min.x) / self.rect.width() * 2.0 - 1.0;
        let y = 1.0 - (point.y - self.rect.min.y) / self.rect.height() * 2.0;
        let inverse = self.view_projection.inverse();
        let unproject = |z: f32| {
            let p = inverse * Vec4::new(x, y, z, 1.0);
            p.truncate() / p.w
        };
        let near = unproject(0.0);
        let direction = (unproject(1.0) - near).normalize_or_zero();
        (near.is_finite() && direction != Vec3::ZERO).then_some((near, direction))
    }

    /// World units per screen point at `point`.
    pub fn units_per_point(&self, point: Vec3) -> f32 {
        let depth = (point - self.eye).dot(self.forward).max(0.05);
        2.0 * depth * (self.fov_y * 0.5).tan() / self.rect.height().max(1.0)
    }
}

/// Where the gizmo is: pivot, axis directions and world length.
#[derive(Clone, Copy, Debug)]
pub struct Gizmo {
    pub origin: Vec3,
    pub axes: [Vec3; 3],
    pub size: f32,
}

impl Gizmo {
    pub fn new(view: &View, world: Mat4, space: Space, tool: Tool) -> Self {
        let (_, rotation, origin) = world.to_scale_rotation_translation();
        // Scale always follows the object, like Unity.
        let local = space == Space::Local || tool == Tool::Scale;
        let axes = if local {
            [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z]
        } else {
            [Vec3::X, Vec3::Y, Vec3::Z]
        };
        Self {
            origin,
            axes,
            size: view.units_per_point(origin) * SIZE_PX,
        }
    }

    fn end(&self, axis: usize) -> Vec3 {
        self.origin + self.axes[axis] * self.size
    }

    fn plane_quad(&self, normal: usize) -> [Vec3; 4] {
        let (a, b) = (self.axes[(normal + 1) % 3], self.axes[(normal + 2) % 3]);
        let (near, far) = (self.size * 0.14, self.size * 0.34);
        [
            self.origin + a * near + b * near,
            self.origin + a * far + b * near,
            self.origin + a * far + b * far,
            self.origin + a * near + b * far,
        ]
    }

    fn ring(&self, axis: Vec3, radius: f32) -> Vec<Vec3> {
        let (a, b) = basis(axis);
        (0..=RING_SEGMENTS)
            .map(|i| {
                let angle = i as f32 / RING_SEGMENTS as f32 * std::f32::consts::TAU;
                self.origin + (a * angle.cos() + b * angle.sin()) * radius
            })
            .collect()
    }
}

/// Two unit vectors perpendicular to `axis` and each other.
fn basis(axis: Vec3) -> (Vec3, Vec3) {
    let axis = axis.normalize_or_zero();
    let helper = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let a = helper.cross(axis).normalize();
    (a, axis.cross(a))
}

fn segment_distance(point: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((point - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    point.distance(a + ab * t)
}

fn in_quad(point: Pos2, quad: &[Pos2; 4]) -> bool {
    let mut sign = 0.0_f32;
    for i in 0..4 {
        let (a, b) = (quad[i], quad[(i + 1) % 4]);
        let cross = (b - a).x * (point - a).y - (b - a).y * (point - a).x;
        if cross.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

fn screen_quad(view: &View, quad: [Vec3; 4]) -> Option<[Pos2; 4]> {
    Some([
        view.screen(quad[0])?,
        view.screen(quad[1])?,
        view.screen(quad[2])?,
        view.screen(quad[3])?,
    ])
}

/// An axis seen nearly end-on is hidden and not pickable.
fn axis_visible(view: &View, gizmo: &Gizmo, axis: usize) -> Option<(Pos2, Pos2)> {
    let (a, b) = (view.screen(gizmo.origin)?, view.screen(gizmo.end(axis))?);
    (a.distance(b) > 14.0).then_some((a, b))
}

fn plane_visible(view: &View, gizmo: &Gizmo, normal: usize) -> Option<[Pos2; 4]> {
    let facing = gizmo.axes[normal].dot(view.forward).abs();
    if facing < 0.15 {
        return None;
    }
    screen_quad(view, gizmo.plane_quad(normal))
}

fn view_ring_radius() -> f32 {
    SIZE_PX * 1.18
}

/// The handle under `pointer`, if any.
pub fn hit(tool: Tool, view: &View, gizmo: &Gizmo, pointer: Pos2) -> Option<Handle> {
    let center = view.screen(gizmo.origin)?;
    match tool {
        Tool::Hand => None,
        Tool::Move | Tool::Scale => {
            if center.distance(pointer) < PICK_PX + 2.0 {
                return Some(Handle::Center);
            }
            if tool == Tool::Move {
                for normal in 0..3 {
                    if plane_visible(view, gizmo, normal)
                        .is_some_and(|quad| in_quad(pointer, &quad))
                    {
                        return Some(Handle::Plane(normal));
                    }
                }
            }
            (0..3)
                .filter_map(|axis| {
                    let (a, b) = axis_visible(view, gizmo, axis)?;
                    let distance = segment_distance(pointer, a, b);
                    (distance < PICK_PX).then_some((axis, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(axis, _)| Handle::Axis(axis))
        }
        Tool::Rotate => {
            let mut best: Option<(Handle, f32)> = None;
            for axis in 0..3 {
                let points: Vec<Pos2> = gizmo
                    .ring(gizmo.axes[axis], gizmo.size)
                    .into_iter()
                    .filter_map(|point| view.screen(point))
                    .collect();
                for pair in points.windows(2) {
                    let distance = segment_distance(pointer, pair[0], pair[1]);
                    if distance < PICK_PX && best.is_none_or(|(_, d)| distance < d) {
                        best = Some((Handle::Ring(axis), distance));
                    }
                }
            }
            let view_ring = (center.distance(pointer) - view_ring_radius()).abs();
            if view_ring < PICK_PX && best.is_none_or(|(_, d)| view_ring < d) {
                best = Some((Handle::ViewRing, view_ring));
            }
            best.map(|(handle, _)| handle)
        }
    }
}

fn color(
    handle: Handle,
    base: Color32,
    hovered: Option<Handle>,
    active: Option<Handle>,
) -> Color32 {
    if active == Some(handle) || (active.is_none() && hovered == Some(handle)) {
        ACTIVE
    } else if active.is_some() {
        base.gamma_multiply(0.35)
    } else {
        base
    }
}

/// Draw the gizmo of `tool`.
pub fn draw(
    painter: &egui::Painter,
    tool: Tool,
    view: &View,
    gizmo: &Gizmo,
    hovered: Option<Handle>,
    active: Option<Handle>,
) {
    let Some(center) = view.screen(gizmo.origin) else {
        return;
    };
    match tool {
        Tool::Hand => {}
        Tool::Move | Tool::Scale => {
            if tool == Tool::Move {
                for (normal, &base) in AXIS_COLORS.iter().enumerate() {
                    if let Some(quad) = plane_visible(view, gizmo, normal) {
                        let color = color(Handle::Plane(normal), base, hovered, active);
                        painter.add(egui::Shape::convex_polygon(
                            quad.to_vec(),
                            color.gamma_multiply(0.35),
                            Stroke::new(1.2_f32, color),
                        ));
                    }
                }
            }
            // Far axes first so the nearest is on top.
            let mut order: Vec<usize> = (0..3).collect();
            order.sort_by(|a, b| {
                let depth = |axis: usize| (gizmo.end(axis) - view.eye).length();
                depth(*b).total_cmp(&depth(*a))
            });
            for axis in order {
                let Some((a, b)) = axis_visible(view, gizmo, axis) else {
                    continue;
                };
                let color = color(Handle::Axis(axis), AXIS_COLORS[axis], hovered, active);
                painter.line_segment([a, b], Stroke::new(2.6_f32, color));
                let direction = (b - a).normalized();
                let side = egui::vec2(-direction.y, direction.x);
                if tool == Tool::Move {
                    painter.add(egui::Shape::convex_polygon(
                        vec![b + direction * 14.0, b + side * 5.5, b - side * 5.5],
                        color,
                        Stroke::NONE,
                    ));
                } else {
                    painter.rect_filled(
                        egui::Rect::from_center_size(b, egui::vec2(10.0, 10.0)),
                        1.0,
                        color,
                    );
                }
            }
            let base = Color32::from_gray(225);
            let color = color(Handle::Center, base, hovered, active);
            if tool == Tool::Move {
                painter.circle_stroke(center, 5.5, Stroke::new(2.0_f32, color));
            } else {
                painter.rect_filled(
                    egui::Rect::from_center_size(center, egui::vec2(12.0, 12.0)),
                    1.0,
                    color,
                );
            }
        }
        Tool::Rotate => {
            let toward = (view.eye - gizmo.origin).normalize_or_zero();
            for (axis, &base) in AXIS_COLORS.iter().enumerate() {
                let color = color(Handle::Ring(axis), base, hovered, active);
                let ring = gizmo.ring(gizmo.axes[axis], gizmo.size);
                for pair in ring.windows(2) {
                    let (Some(a), Some(b)) = (view.screen(pair[0]), view.screen(pair[1])) else {
                        continue;
                    };
                    // The far half of a ring is dimmed, as in Unity.
                    let front = ((pair[0] + pair[1]) * 0.5 - gizmo.origin).dot(toward) >= -1e-4;
                    let stroke = if front {
                        Stroke::new(2.4_f32, color)
                    } else {
                        Stroke::new(1.2_f32, color.gamma_multiply(0.35))
                    };
                    painter.line_segment([a, b], stroke);
                }
            }
            let color = color(Handle::ViewRing, Color32::from_gray(200), hovered, active);
            painter.circle_stroke(center, view_ring_radius(), Stroke::new(1.6_f32, color));
            painter.circle_filled(center, SIZE_PX, Color32::from_white_alpha(8));
        }
    }
}

fn snap(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

fn ray_plane(ray: (Vec3, Vec3), point: Vec3, normal: Vec3) -> Option<Vec3> {
    let denominator = ray.1.dot(normal);
    if denominator.abs() < 1e-4 {
        return None;
    }
    let t = (point - ray.0).dot(normal) / denominator;
    (t > 0.0 && t.is_finite()).then(|| ray.0 + ray.1 * t)
}

/// Parameter along the line `point + s * axis` closest to the ray.
fn ray_axis(ray: (Vec3, Vec3), point: Vec3, axis: Vec3) -> Option<f32> {
    let w = point - ray.0;
    let b = axis.dot(ray.1);
    let denominator = 1.0 - b * b;
    if denominator < 1e-4 {
        return None;
    }
    let s = (b * ray.1.dot(w) - axis.dot(w)) / denominator;
    s.is_finite().then_some(s)
}

/// One gizmo drag: the state at its start and how far it has gone.
#[derive(Clone, Debug)]
pub struct Drag {
    pub id: u32,
    pub tool: Tool,
    pub handle: Handle,
    start: Transform,
    parent: Mat4,
    start_world: Mat4,
    gizmo: Gizmo,
    start_pointer: Pos2,
    anchor: Vec3,
    axis_start: f32,
    ring_axis: Vec3,
    last_angle: f32,
    turned: f32,
    /// Text shown next to the pointer (distance, angle or scale).
    pub readout: String,
}

impl Drag {
    /// Start dragging `handle` of object `id`, whose local transform is
    /// `start` and world matrix `world`.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        id: u32,
        tool: Tool,
        handle: Handle,
        view: &View,
        gizmo: Gizmo,
        pointer: Pos2,
        start: Transform,
        world: Mat4,
    ) -> Option<Self> {
        let local = start.matrix().ok()?;
        let parent = world * local.inverse();
        if !parent.is_finite() {
            return None;
        }
        let ray = view.ray(pointer)?;
        let mut drag = Self {
            id,
            tool,
            handle,
            start,
            parent,
            start_world: world,
            gizmo,
            start_pointer: pointer,
            anchor: gizmo.origin,
            axis_start: 0.0,
            ring_axis: Vec3::Y,
            last_angle: 0.0,
            turned: 0.0,
            readout: String::new(),
        };
        match (tool, handle) {
            (Tool::Move, Handle::Axis(axis)) => {
                drag.axis_start = ray_axis(ray, gizmo.origin, gizmo.axes[axis])?;
            }
            (Tool::Move, Handle::Plane(normal)) => {
                drag.anchor = ray_plane(ray, gizmo.origin, gizmo.axes[normal])?;
            }
            (Tool::Move, Handle::Center) => {
                drag.anchor = ray_plane(ray, gizmo.origin, view.forward)?;
            }
            (Tool::Rotate, Handle::Ring(_) | Handle::ViewRing) => {
                drag.ring_axis = match handle {
                    Handle::Ring(axis) => gizmo.axes[axis],
                    _ => view.forward,
                };
                drag.last_angle = drag.angle(view, pointer)?;
            }
            (Tool::Scale, Handle::Axis(_) | Handle::Center) => {}
            _ => return None,
        }
        Some(drag)
    }

    fn angle(&self, view: &View, pointer: Pos2) -> Option<f32> {
        let (a, b) = basis(self.ring_axis);
        let hit = ray_plane(view.ray(pointer)?, self.gizmo.origin, self.ring_axis);
        let vector = match hit {
            Some(hit) => hit - self.gizmo.origin,
            // Ring seen edge-on: use the pointer direction on screen.
            None => {
                let center = view.screen(self.gizmo.origin)?;
                let screen = pointer - center;
                let right = view.forward.cross(Vec3::Y).normalize_or_zero();
                let up = right.cross(view.forward);
                right * screen.x - up * screen.y
            }
        };
        let angle = vector.dot(b).atan2(vector.dot(a));
        angle.is_finite().then_some(angle)
    }

    /// The object's local transform for the pointer at `pointer`; `snap`
    /// rounds to the Unity increments (0.25 units, 15°, 0.1 scale).
    /// World matrix of the object when the drag began.
    pub fn start_world(&self) -> Mat4 {
        self.start_world
    }

    pub fn update(&mut self, view: &View, pointer: Pos2, snapping: bool) -> Option<Transform> {
        let mut transform = self.start;
        let (_, start_rotation, start_position) = self.start_world.to_scale_rotation_translation();
        match (self.tool, self.handle) {
            (Tool::Move, handle) => {
                let ray = view.ray(pointer)?;
                let delta = match handle {
                    Handle::Axis(axis) => {
                        let axis_dir = self.gizmo.axes[axis];
                        let mut distance =
                            ray_axis(ray, self.gizmo.origin, axis_dir)? - self.axis_start;
                        if snapping {
                            distance = snap(distance, MOVE_SNAP);
                        }
                        axis_dir * distance
                    }
                    Handle::Plane(normal) => {
                        let hit = ray_plane(ray, self.gizmo.origin, self.gizmo.axes[normal])?;
                        let mut delta = hit - self.anchor;
                        if snapping {
                            delta = self
                                .gizmo
                                .axes
                                .iter()
                                .map(|axis| *axis * snap(delta.dot(*axis), MOVE_SNAP))
                                .sum();
                        }
                        delta
                    }
                    _ => {
                        let hit = ray_plane(ray, self.gizmo.origin, view.forward)?;
                        let mut delta = hit - self.anchor;
                        if snapping {
                            delta = Vec3::new(
                                snap(delta.x, MOVE_SNAP),
                                snap(delta.y, MOVE_SNAP),
                                snap(delta.z, MOVE_SNAP),
                            );
                        }
                        delta
                    }
                };
                // Keep the delta within the scene format's range.
                if delta.length() > 1.0e5 || !delta.is_finite() {
                    return None;
                }
                let local = self
                    .parent
                    .inverse()
                    .transform_point3(start_position + delta);
                transform.translation = local.to_array();
                self.readout = format!(
                    "{:.2}, {:.2}, {:.2}",
                    transform.translation[0], transform.translation[1], transform.translation[2]
                );
            }
            (Tool::Rotate, _) => {
                if let Some(angle) = self.angle(view, pointer) {
                    let mut step = angle - self.last_angle;
                    if step > std::f32::consts::PI {
                        step -= std::f32::consts::TAU;
                    } else if step < -std::f32::consts::PI {
                        step += std::f32::consts::TAU;
                    }
                    self.turned += step;
                    self.last_angle = angle;
                }
                let mut turned = self.turned;
                if snapping {
                    turned = snap(turned.to_degrees(), ROTATE_SNAP).to_radians();
                }
                let world =
                    Quat::from_axis_angle(self.ring_axis.normalize(), turned) * start_rotation;
                let (_, parent_rotation, _) = self.parent.to_scale_rotation_translation();
                let local = (parent_rotation.inverse() * world).normalize();
                let (x, y, z) = local.to_euler(EulerRot::XYZ);
                transform.rotation = [x, y, z];
                self.readout = format!("{:.1}°", turned.to_degrees());
            }
            (Tool::Scale, handle) => {
                let moved = pointer - self.start_pointer;
                // An axis handle stretches that axis; the centre scales all.
                let (amount, axes) = match handle {
                    Handle::Axis(axis) => {
                        let a = view.screen(self.gizmo.origin)?;
                        let b = view.screen(self.gizmo.end(axis))?;
                        let direction = b - a;
                        let mut axes = [false; 3];
                        axes[axis] = true;
                        (moved.dot(direction) / direction.length_sq().max(1.0), axes)
                    }
                    _ => ((moved.x - moved.y) / SIZE_PX, [true; 3]),
                };
                let factor = 1.0 + amount;
                for (axis, _) in axes.iter().enumerate().filter(|(_, on)| **on) {
                    let mut scale = self.start.scale[axis] * factor;
                    if snapping {
                        scale = snap(scale, SCALE_SNAP);
                    }
                    // Dragging through zero mirrors, as in Unity.
                    transform.scale[axis] = axiom_scene::clamp_scale(scale);
                }
                self.readout = format!("× {factor:.2}");
            }
            (Tool::Hand, _) => return None,
        }
        transform.matrix().ok().map(|_| transform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        let eye = Vec3::new(0.0, 0.0, 10.0);
        let rect = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let fov_y = 50_f32.to_radians();
        let view_projection = Mat4::perspective_rh(fov_y, 800.0 / 600.0, 0.1, 500.0)
            * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        View {
            view_projection,
            rect,
            eye,
            forward: -Vec3::Z,
            fov_y,
        }
    }

    #[test]
    fn rays_and_projection_agree() {
        let view = view();
        let point = Vec3::new(1.0, 2.0, -3.0);
        let screen = view.screen(point).unwrap();
        let (origin, direction) = view.ray(screen).unwrap();
        let t = (point - origin).dot(direction);
        assert!((origin + direction * t).distance(point) < 1e-3);
        assert!(view.units_per_point(Vec3::ZERO) > 0.0);
    }

    #[test]
    fn handles_are_found_on_screen() {
        let view = view();
        let gizmo = Gizmo::new(&view, Mat4::IDENTITY, Space::Global, Tool::Move);
        let center = view.screen(Vec3::ZERO).unwrap();
        assert_eq!(hit(Tool::Move, &view, &gizmo, center), Some(Handle::Center));
        let x_tip = view.screen(gizmo.end(0)).unwrap();
        assert_eq!(hit(Tool::Move, &view, &gizmo, x_tip), Some(Handle::Axis(0)));
        // The Z axis points at the camera: hidden.
        assert!(axis_visible(&view, &gizmo, 2).is_none());
        let quad = screen_quad(&view, gizmo.plane_quad(2)).unwrap();
        let inside = Pos2::new((quad[0].x + quad[2].x) / 2.0, (quad[0].y + quad[2].y) / 2.0);
        assert_eq!(
            hit(Tool::Move, &view, &gizmo, inside),
            Some(Handle::Plane(2))
        );
        assert_eq!(hit(Tool::Hand, &view, &gizmo, center), None);
        let far = center + egui::vec2(300.0, 200.0);
        assert_eq!(hit(Tool::Move, &view, &gizmo, far), None);
        let ring = center + egui::vec2(view_ring_radius(), 0.0);
        assert_eq!(
            hit(Tool::Rotate, &view, &gizmo, ring),
            Some(Handle::ViewRing)
        );
    }

    #[test]
    fn moving_along_an_axis_follows_the_pointer_and_snaps() {
        let view = view();
        let start = Transform::default();
        let gizmo = Gizmo::new(&view, Mat4::IDENTITY, Space::Global, Tool::Move);
        let from = view.screen(gizmo.end(0)).unwrap();
        let mut drag = Drag::begin(
            1,
            Tool::Move,
            Handle::Axis(0),
            &view,
            gizmo,
            from,
            start,
            Mat4::IDENTITY,
        )
        .unwrap();
        let to = view
            .screen(gizmo.end(0) + Vec3::new(1.3, 0.0, 0.0))
            .unwrap();
        // Vertical pointer motion does not leave the axis.
        let moved = drag
            .update(&view, to + egui::vec2(0.0, 40.0), false)
            .unwrap();
        assert!((moved.translation[0] - 1.3).abs() < 0.02, "{moved:?}");
        assert_eq!(moved.translation[1], 0.0);
        let snapped = drag.update(&view, to, true).unwrap();
        assert!((snapped.translation[0] - 1.25).abs() < 1e-4);
        // Back at the start: no drift.
        let back = drag.update(&view, from, false).unwrap();
        assert!(back.translation[0].abs() < 1e-3);
    }

    #[test]
    fn moves_are_expressed_in_the_parent_space() {
        let view = view();
        // Parent at x=5, rotated 90° about Y and scaled 2.
        let parent = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(5.0, 0.0, 0.0),
        );
        let start = Transform::default();
        let world = parent * start.matrix().unwrap();
        let gizmo = Gizmo::new(&view, world, Space::Global, Tool::Move);
        let from = view.screen(gizmo.origin).unwrap();
        let mut drag = Drag::begin(
            1,
            Tool::Move,
            Handle::Center,
            &view,
            gizmo,
            from,
            start,
            world,
        )
        .unwrap();
        let to = view
            .screen(gizmo.origin + Vec3::new(0.0, 1.0, 0.0))
            .unwrap();
        let moved = drag.update(&view, to, false).unwrap();
        let new_world = parent.transform_point3(Vec3::from_array(moved.translation));
        assert!(
            (new_world - Vec3::new(5.0, 1.0, 0.0)).length() < 0.02,
            "{new_world}"
        );
    }

    #[test]
    fn rotating_and_scaling() {
        let view = view();
        let start = Transform::default();
        let gizmo = Gizmo::new(&view, Mat4::IDENTITY, Space::Global, Tool::Rotate);
        let center = view.screen(Vec3::ZERO).unwrap();
        let radius = view_ring_radius();
        let mut drag = Drag::begin(
            1,
            Tool::Rotate,
            Handle::ViewRing,
            &view,
            gizmo,
            center + egui::vec2(radius, 0.0),
            start,
            Mat4::IDENTITY,
        )
        .unwrap();
        // A quarter turn on screen around the view axis.
        let turned = drag
            .update(&view, center + egui::vec2(0.0, -radius), true)
            .unwrap();
        let angle = turned.rotation[2].abs().to_degrees();
        assert!((angle - 90.0).abs() < 0.5, "{turned:?}");
        let gizmo = Gizmo::new(&view, Mat4::IDENTITY, Space::Global, Tool::Scale);
        let tip = view.screen(gizmo.end(0)).unwrap();
        let mut drag = Drag::begin(
            1,
            Tool::Scale,
            Handle::Axis(0),
            &view,
            gizmo,
            tip,
            start,
            Mat4::IDENTITY,
        )
        .unwrap();
        let twice = tip + (tip - center);
        let scaled = drag.update(&view, twice, false).unwrap();
        // The X handle stretches X only.
        assert!((scaled.scale[0] - 2.0).abs() < 0.05, "{scaled:?}");
        assert_eq!(scaled.scale[1..], [1.0, 1.0]);
        // Dragging through the centre mirrors the axis.
        let mirrored = drag
            .update(&view, center - egui::vec2(5000.0, 0.0), false)
            .unwrap()
            .scale[0];
        assert!((-1000.0..=-0.001).contains(&mirrored), "{mirrored}");
    }
}
