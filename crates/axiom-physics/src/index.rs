//! Where the bodies are: a tree of boxes over all of them, so that what is
//! near a place is found without looking at the rest. It is kept with the
//! body component and brought up to date with the bodies that changed.
use crate::{geometry, Body3d, BODY_COMPONENT};
use axiom_core::Result;
use axiom_runtime::{Changes, Column, World};
use glam::{DVec3, Vec3, Vec3A};

const NONE: u32 = u32::MAX;
/// How far (m) a body that moved may go before its place in the tree is
/// looked for again.
const ROOM: f32 = 0.15;
/// How long (s) a place is to do for a body in a step that goes on as it
/// does, and how far (m) at most.
const AHEAD: f32 = 0.08;
const MOST_AHEAD: f32 = 2.0;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    pub(crate) min: Vec3,
    pub(crate) max: Vec3,
}

impl Bounds {
    pub(crate) fn around(centre: Vec3, half: Vec3) -> Self {
        Self {
            min: centre - half,
            max: centre + half,
        }
    }

    pub(crate) fn grown(self, by: f32) -> Self {
        // The rest is for rounding far from the origin.
        let far = self.min.abs().max(self.max.abs()).max_element();
        let by = Vec3::splat(by + far * 1e-6);
        Self {
            min: self.min - by,
            max: self.max + by,
        }
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn contains(&self, other: &Self) -> bool {
        self.min.cmple(other.min).all() && self.max.cmpge(other.max).all()
    }

    fn meets(&self, other: &Self) -> bool {
        self.min.cmple(other.max).all() && self.max.cmpge(other.min).all()
    }

    fn area(&self) -> f32 {
        let size = self.max - self.min;
        size.x * size.y + size.y * size.z + size.z * size.x
    }
}

/// A ray as the tree looks at it: in numbers of half the size, several at
/// once. Boxes are grown by more than that is wrong by.
struct Line {
    origin: Vec3A,
    inverse: Vec3A,
    radius: Vec3A,
}

impl Line {
    fn new(origin: DVec3, dir: DVec3, radius: f64) -> Self {
        // What does not go along an axis never leaves its slab, or never is
        // in it: a tiny number says the same without a case of its own.
        let along = dir.to_array().map(|part| {
            let part = part as f32;
            if part.abs() < 1e-25 {
                1e-25f32.copysign(part)
            } else {
                part
            }
        });
        Self {
            origin: origin.as_vec3a(),
            inverse: Vec3A::from_array(along).recip(),
            radius: Vec3A::splat(radius as f32),
        }
    }

    /// Where it enters a box grown by the radius, if it does before `limit`.
    #[inline(always)]
    fn entry(&self, bounds: &Bounds, limit: f32) -> Option<f32> {
        let a = (Vec3A::from(bounds.min) - self.radius - self.origin) * self.inverse;
        let b = (Vec3A::from(bounds.max) + self.radius - self.origin) * self.inverse;
        let enter = a.min(b).max_element().max(0.0);
        let exit = a.max(b).min_element().min(limit);
        (enter <= exit).then_some(enter)
    }
}

#[derive(Debug, Clone, Copy)]
struct Node {
    bounds: Bounds,
    parent: u32,
    /// Both NONE in a leaf.
    children: [u32; 2],
    /// The body of a leaf.
    body: u32,
}

/// Boxes in a binary tree, each around those below it.
#[derive(Debug)]
struct Tree {
    nodes: Vec<Node>,
    free: Vec<u32>,
    root: u32,
}

impl Default for Tree {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            root: NONE,
        }
    }
}

/// Nodes still to be looked at: in a tree of any use there are few.
struct Open {
    first: [(f32, u32); 48],
    count: usize,
    more: Vec<(f32, u32)>,
}

impl Default for Open {
    fn default() -> Self {
        Self {
            first: [(0.0, NONE); 48],
            count: 0,
            more: Vec::new(),
        }
    }
}

impl Open {
    #[inline(always)]
    fn push(&mut self, node: (f32, u32)) {
        if let Some(place) = self.first.get_mut(self.count) {
            *place = node;
            self.count += 1;
        } else {
            self.more.push(node);
        }
    }

