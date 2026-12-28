//! The convex hull of a mesh: what a Mesh Collider of a moving body is.
use axiom_core::{Error, Result};
use glam::{DMat3, DVec3, Mat3, Vec3};

/// More faces than this no hull has, as in Unity: every contact looks at
/// them.
pub const MAX_FACES: usize = 255;
/// Points nearer to the hull than this part of its size are in it.
const NEAR: f64 = 1e-4;
/// Half as thick as this (m) a flat mesh is.
const THIN: f64 = 0.005;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Face {
    pub normal: Vec3,
    /// How far the plane is from the origin along the normal.
    pub offset: f32,
    /// Anticlockwise, seen from outside.
    pub corners: Vec<Vec3>,
}

/// A convex body around the origin of its frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Hull {
    pub(crate) points: Vec<Vec3>,
    pub(crate) faces: Vec<Face>,
    triangles: Vec<[u32; 3]>,
    volume: f32,
    centre: Vec3,
    /// About the centre, of one kilogram to a cubic metre.
    inertia: Mat3,
    left_out: f32,
}

struct Triangle {
    corners: [usize; 3],
    normal: DVec3,
    offset: f64,
    /// Points in front of it that are not in the hull yet, and the farthest.
    outside: Vec<usize>,
    farthest: (f64, usize),
}

impl Triangle {
    fn new(points: &[DVec3], corners: [usize; 3]) -> Self {
        let [a, b, c] = corners.map(|at| points[at]);
        let normal = (b - a).cross(c - a).normalize_or_zero();
        Self {
            corners,
            normal,
            offset: normal.dot(a),
            outside: Vec::new(),
            farthest: (0.0, usize::MAX),
        }
    }

    fn above(&self, point: DVec3) -> f64 {
        self.normal.dot(point) - self.offset
    }

    fn take(&mut self, at: usize, away: f64) {
        self.outside.push(at);
        if away > self.farthest.0 {
            self.farthest = (away, at);
        }
    }
}

/// The two points farthest apart along an axis, the point farthest from
/// their line, and the one farthest from the plane of the three.
fn first_four(points: &[DVec3], near: f64) -> Option<([usize; 4], DVec3)> {
    let ends = |axis: usize| {
        let by = |a: &usize, b: &usize| points[*a][axis].total_cmp(&points[*b][axis]);
        let all = 0..points.len();
        Some((all.clone().min_by(by)?, all.max_by(by)?))
    };
    let (a, b) = (0..3).filter_map(ends).max_by(|x, y| {
        let long = |ends: &(usize, usize)| points[ends.0].distance_squared(points[ends.1]);
        long(x).total_cmp(&long(y))
    })?;
    let farthest = |far: &dyn Fn(DVec3) -> f64| {
        (0..points.len()).max_by(|x, y| far(points[*x]).total_cmp(&far(points[*y])))
    };
    let along = (points[b] - points[a]).try_normalize()?;
    let from_line = |point: DVec3| (point - points[a]).cross(along).length();
    let c = farthest(&from_line)?;
    if from_line(points[c]) < near {
        return None;
    }
    let normal = (points[b] - points[a])
        .cross(points[c] - points[a])
        .normalize();
    let from_plane = |point: DVec3| (point - points[a]).dot(normal).abs();
    let d = farthest(&from_plane)?;
    if from_plane(points[d]) < near {
        return Some(([a, b, c, c], normal));
    }
    let up = (points[d] - points[a]).dot(normal) > 0.0;
    Some((if up { [a, c, b, d] } else { [a, b, c, d] }, normal))
}

