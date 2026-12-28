//! Contacts of convex hulls with everything: how far two convex bodies are
//! apart (GJK) or how deep they are in each other (EPA), and the points of
//! their faces that touch.
use crate::geometry::MAX_POINTS;
use crate::hull::{Face, Hull};
use crate::shapes::{self, Contact, Shapes};
use crate::{Body3d, ColliderShape};
use glam::{DMat3, DVec3, Vec3};
use std::borrow::Cow;

/// A convex body without its roundness: a capsule is a line, a sphere a
/// point.
pub(crate) enum Solid<'a> {
    Box(Vec3),
    Hull(&'a Hull),
    Triangle([Vec3; 3]),
    Line(Vec3, Vec3),
}

/// A solid where it is.
pub(crate) struct Placed<'a> {
    solid: Solid<'a>,
    place: DVec3,
    turn: DMat3,
}

/// A face in the world.
struct Plane {
    normal: Vec3,
    corners: Vec<Vec3>,
}

impl<'a> Placed<'a> {
    /// The body with how round it is; None for triangles and nothing.
    pub(crate) fn new(body: &Body3d, shapes: &'a Shapes) -> Option<(Self, f32)> {
        let place = Vec3::from_array(body.position).as_dvec3();
        let turn = DMat3::from_quat(body.orientation().as_dquat().normalize());
        let (solid, round) = match body.shape {
            ColliderShape::Box => (Solid::Box(Vec3::from_array(body.half_extents)), 0.0),
            ColliderShape::Convex => (Solid::Hull(shapes.get(body.mesh)?.hull()?), 0.0),
            ColliderShape::Sphere | ColliderShape::Capsule => {
                let (p, q, round) = shapes::round(body);
                return Some((Self::fixed(Solid::Line(p, q)), round));
            }
            ColliderShape::Mesh | ColliderShape::Terrain | ColliderShape::None => return None,
        };
        Some((Self { solid, place, turn }, round))
    }

    /// Something already in the world.
    fn fixed(solid: Solid<'a>) -> Self {
        Self {
            solid,
            place: DVec3::ZERO,
            turn: DMat3::IDENTITY,
        }
    }

    pub(crate) fn triangle(corners: [Vec3; 3]) -> Placed<'static> {
        Placed::fixed(Solid::Triangle(corners))
    }

    /// The farthest point that way.
    fn support(&self, way: DVec3) -> DVec3 {
        let own = self.turn.transpose() * way;
        let farthest = |points: &[Vec3]| {
            let mut best = (f64::NEG_INFINITY, Vec3::ZERO);
            for point in points {
                let far = point.as_dvec3().dot(own);
                if far > best.0 {
                    best = (far, *point);
                }
            }
            best.1
        };
        let point = match &self.solid {
            Solid::Box(half) => Vec3::select(own.as_vec3().cmpge(Vec3::ZERO), *half, -*half),
            Solid::Hull(hull) => farthest(hull.points()),
            Solid::Triangle(corners) => farthest(corners),
            Solid::Line(p, q) => farthest(&[*p, *q]),
        };
        self.place + self.turn * point.as_dvec3()
    }

    fn middle(&self) -> DVec3 {
        match &self.solid {
            Solid::Box(_) => self.place,
            Solid::Hull(hull) => self.place + self.turn * hull.mass().1.as_dvec3(),
            Solid::Triangle([a, b, c]) => (*a + *b + *c).as_dvec3() / 3.0,
            Solid::Line(p, q) => (*p + *q).as_dvec3() * 0.5,
        }
    }

    /// The face most toward `way`.
    fn face(&self, way: Vec3) -> Option<Plane> {
        let own = self.turn.transpose() * way.as_dvec3();
        let own = own.as_vec3();
        let face: Cow<Face> = match &self.solid {
            Solid::Box(half) => {
                let axis = (0..3).max_by(|a, b| own[*a].abs().total_cmp(&own[*b].abs()))?;
                let mut normal = Vec3::ZERO;
                normal[axis] = own[axis].signum();
                let (mut u, mut v) = (Vec3::ZERO, Vec3::ZERO);
                u[(axis + 1) % 3] = half[(axis + 1) % 3];
                v[(axis + 2) % 3] = half[(axis + 2) % 3] * normal[axis];
                let middle = normal * half[axis];
                Cow::Owned(Face {
                    normal,
                    offset: half[axis],
                    corners: vec![
                        middle - u - v,
                        middle + u - v,
                        middle + u + v,
                        middle - u + v,
                    ],
                })
            }
            Solid::Hull(hull) => Cow::Borrowed(
                hull.faces
                    .iter()
                    .max_by(|a, b| a.normal.dot(own).total_cmp(&b.normal.dot(own)))?,
            ),
            Solid::Triangle([a, b, c]) => {
                let normal = (*b - *a).cross(*c - *a).normalize_or_zero();
                let up = normal.dot(own) >= 0.0;
                Cow::Owned(Face {
                    normal: if up { normal } else { -normal },
                    offset: 0.0,
                    corners: if up {
                        vec![*a, *b, *c]
                    } else {
                        vec![*a, *c, *b]
                    },
                })
            }
            Solid::Line(..) => return None,
        };
        let turned = |point: Vec3| (self.turn * point.as_dvec3()).as_vec3();
        let place = self.place.as_vec3();
        Some(Plane {
            normal: turned(face.normal),
            corners: face.corners.iter().map(|c| turned(*c) + place).collect(),
        })
    }
}