    #[inline(always)]
    fn pop(&mut self) -> Option<(f32, u32)> {
        if let Some(node) = self.more.pop() {
            return Some(node);
        }
        self.count = self.count.checked_sub(1)?;
        Some(self.first[self.count])
    }
}

impl Tree {
    fn node(&mut self, node: Node) -> u32 {
        if let Some(at) = self.free.pop() {
            self.nodes[at as usize] = node;
            return at;
        }
        self.nodes.push(node);
        self.nodes.len() as u32 - 1
    }

    fn leaf(&mut self, body: u32, bounds: Bounds) -> u32 {
        self.node(Node {
            bounds,
            parent: NONE,
            children: [NONE; 2],
            body,
        })
    }

    fn replace(&mut self, parent: u32, old: u32, new: u32) {
        if new != NONE {
            self.nodes[new as usize].parent = parent;
        }
        if parent == NONE {
            self.root = new;
            return;
        }
        for child in &mut self.nodes[parent as usize].children {
            if *child == old {
                *child = new;
            }
        }
    }

    /// A tree over many leaves at once: halves of them by place.
    fn build(&mut self, leaves: &mut [(u32, Bounds, u32)]) -> u32 {
        match leaves {
            [] => return NONE,
            [(leaf, ..)] => return *leaf,
            _ => {}
        }
        let centre = |leaf: &(u32, Bounds, u32)| leaf.1.min + leaf.1.max;
        let first = centre(&leaves[0]);
        let (min, max) = leaves.iter().fold((first, first), |(min, max), leaf| {
            (min.min(centre(leaf)), max.max(centre(leaf)))
        });
        let size = max - min;
        let axis = usize::from(size.y > size.x);
        let axis = if size.z > size[axis] { 2 } else { axis };
        let half = leaves.len() / 2;
        leaves.select_nth_unstable_by(half, |a, b| {
            centre(a)[axis]
                .total_cmp(&centre(b)[axis])
                .then(a.2.cmp(&b.2))
        });
        let (left, right) = leaves.split_at_mut(half);
        let children = [self.build(left), self.build(right)];
        let [a, b] = children.map(|child| self.nodes[child as usize].bounds);
        let node = self.node(Node {
            bounds: a.union(b),
            parent: NONE,
            children,
            body: NONE,
        });
        for child in children {
            self.nodes[child as usize].parent = node;
        }
        node
    }

    fn insert(&mut self, leaf: u32) {
        if self.root == NONE {
            self.root = leaf;
            self.nodes[leaf as usize].parent = NONE;
            return;
        }
        let bounds = self.nodes[leaf as usize].bounds;
        // Down to where the boxes grow the least.
        let mut at = self.root;
        loop {
            let node = self.nodes[at as usize];
            if node.body != NONE {
                break;
            }
            let joined = node.bounds.union(bounds).area();
            // What goes further down makes this box grow as well.
            let grown = joined - node.bounds.area();
            let costs = node.children.map(|child| {
                let child = &self.nodes[child as usize];
                let joined = child.bounds.union(bounds).area();
                if child.body == NONE {
                    joined - child.bounds.area() + grown
                } else {
                    joined + grown
                }
            });
            if joined < costs[0].min(costs[1]) {
                break;
            }
            at = node.children[usize::from(costs[1] < costs[0])];
        }
        let beside = self.nodes[at as usize];
        let parent = self.node(Node {
            bounds: beside.bounds.union(bounds),
            parent: beside.parent,
            children: [at, leaf],
            body: NONE,
        });
        self.replace(beside.parent, at, parent);
        self.nodes[at as usize].parent = parent;
        self.nodes[leaf as usize].parent = parent;
        self.refit(beside.parent);
    }

    fn remove(&mut self, leaf: u32) {
        let parent = self.nodes[leaf as usize].parent;
        if parent == NONE {
            self.root = NONE;
            return;
        }
        let Node {
            children,
            parent: above,
            ..
        } = self.nodes[parent as usize];
        let sibling = children[usize::from(children[0] == leaf)];
        self.replace(above, parent, sibling);
        self.free.push(parent);
        self.refit(above);
    }