impl Hull {
    /// The hull of the points; of very many the most important ones.
    pub fn new(points: &[Vec3]) -> Result<Self> {
        if points.iter().any(|point| !point.is_finite()) {
            return Err(Error("mesh collider vertices must be finite".into()));
        }
        let mut points: Vec<DVec3> = points.iter().map(|point| point.as_dvec3()).collect();
        points.sort_by(|a, b| {
            let first = a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y));
            first.then(a.z.total_cmp(&b.z))
        });
        points.dedup();
        let mut low = DVec3::INFINITY;
        let mut high = DVec3::NEG_INFINITY;
        for point in &points {
            (low, high) = (low.min(*point), high.max(*point));
        }
        if points.is_empty() {
            return Err(Error("mesh collider has no triangles".into()));
        }
        let near = ((high - low).max_element() * NEAR).max(1e-7);
        let four = match first_four(&points, near.max(THIN * 0.02)) {
            Some((four, _)) if four[2] != four[3] => four,
            Some((_, normal)) => {
                // Flat: a thin plate.
                let plate = points
                    .iter()
                    .flat_map(|point| [*point - normal * THIN, *point + normal * THIN]);
                points = plate.collect();
                let four = first_four(&points, near.min(THIN * 0.5));
                four.map(|four| four.0)
                    .ok_or_else(|| Error("the mesh collider has no volume".into()))?
            }
            None => {
                let (low, high) = (low - THIN, high + THIN);
                points = (0..8)
                    .map(|corner| {
                        DVec3::select(
                            glam::BVec3::new(corner & 1 != 0, corner & 2 != 0, corner & 4 != 0),
                            high,
                            low,
                        )
                    })
                    .collect();
                let four = first_four(&points, THIN * 0.1);
                four.map(|four| four.0)
                    .ok_or_else(|| Error("the mesh collider has no volume".into()))?
            }
        };
        let (triangles, left_out) = grow(&points, four, near);
        Self::finish(&points, &triangles, near, left_out)
    }

    fn finish(points: &[DVec3], triangles: &[Triangle], near: f64, left_out: f64) -> Result<Self> {
        // Only the points used, in the order of the mesh.
        let mut used: Vec<usize> = triangles.iter().flat_map(|t| t.corners).collect();
        used.sort_unstable();
        used.dedup();
        let place = |at: usize| used.binary_search(&at).unwrap_or(0) as u32;
        // Triangles of one plane are one face.
        let mut faces = Vec::new();
        let mut taken = vec![false; triangles.len()];
        for first in 0..triangles.len() {
            if std::mem::replace(&mut taken[first], true) {
                continue;
            }
            let plane = &triangles[first];
            let mut corners: Vec<usize> = plane.corners.to_vec();
            for (at, other) in triangles.iter().enumerate().skip(first + 1) {
                let flat = other.normal.dot(plane.normal) > 0.9999
                    && other
                        .corners
                        .iter()
                        .all(|at| plane.above(points[*at]).abs() < near * 2.0);
                if flat && !taken[at] {
                    taken[at] = true;
                    corners.extend(other.corners);
                }
            }
            corners.sort_unstable();
            corners.dedup();
            let middle = corners.iter().map(|at| points[*at]).sum::<DVec3>() / corners.len() as f64;
            let (u, v) = plane.normal.any_orthonormal_pair();
            corners.sort_by(|a, b| {
                let turn = |at: usize| {
                    let away = points[at] - middle;
                    away.dot(v).atan2(away.dot(u))
                };
                turn(*a).total_cmp(&turn(*b))
            });
            let offset = corners
                .iter()
                .map(|at| points[*at].dot(plane.normal))
                .fold(f64::NEG_INFINITY, f64::max);
            faces.push(Face {
                normal: plane.normal.as_vec3(),
                offset: offset as f32,
                corners: corners.iter().map(|at| points[*at].as_vec3()).collect(),
            });
        }
        // Volume, centre and spread of the mass, by tetrahedra around 0.
        let (mut volume, mut centre, mut spread) = (0.0, DVec3::ZERO, DMat3::ZERO);
        for triangle in triangles {
            let [a, b, c] = triangle.corners.map(|at| points[at]);
            let part = a.dot(b.cross(c)) / 6.0;
            volume += part;
            centre += (a + b + c) * (part / 4.0);
            let outer = |v: DVec3| DMat3::from_cols(v * v.x, v * v.y, v * v.z);
            let sum = outer(a) + outer(b) + outer(c) + outer(a + b + c);
            spread += sum * (part / 20.0);
        }
        if volume <= 1e-12 {
            return Err(Error("the mesh collider has no volume".into()));
        }
        centre /= volume;
        let around = |spread: DMat3| {
            let trace = spread.x_axis.x + spread.y_axis.y + spread.z_axis.z;
            DMat3::from_diagonal(DVec3::splat(trace)) - spread
        };
        let own = DMat3::from_cols(centre * centre.x, centre * centre.y, centre * centre.z);
        let inertia = around(spread + own * -volume);
        Ok(Self {
            points: used.iter().map(|at| points[*at].as_vec3()).collect(),
            faces,
            triangles: triangles.iter().map(|t| t.corners.map(place)).collect(),
            volume: volume as f32,
            centre: centre.as_vec3(),
            inertia: inertia.as_mat3(),
            left_out: left_out as f32,
        })
    }

    pub fn faces(&self) -> usize {
        self.faces.len()
    }

    /// The most by which a point of the mesh is outside the hull (m), when
    /// it would have had too many faces.
    pub fn left_out(&self) -> f32 {
        self.left_out
    }

    pub fn points(&self) -> &[Vec3] {
        &self.points
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// Volume, centre of mass, and inertia about it.
    pub(crate) fn mass(&self) -> (f32, Vec3, Mat3) {
        (self.volume, self.centre, self.inertia)
    }
}