/// A point of the difference of two bodies, and what it is made of.
#[derive(Debug, Clone, Copy, Default)]
struct Corner {
    at: DVec3,
    a: DVec3,
    b: DVec3,
}

fn corner(a: &Placed, b: &Placed, way: DVec3) -> Corner {
    let (on_a, on_b) = (a.support(way), b.support(-way));
    Corner {
        at: on_a - on_b,
        a: on_a,
        b: on_b,
    }
}

/// How two bodies are to each other.
#[derive(Debug, Clone, Copy)]
struct Relation {
    /// From `a` to `b`.
    normal: DVec3,
    /// Below 0: the distance between them.
    depth: f64,
    on_a: DVec3,
    on_b: DVec3,
}

/// The point of a triangle nearest to 0: how much of each corner.
fn nearest(a: DVec3, b: DVec3, c: DVec3) -> [f64; 3] {
    let (ab, ac) = (b - a, c - a);
    let (d1, d2) = (-ab.dot(a), -ac.dot(a));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let (d3, d4) = (-ab.dot(b), -ac.dot(b));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let (d5, d6) = (-ab.dot(c), -ac.dot(c));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let sum = va + vb + vc;
    if sum <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    [va / sum, vb / sum, vc / sum]
}

/// Leave the corners the nearest point to 0 lies between; that point, or
/// None when 0 is inside.
fn reduce(simplex: &mut Vec<Corner>, shares: &mut Vec<f64>) -> Option<DVec3> {
    let (kept, share): (Vec<usize>, Vec<f64>) = match simplex.len() {
        1 => (vec![0], vec![1.0]),
        2 => {
            let (a, b) = (simplex[0].at, simplex[1].at);
            let along = b - a;
            let t = (-a.dot(along) / along.length_squared().max(1e-300)).clamp(0.0, 1.0);
            (vec![0, 1], vec![1.0 - t, t])
        }
        3 => {
            let [a, b, c] = [0, 1, 2].map(|at| simplex[at].at);
            (vec![0, 1, 2], nearest(a, b, c).to_vec())
        }
        _ => {
            let mut best: Option<(f64, [usize; 3], [f64; 3])> = None;
            let mut inside = true;
            for face in [[0, 1, 2], [0, 3, 1], [1, 3, 2], [0, 2, 3]] {
                let [a, b, c] = face.map(|at| simplex[at].at);
                let across = simplex[6 - face.iter().sum::<usize>()].at;
                let normal = (b - a).cross(c - a);
                let (own, other) = (-a.dot(normal), (across - a).dot(normal));
                // 0 is on the other side of this face than the last corner.
                if own * other < 0.0 || other.abs() < 1e-18 {
                    inside = false;
                    let share = nearest(a, b, c);
                    let at = a * share[0] + b * share[1] + c * share[2];
                    if best.is_none_or(|best| at.length_squared() < best.0) {
                        best = Some((at.length_squared(), face, share));
                    }
                }
            }
            if inside {
                return None;
            }
            let (_, face, share) = best?;
            (face.to_vec(), share.to_vec())
        }
    };
    let mut next = Vec::with_capacity(4);
    shares.clear();
    let mut point = DVec3::ZERO;
    for (at, share) in kept.into_iter().zip(share) {
        if share > 0.0 {
            next.push(simplex[at]);
            shares.push(share);
            point += simplex[at].at * share;
        }
    }
    *simplex = next;
    Some(point)
}