    /// Fit the boxes from `at` up, and swap a child with a grandchild where
    /// that makes them smaller, so that the tree stays good.
    fn refit(&mut self, mut at: u32) {
        while at != NONE {
            let children = self.nodes[at as usize].children;
            let mut best = (0.0, None);
            for side in 0..2 {
                let (moved, low) = (children[side], children[1 - side]);
                let below = self.nodes[low as usize];
                if below.body != NONE {
                    continue;
                }
                for inner in 0..2 {
                    let stays = below.children[1 - inner];
                    let joined = self.nodes[moved as usize]
                        .bounds
                        .union(self.nodes[stays as usize].bounds);
                    let gain = below.bounds.area() - joined.area();
                    if gain > best.0 {
                        best = (gain, Some((side, inner, joined)));
                    }
                }
            }
            if let (_, Some((side, inner, joined))) = best {
                let (moved, low) = (children[side], children[1 - side]);
                let raised = self.nodes[low as usize].children[inner];
                self.nodes[low as usize].children[inner] = moved;
                self.nodes[low as usize].bounds = joined;
                self.nodes[moved as usize].parent = low;
                self.nodes[at as usize].children[side] = raised;
                self.nodes[raised as usize].parent = at;
            }
            let [a, b] = self.nodes[at as usize]
                .children
                .map(|child| self.nodes[child as usize].bounds);
            let node = &mut self.nodes[at as usize];
            node.bounds = a.union(b);
            at = node.parent;
        }
    }

    fn each(&self, bounds: &Bounds, mut visit: impl FnMut(usize)) {
        let mut open = Vec::with_capacity(64);
        open.push(self.root);
        while let Some(at) = open.pop() {
            let Some(node) = self.nodes.get(at as usize) else {
                continue;
            };
            if !node.bounds.meets(bounds) {
                continue;
            }
            if node.body == NONE {
                open.extend(node.children);
            } else {
                visit(node.body as usize);
            }
        }
    }

    /// The bodies whose boxes a ball of `radius` meets on its way, about
    /// the nearest first; `visit` tells how far the rest still matters.
    fn cast(
        &self,
        origin: DVec3,
        dir: DVec3,
        mut limit: f64,
        radius: f64,
        mut visit: impl FnMut(usize) -> f64,
    ) {
        let line = Line::new(origin, dir, radius);
        // Rounded up: what is just before the limit is looked at.
        let near = |limit: f64| limit as f32 * (1.0 + 1e-6);
        let mut open = Open::default();
        open.push((0.0, self.root));
        while let Some((enter, at)) = open.pop() {
            let most = near(limit);
            let Some(node) = self.nodes.get(at as usize).filter(|_| enter <= most) else {
                continue;
            };
            if node.body != NONE {
                limit = limit.min(visit(node.body as usize));
                continue;
            }
            let [a, b] = node.children;
            let x = line.entry(&self.nodes[a as usize].bounds, most);
            let y = line.entry(&self.nodes[b as usize].bounds, most);
            // The nearer one is taken first.
            match (x, y) {
                (Some(x), Some(y)) if y < x => {
                    open.push((x, a));
                    open.push((y, b));
                }
                (Some(x), Some(y)) => {
                    open.push((y, b));
                    open.push((x, a));
                }
                (Some(x), None) => open.push((x, a)),
                (None, Some(y)) => open.push((y, b)),
                (None, None) => {}
            }
        }
    }
}

/// What decides where the box around a body is.
type Pose = (
    [f32; 3],
    [f32; 3],
    Option<[f32; 4]>,
    crate::ColliderShape,
    crate::CollisionFilter,
    bool,
);

fn pose(body: &Body3d) -> Pose {
    let turn = body.angular.map(|angular| angular.orientation);
    (
        body.position,
        body.half_extents,
        turn,
        body.shape,
        body.collision,
        body.trigger,
    )
}