/// Add the farthest point again and again.
fn grow(points: &[DVec3], four: [usize; 4], near: f64) -> (Vec<Triangle>, f64) {
    let [a, b, c, d] = four;
    let mut hull: Vec<Triangle> = [[a, b, c], [a, d, b], [b, d, c], [c, d, a]]
        .map(|corners| Triangle::new(points, corners))
        .into();
    let give = |hull: &mut [Triangle], at: usize| {
        let away = |triangle: &Triangle| triangle.above(points[at]);
        let best = (0..hull.len()).max_by(|a, b| away(&hull[*a]).total_cmp(&away(&hull[*b])));
        if let Some(best) = best {
            let away = away(&hull[best]);
            if away > near {
                hull[best].take(at, away);
            }
        }
    };
    for at in (0..points.len()).filter(|at| !four.contains(at)) {
        give(&mut hull, at);
    }
    loop {
        let farthest = hull
            .iter()
            .map(|triangle| triangle.farthest)
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
            .unwrap_or((0.0, usize::MAX));
        // A point more is two triangles more, at most.
        if farthest.1 == usize::MAX || hull.len() + 2 > MAX_FACES {
            return (hull, farthest.0);
        }
        let point = points[farthest.1];
        let (seen, mut kept): (Vec<_>, Vec<_>) = hull
            .into_iter()
            .partition(|triangle| triangle.above(point) > near * 1e-6);
        let edges = |triangle: &Triangle| {
            let [a, b, c] = triangle.corners;
            [(a, b), (b, c), (c, a)]
        };
        let all: std::collections::BTreeSet<(usize, usize)> = seen.iter().flat_map(edges).collect();
        let rim = all.iter().filter(|(a, b)| !all.contains(&(*b, *a)));
        let from = kept.len();
        kept.extend(rim.map(|(a, b)| Triangle::new(points, [*a, *b, farthest.1])));
        for at in seen.iter().flat_map(|triangle| &triangle.outside) {
            if *at != farthest.1 {
                give(&mut kept[from..], *at);
            }
        }
        hull = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(half: Vec3) -> Vec<Vec3> {
        (0..8)
            .map(|corner| {
                let side = |axis: i32| ((corner >> axis & 1) * 2 - 1) as f32;
                Vec3::new(side(0), side(1), side(2)) * half
            })
            .collect()
    }

    fn ball(rings: usize) -> Vec<Vec3> {
        let mut points = Vec::new();
        for i in 0..=rings {
            let up = std::f32::consts::PI * i as f32 / rings as f32;
            for j in 0..rings * 2 {
                let round = std::f32::consts::PI * j as f32 / rings as f32;
                points.push(Vec3::new(
                    up.sin() * round.cos(),
                    up.cos(),
                    up.sin() * round.sin(),
                ));
            }
        }
        points
    }

    fn holds_all(hull: &Hull, points: &[Vec3], error: f32) {
        for face in &hull.faces {
            for point in points {
                let above = point.dot(face.normal) - face.offset;
                assert!(above <= error, "{above} above");
            }
        }
    }

    #[test]
    fn a_cube_has_six_faces_and_its_mass() {
        let half = Vec3::new(0.5, 1.0, 2.0);
        let mut points = cube(half);
        // Points inside and on the faces are of no interest.
        points.extend(cube(half * 0.5));
        points.extend([Vec3::X * 0.5, Vec3::Y, Vec3::ZERO]);
        let hull = Hull::new(&points).unwrap();
        assert_eq!(hull.faces(), 6);
        assert_eq!(hull.points().len(), 8);
        assert!(hull.faces.iter().all(|face| face.corners.len() == 4));
        holds_all(&hull, &points, 1e-5);
        let (volume, centre, inertia) = hull.mass();
        assert!((volume - 8.0).abs() < 1e-4 && centre.length() < 1e-5);
        let expected = 8.0 / 3.0 * Vec3::new(5.0, 4.25, 1.25);
        let own = Vec3::new(inertia.x_axis.x, inertia.y_axis.y, inertia.z_axis.z);
        assert!((own - expected).length() < 1e-3, "{own} {expected}");
        assert!(inertia.x_axis.y.abs() < 1e-4);
        assert_eq!(hull.left_out(), 0.0);
        // Somewhere else it weighs the same, there.
        let moved: Vec<Vec3> = points.iter().map(|point| *point + Vec3::X * 3.0).collect();
        let (_, centre, inertia) = Hull::new(&moved).unwrap().mass();
        assert!((centre - Vec3::X * 3.0).length() < 1e-4);
        assert!((inertia.y_axis.y - expected.y).abs() < 1e-2);
    }

    #[test]
    fn a_fine_ball_keeps_to_the_limit() {
        let rough = ball(8);
        let hull = Hull::new(&rough).unwrap();
        assert_eq!(hull.left_out(), 0.0);
        holds_all(&hull, &rough, 2e-3);
        let fine = ball(40);
        let hull = Hull::new(&fine).unwrap();
        assert!(hull.faces() <= MAX_FACES);
        let left = hull.left_out();
        assert!(left > 0.0 && left < 0.05, "{left}");
        holds_all(&hull, &fine, left + 1e-4);
        let (volume, ..) = hull.mass();
        let whole = 4.0 / 3.0 * std::f32::consts::PI;
        assert!((volume - whole).abs() < whole * 0.05, "{volume}");
        // The faces are outward and closed: Euler.
        let corners: usize = hull.faces.iter().map(|face| face.corners.len()).sum();
        assert_eq!(hull.points().len() + hull.faces(), corners / 2 + 2);
    }

    #[test]
    fn flat_and_tiny_meshes_are_thin_plates() {
        let square = [
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
        ];
        let hull = Hull::new(&square).unwrap();
        assert_eq!(hull.faces(), 6);
        assert!((hull.mass().0 - 0.04).abs() < 1e-3);
        assert!(Hull::new(&square[..2]).unwrap().mass().0 > 0.0);
        assert!(Hull::new(&square[..1]).unwrap().mass().0 > 0.0);
        assert!(Hull::new(&[]).is_err());
        assert!(Hull::new(&[Vec3::NAN]).is_err());
    }
}