/// How far apart two bodies are, or how deep in each other. None when they
/// are more than `gap` apart.
fn relation(a: &Placed, b: &Placed, gap: f64) -> Option<Relation> {
    let mut way = b.middle() - a.middle();
    if way.length_squared() < 1e-12 {
        way = DVec3::Y;
    }
    let mut simplex = vec![corner(a, b, way)];
    let mut shares = vec![1.0];
    let mut point = simplex[0].at;
    for _ in 0..64 {
        let far = point.length_squared();
        if far < 1e-18 {
            return penetration(a, b, simplex);
        }
        let next = corner(a, b, -point);
        // The plane through it tells that they are at least so far apart.
        let apart = point.dot(next.at) / far.sqrt();
        if apart > gap {
            return None;
        }
        if far - point.dot(next.at) <= 1e-10 * far.max(1e-6)
            || simplex.iter().any(|known| known.at == next.at)
        {
            break;
        }
        simplex.push(next);
        match reduce(&mut simplex, &mut shares) {
            Some(nearer) => point = nearer,
            None => return penetration(a, b, simplex),
        }
    }
    let distance = point.length();
    if distance < 1e-7 {
        return penetration(a, b, simplex);
    }
    let sum = |of: fn(&Corner) -> DVec3| {
        let corners = simplex.iter().zip(&shares);
        corners.map(|(corner, share)| of(corner) * *share).sum()
    };
    Some(Relation {
        normal: -point / distance,
        depth: -distance,
        on_a: sum(|corner| corner.a),
        on_b: sum(|corner| corner.b),
    })
}