fn moves(body: &Body3d) -> bool {
    body.inverse_mass > 0.0 || body.kinematic
}

/// Pairs of near bodies, and which bodies they were looked for.
type Kept = (Vec<(u32, u32)>, Vec<bool>);

/// All bodies by place.
#[derive(Debug, Default)]
pub(crate) struct BodyIndex {
    tree: Tree,
    /// By dense index: what the leaf was made for, and the leaf (NONE for a
    /// body whose numbers broke down: it touches nobody).
    places: Vec<(Pose, u32, bool)>,
    /// Half sizes of the boxes around the bodies.
    pub(crate) extents: Vec<Vec3>,
    /// The bodies with mass and the kinematic ones, by dense index.
    pub(crate) movers: Vec<usize>,
    /// Those changed from outside since a step asked for them.
    changed: Vec<usize>,
    /// Whose boxes in the tree are others since the pairs below were found.
    replaced: Vec<usize>,
    /// Pairs whose boxes met at the end of the last step, and the bodies
    /// they were looked for; None after places were given anew.
    pub(crate) kept: Option<Kept>,
}

impl BodyIndex {
    pub(crate) fn sync(&mut self, bodies: &[Body3d], changes: &Changes) {
        for at in (bodies.len()..self.places.len()).rev() {
            self.take_out(at);
            self.kept = None;
        }
        let known = self.places.len().min(bodies.len());
        self.places.truncate(known);
        self.extents.truncate(known);
        let mut listed = self.movers.last().is_none_or(|last| *last < known);
        if bodies.len() - known > 32 && bodies.len() > known * 2 {
            // Mostly new ones: all at once.
            self.rebuild(bodies);
            listed = false;
        } else {
            for body in &bodies[known..] {
                self.extents.push(Vec3::ZERO);
                self.places.push((pose(body), NONE, false));
                let at = self.places.len() - 1;
                listed &= !self.look(at, body, true);
            }
            if changes.all {
                for (at, body) in bodies[..known].iter().enumerate() {
                    listed &= !self.look(at, body, false);
                }
            } else {
                for &at in changes.places.iter().filter(|at| **at < known) {
                    listed &= !self.look(at, &bodies[at], false);
                }
            }
        }
        if !listed {
            self.movers.clear();
            let places = self.places.iter().enumerate();
            self.movers
                .extend(places.filter(|(_, place)| place.2).map(|(at, _)| at));
        }
    }

    fn rebuild(&mut self, bodies: &[Body3d]) {
        self.tree = Tree::default();
        self.places.clear();
        self.extents.clear();
        let mut leaves = Vec::with_capacity(bodies.len());
        for (at, body) in bodies.iter().enumerate() {
            let extents = geometry::world_extents(body);
            self.extents.push(extents);
            let leaf = bounds(body, extents).map_or(NONE, |bounds| {
                let bounds = bounds.grown(if moves(body) { ROOM } else { 0.0 });
                let leaf = self.tree.leaf(at as u32, bounds);
                leaves.push((leaf, bounds, at as u32));
                leaf
            });
            self.places.push((pose(body), leaf, moves(body)));
        }
        self.changed = (0..bodies.len()).collect();
        self.kept = None;
        self.tree.root = self.tree.build(&mut leaves);
    }

    fn take_out(&mut self, at: usize) {
        let leaf = std::mem::replace(&mut self.places[at].1, NONE);
        if leaf != NONE {
            self.tree.remove(leaf);
            self.tree.free.push(leaf);
        }
    }

    /// Look at a body again; tells whether it became or ceased to be one of
    /// the `movers`.
    fn look(&mut self, at: usize, body: &Body3d, new: bool) -> bool {
        let moves = moves(body);
        let other = std::mem::replace(&mut self.places[at].2, moves) != moves;
        if new || other || self.places[at].0 != pose(body) {
            self.changed.push(at);
            self.follow(at, body, 0.0);
        }
        other
    }

    pub(crate) fn take_replaced(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.replaced)
    }

    /// The bodies that are new, moved or otherwise changed since this was
    /// asked last, not by a step.
    pub(crate) fn take_changed(&mut self) -> Vec<usize> {
        let mut changed = std::mem::take(&mut self.changed);
        changed.sort_unstable();
        changed.dedup();
        changed.retain(|at| *at < self.places.len());
        changed
    }

    /// Take in where a body is now, with `room` around it; tells whether it
    /// left the box it had in the tree.
    pub(crate) fn follow(&mut self, at: usize, body: &Body3d, room: f32) -> bool {
        let pose = pose(body);
        let old = std::mem::replace(&mut self.places[at].0, pose);
        // Most only went somewhere else.
        if (old.1, old.2, old.3) != (pose.1, pose.2, pose.3) || self.places[at].1 == NONE {
            self.extents[at] = geometry::world_extents(body);
        }
        let extents = self.extents[at];
        let Some(bounds) = bounds(body, extents) else {
            let had = self.places[at].1 != NONE;
            self.take_out(at);
            if had {
                self.replaced.push(at);
            }
            return had;
        };
        let bounds = bounds.grown(room);
        // A fast one gets a box for some steps, not anew in each.
        let wide = bounds.grown(ROOM);
        let way = Vec3::from_array(body.velocity) * if room > 0.0 { AHEAD } else { 0.0 };
        let way = if way.is_finite() {
            way.clamp(Vec3::splat(-MOST_AHEAD), Vec3::splat(MOST_AHEAD))
        } else {
            Vec3::ZERO
        };
        let wide = wide.union(Bounds {
            min: wide.min + way,
            max: wide.max + way,
        });
        let leaf = self.places[at].1;
        if leaf != NONE {
            let kept = &self.tree.nodes[leaf as usize].bounds;
            // Not far too big for it either, after it shrank.
            if kept.contains(&bounds) && kept.area() <= 4.0 * wide.area() {
                return false;
            }
        }
        self.take_out(at);
        let leaf = self.tree.leaf(at as u32, wide);
        self.tree.insert(leaf);
        self.places[at].1 = leaf;
        self.replaced.push(at);
        true
    }

    /// The box a body has in the tree: around it, with some room.
    pub(crate) fn room(&self, at: usize) -> Option<Bounds> {
        let leaf = self.tree.nodes.get(self.places[at].1 as usize)?;
        Some(leaf.bounds)
    }

    /// Dense indices of the bodies whose boxes may meet `bounds`, in no
    /// order that means anything.
    pub(crate) fn each(&self, bounds: &Bounds, visit: impl FnMut(usize)) {
        self.tree.each(bounds, visit);
    }

    /// The same in dense order.
    pub(crate) fn near(&self, bounds: &Bounds, found: &mut Vec<usize>) {
        found.clear();
        self.each(bounds, |at| found.push(at));
        found.sort_unstable();
    }

    /// See [`Tree::cast`].
    pub(crate) fn cast(
        &self,
        origin: DVec3,
        dir: DVec3,
        limit: f64,
        radius: f64,
        visit: impl FnMut(usize) -> f64,
    ) {
        let far = origin.abs().max_element() + limit;
        let radius = radius + 2e-3 + far * 1e-6;
        self.tree.cast(origin, dir, limit, radius, visit);
    }
}

fn bounds(body: &Body3d, extents: Vec3) -> Option<Bounds> {
    if body.shape == crate::ColliderShape::None {
        return None;
    }
    let bounds = Bounds::around(Vec3::from_array(body.position), extents);
    (bounds.min.is_finite() && bounds.max.is_finite()).then_some(bounds)
}