/// Grow the simplex around 0 until its nearest face is one of the
/// difference of the bodies.
fn penetration(a: &Placed, b: &Placed, mut simplex: Vec<Corner>) -> Option<Relation> {
    // Four corners that are no plane.
    let ways = [
        DVec3::X,
        DVec3::Y,
        DVec3::Z,
        DVec3::NEG_X,
        DVec3::NEG_Y,
        DVec3::NEG_Z,
    ];
    let mut tries = ways.into_iter();
    while simplex.len() < 4 {
        let way = match simplex.len() {
            2 => (simplex[1].at - simplex[0].at).any_orthogonal_vector(),
            3 => (simplex[1].at - simplex[0].at).cross(simplex[2].at - simplex[0].at),
            _ => DVec3::X,
        };
        let mut found = false;
        for way in [way, -way].into_iter().chain(tries.by_ref()) {
            if way.length_squared() < 1e-24 {
                continue;
            }
            let next = corner(a, b, way);
            let new = match simplex.len() {
                0 => true,
                1 => next.at.distance_squared(simplex[0].at) > 1e-16,
                2 => {
                    let along = simplex[1].at - simplex[0].at;
                    let off = (next.at - simplex[0].at).cross(along);
                    off.length_squared() > 1e-16 * along.length_squared()
                }
                _ => {
                    let normal = (simplex[1].at - simplex[0].at)
                        .cross(simplex[2].at - simplex[0].at)
                        .normalize_or_zero();
                    (next.at - simplex[0].at).dot(normal).abs() > 1e-8
                }
            };
            if new {
                simplex.push(next);
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
    }
    let [p, q, r, s] = [0, 1, 2, 3].map(|at| simplex[at].at);
    if (q - p).cross(r - p).dot(s - p) > 0.0 {
        simplex.swap(1, 2);
    }
    let mut corners = simplex;
    // Outward faces: corners, normal and distance from 0.
    let make = |corners: &[Corner], face: [usize; 3]| {
        let [a, b, c] = face.map(|at| corners[at].at);
        let normal = (b - a).cross(c - a).try_normalize()?;
        Some((face, normal, normal.dot(a)))
    };
    let mut faces: Vec<([usize; 3], DVec3, f64)> = [[0, 1, 2], [0, 3, 1], [1, 3, 2], [0, 2, 3]]
        .into_iter()
        .filter_map(|face| make(&corners, face))
        .collect();
    let mut best = *faces.iter().min_by(|a, b| a.2.total_cmp(&b.2))?;
    for _ in 0..96 {
        best = *faces.iter().min_by(|a, b| a.2.total_cmp(&b.2))?;
        let next = corner(a, b, best.1);
        if next.at.dot(best.1) - best.2 < 1e-6 {
            break;
        }
        let (seen, mut kept): (Vec<_>, Vec<_>) = faces
            .iter()
            .copied()
            .partition(|(face, normal, _)| (next.at - corners[face[0]].at).dot(*normal) > 1e-10);
        if seen.is_empty() {
            break;
        }
        corners.push(next);
        let edges = |([a, b, c], ..): &([usize; 3], DVec3, f64)| [(*a, *b), (*b, *c), (*c, *a)];
        let all: Vec<(usize, usize)> = seen.iter().flat_map(edges).collect();
        for (from, to) in &all {
            if !all.contains(&(*to, *from)) {
                kept.extend(make(&corners, [*from, *to, corners.len() - 1]));
            }
        }
        if kept.is_empty() {
            break;
        }
        faces = kept;
    }
    let (face, normal, depth) = best;
    let foot = normal * depth;
    let [x, y, z] = face.map(|at| corners[at]);
    let share = nearest(x.at - foot, y.at - foot, z.at - foot);
    let sum = |of: fn(&Corner) -> DVec3| of(&x) * share[0] + of(&y) * share[1] + of(&z) * share[2];
    Some(Relation {
        normal,
        depth: depth.max(0.0),
        on_a: sum(|corner| corner.a),
        on_b: sum(|corner| corner.b),
    })
}

/// Where two flat bodies touch: the normal from the first to the second,
/// and points with how deep each is, those at most `gap` apart included.
pub(crate) struct Touch {
    pub normal: Vec3,
    pub points: Vec<(Vec3, f32)>,
}

impl Touch {
    pub(crate) fn contact(&self) -> Contact {
        let deepest = self.points.iter().map(|point| point.1);
        let middle = self.points.iter().map(|point| point.0).sum::<Vec3>();
        Contact {
            normal: self.normal,
            depth: deepest.fold(f32::NEG_INFINITY, f32::max),
            point: middle / self.points.len().max(1) as f32,
        }
    }
}

/// The face `other` turns to a plane, cut by the sides of that face.
fn cut(plane: &Plane, other: &Placed, gap: f32) -> Vec<(Vec3, f32)> {
    let Some(face) = other.face(-plane.normal) else {
        return Vec::new();
    };
    let mut polygon = face.corners;
    for (at, corner) in plane.corners.iter().enumerate() {
        let next = plane.corners[(at + 1) % plane.corners.len()];
        let side = (next - *corner).cross(plane.normal).normalize_or_zero();
        shapes::clip(&mut polygon, side, corner.dot(side));
    }
    let offset = plane.corners.iter().map(|corner| corner.dot(plane.normal));
    let offset = offset.fold(f32::NEG_INFINITY, f32::max);
    polygon
        .into_iter()
        .map(|point| (point, offset - point.dot(plane.normal)))
        .filter(|(_, deep)| *deep >= -gap)
        .map(|(point, deep)| (point + plane.normal * (deep * 0.5), deep))
        .collect()
}

/// Whether two flat bodies touch, and where.
pub(crate) fn touch(a: &Placed, b: &Placed, gap: f32) -> Option<Touch> {
    let relation = relation(a, b, f64::from(gap))?;
    let (normal, depth) = (relation.normal.as_vec3(), relation.depth as f32);
    let (of_a, of_b) = (a.face(normal), b.face(-normal));
    let cosine =
        |face: &Option<Plane>, way: Vec3| face.as_ref().map_or(-1.0, |face| face.normal.dot(way));
    let (cos_a, cos_b) = (cosine(&of_a, normal), cosine(&of_b, -normal));
    // The face more squarely across the normal is the plane they touch in.
    if cos_a.max(cos_b) > 0.99 {
        let first = cos_a + 1e-3 >= cos_b;
        let (plane, other) = if first { (of_a?, b) } else { (of_b?, a) };
        let mut points = cut(&plane, other, gap);
        let deepest = points.iter().map(|point| point.1);
        let deepest = deepest.fold(f32::NEG_INFINITY, f32::max);
        if deepest > depth - 0.01 && deepest < depth + 0.01 {
            let normal = if first { plane.normal } else { -plane.normal };
            crate::solver::outermost(normal, &mut points);
            return Some(Touch { normal, points });
        }
    }
    let middle = (relation.on_a + relation.on_b) * 0.5;
    Some(Touch {
        normal,
        points: vec![(middle.as_vec3(), depth)],
    })
}

/// A pair of colliders with a hull, none of them triangles.
pub(crate) fn contact(a: &Body3d, b: &Body3d, shapes: &Shapes, gap: f32) -> Option<Contact> {
    let ((one, round_a), (other, round_b)) = (Placed::new(a, shapes)?, Placed::new(b, shapes)?);
    let round = round_a + round_b;
    if round == 0.0 {
        return Some(touch(&one, &other, gap)?.contact());
    }
    let relation = relation(&one, &other, f64::from(gap + round))?;
    let normal = relation.normal.as_vec3();
    let depth = relation.depth as f32 + round;
    let (on_a, on_b) = (
        relation.on_a.as_vec3() + normal * round_a,
        relation.on_b.as_vec3() - normal * round_b,
    );
    Some(Contact {
        normal,
        depth,
        point: (on_a + on_b) * 0.5,
    })
}

/// A hull against a triangle of a mesh; the normal from the triangle.
pub(crate) fn on_triangle(
    body: &Body3d,
    corners: [Vec3; 3],
    one_sided: bool,
    shapes: &Shapes,
    gap: f32,
) -> Option<Touch> {
    let (hull, _) = Placed::new(body, shapes)?;
    let triangle = Placed::triangle(corners);
    let found = touch(&triangle, &hull, gap)?;
    let [a, b, c] = corners;
    let face = (b - a).cross(c - a).normalize_or_zero();
    let above = (hull.middle().as_vec3() - a).dot(face) >= 0.0;
    let up = if one_sided || above { face } else { -face };
    let deepest = found.contact().depth;
    let along = found.normal.dot(up);
    if along > 0.999 || (deepest <= 0.0 && along >= 0.0) {
        return Some(found);
    }
    // It went through the triangle: out where it came from, if that is not
    // much farther than past an edge.
    let plane = Plane {
        normal: up,
        corners: if up == face {
            vec![a, b, c]
        } else {
            vec![a, c, b]
        },
    };
    let mut points = cut(&plane, &hull, gap);
    let most = points.iter().map(|point| point.1);
    let most = most.fold(f32::NEG_INFINITY, f32::max);
    if !points.is_empty() && (along < 0.0 || most < deepest * 1.5 + 0.01) {
        crate::solver::outermost(up, &mut points);
        return Some(Touch { normal: up, points });
    }
    (along >= 0.0).then_some(found)
}

const _: () = assert!(MAX_POINTS <= 64);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::TriMesh;
    use glam::Quat;
    use std::sync::Arc;

    fn cube_points(half: Vec3) -> Vec<Vec3> {
        (0..8)
            .map(|corner| {
                let side = |axis: i32| ((corner >> axis & 1) * 2 - 1) as f32;
                Vec3::new(side(0), side(1), side(2)) * half
            })
            .collect()
    }

    /// A box, and a hull that is the same box.
    fn both(at: Vec3, half: Vec3, turn: Quat, shapes: &mut Shapes, key: u32) -> [Body3d; 2] {
        let mut body = Body3d::rotating_box(at.to_array(), half.to_array());
        body.angular.as_mut().unwrap().orientation = turn.to_array();
        let mesh = TriMesh::convex(&cube_points(half)).unwrap();
        shapes.insert(key, Arc::new(mesh));
        let hull = Body3d {
            shape: ColliderShape::Convex,
            mesh: key,
            ..body
        };
        [body, hull]
    }

    /// Hulls that are boxes are as deep and as far as boxes.
    #[test]
    fn a_hull_of_a_box_is_a_box() {
        let mut seed = 11u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        let mut met = 0;
        for round in 0..1500 {
            let mut shapes = Shapes::default();
            let mut body = |key: u32, shapes: &mut Shapes| {
                let half = Vec3::new(next(), next(), next()).abs() * 0.5 + 0.2;
                let turn = Quat::from_xyzw(next(), next(), next(), next() + 0.01).normalize();
                let at = Vec3::new(next(), next(), next()) * 0.8;
                both(at, half, turn, shapes, key)
            };
            let a = body(1, &mut shapes);
            let b = body(2, &mut shapes);
            let plain = shapes::contact(&a[0], &b[0], &shapes, 0.0);
            for (one, other) in [(a[1], b[1]), (a[0], b[1]), (a[1], b[0])] {
                let found = shapes::contact(&one, &other, &shapes, 0.0);
                match (plain, found) {
                    (Some(plain), Some(found)) => {
                        met += 1;
                        assert!(
                            (plain.depth - found.depth).abs() < 0.012,
                            "{round}: {plain:?} {found:?}"
                        );
                        let mut moved = other;
                        let way = found.normal * (found.depth + 0.011);
                        moved.position = (Vec3::from_array(moved.position) + way).to_array();
                        let left = shapes::contact(&one, &moved, &shapes, 0.0);
                        assert!(left.is_none(), "{round}: {found:?} {left:?}");
                    }
                    (None, None) => {}
                    (one, other) => {
                        let depth = one.or(other).unwrap().depth;
                        assert!(depth.abs() < 2e-3, "{round}: {one:?} {other:?}");
                    }
                }
            }
        }
        assert!(met > 900, "{met}");
    }

    #[test]
    fn round_bodies_meet_hulls_as_they_meet_boxes() {
        let mut shapes = Shapes::default();
        let turn = Quat::from_rotation_z(0.4);
        let [plain, hull] = both(Vec3::ZERO, Vec3::new(1.0, 0.5, 0.7), turn, &mut shapes, 1);
        for step in 0..60 {
            let angle = step as f32 * 0.37;
            let way = Vec3::new(angle.cos(), (angle * 0.7).sin(), angle.sin()).normalize();
            for far in [0.4, 0.9, 1.3, 1.6] {
                let mut ball = Body3d::rolling_sphere((way * far).to_array(), 0.3);
                if step % 2 == 1 {
                    ball.shape = ColliderShape::Capsule;
                    ball.half_extents = [0.3, 0.8, 0.3];
                }
                let gap = 0.05;
                let one = shapes::contact(&plain, &ball, &shapes, gap);
                let other = shapes::contact(&hull, &ball, &shapes, gap);
                assert_eq!(one.is_some(), other.is_some(), "{step} {far}");
                // Deep inside there are several ways out.
                if let (Some(one), Some(other)) = (one, other) {
                    if one.depth < 0.29 {
                        assert!((one.depth - other.depth).abs() < 1e-3, "{one:?} {other:?}");
                        assert!(one.normal.dot(other.normal) > 0.99, "{one:?} {other:?}");
                    } else {
                        assert!(other.depth > 0.28);
                    }
                }
            }
        }
    }

    #[test]
    fn flat_hulls_touch_with_their_whole_face() {
        let mut shapes = Shapes::default();
        let [_, low] = both(Vec3::ZERO, Vec3::splat(1.0), Quat::IDENTITY, &mut shapes, 1);
        let turn = Quat::from_rotation_y(0.3);
        let at = Vec3::new(0.2, 1.49, 0.0);
        let [_, high] = both(at, Vec3::splat(0.5), turn, &mut shapes, 2);
        let (a, b) = (
            Placed::new(&low, &shapes).unwrap().0,
            Placed::new(&high, &shapes).unwrap().0,
        );
        let found = touch(&a, &b, 0.02).unwrap();
        assert!(found.normal.dot(Vec3::Y) > 0.9999);
        assert_eq!(found.points.len(), 4);
        for (point, deep) in &found.points {
            assert!((deep - 0.01).abs() < 1e-3 && (point.y - 0.995).abs() < 1e-3);
        }
        assert!(touch(&b, &a, 0.02).unwrap().normal.dot(Vec3::Y) < -0.9999);
    }
}