/// The index of the bodies of a world as they are now.
pub(crate) fn with<R>(
    world: &World,
    read: impl FnOnce(&BodyIndex, &Column<Body3d>) -> R,
) -> Result<R> {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
    Ok(
        bodies.derived(|index: &mut BodyIndex, changes, bodies: &Column<Body3d>| {
            index.sync(bodies.values(), changes);
            read(index, bodies)
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random and are the same every time.
    fn numbers() -> impl FnMut() -> f32 {
        let mut seed = 7u32;
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 10_000) as f32 / 10_000.0
        }
    }

    fn check(index: &BodyIndex, bodies: &[Body3d], next: &mut impl FnMut() -> f32) {
        for _ in 0..20 {
            let centre = Vec3::new(next(), next(), next()) * 100.0;
            let bounds = Bounds::around(centre, Vec3::splat(1.0 + next() * 15.0));
            let mut found = Vec::new();
            index.near(&bounds, &mut found);
            for (at, body) in bodies.iter().enumerate() {
                let around = super::bounds(body, geometry::world_extents(body));
                if around.is_some_and(|around| around.meets(&bounds)) {
                    assert!(found.binary_search(&at).is_ok(), "body {at} is not found");
                }
            }
            assert!(found.iter().all(|at| *at < bodies.len()));
            let dir = (Vec3::new(next(), next(), next()) - 0.5).as_dvec3();
            let dir = dir.normalize();
            let mut met = Vec::new();
            index.cast(centre.as_dvec3(), dir, 50.0, 0.5, |at| {
                met.push(at);
                50.0
            });
            for (at, body) in bodies.iter().enumerate() {
                let around = super::bounds(body, geometry::world_extents(body));
                let line = Line::new(centre.as_dvec3(), dir, 0.5);
                let hit = around.and_then(|around| line.entry(&around, 50.0));
                assert!(hit.is_none() || met.contains(&at), "body {at} is not met");
            }
        }
        let movers: Vec<usize> = (0..bodies.len()).filter(|at| moves(&bodies[*at])).collect();
        assert_eq!(index.movers, movers);
    }

    #[test]
    fn bodies_are_found_after_any_change() {
        let mut next = numbers();
        let mut index = BodyIndex::default();
        let mut bodies: Vec<Body3d> = Vec::new();
        let body = |next: &mut dyn FnMut() -> f32| {
            let at = [next() * 100.0, next() * 100.0, next() * 100.0];
            let size = [0.1 + next() * 4.0, 0.1 + next(), 0.1 + next() * 2.0];
            if next() < 0.3 {
                Body3d::rotating_box(at, size)
            } else {
                Body3d::fixed(at, size)
            }
        };
        for round in 0..60 {
            let mut changes = Changes::default();
            for _ in 0..(next() * 40.0) as usize {
                changes.places.push(bodies.len());
                bodies.push(body(&mut next));
            }
            for _ in 0..(next() * 25.0) as usize {
                if bodies.is_empty() {
                    break;
                }
                let at = (next() * bodies.len() as f32) as usize;
                changes.places.push(at);
                match (next() * 4.0) as u32 {
                    0 => drop(bodies.swap_remove(at)),
                    1 => bodies[at] = body(&mut next),
                    2 => bodies[at].position[0] += next() * 0.3,
                    _ => bodies[at].inverse_mass = 1.0 - bodies[at].inverse_mass.min(1.0),
                }
            }
            if round % 7 == 3 {
                for body in &mut bodies {
                    body.position[1] += 0.2;
                }
                changes = Changes {
                    all: true,
                    places: Vec::new(),
                };
            }
            index.sync(&bodies, &changes);
            check(&index, &bodies, &mut next);
        }
    }

    #[test]
    fn a_broken_body_is_nowhere_and_comes_back() {
        let mut bodies = vec![Body3d::fixed([0.0; 3], [1.0; 3]); 3];
        let mut index = BodyIndex::default();
        let changed = |at| Changes {
            all: false,
            places: vec![at],
        };
        let found = |index: &BodyIndex| {
            let mut found = Vec::new();
            index.near(&Bounds::around(Vec3::ZERO, Vec3::ONE), &mut found);
            found
        };
        index.sync(&bodies, &Changes::default());
        assert_eq!(found(&index), [0, 1, 2]);
        bodies[1].position[2] = f32::NAN;
        index.sync(&bodies, &changed(1));
        assert_eq!(found(&index), [0, 2]);
        bodies[1].position[2] = 0.0;
        index.sync(&bodies, &changed(1));
        assert_eq!(found(&index), [0, 1, 2]);
    }
}
