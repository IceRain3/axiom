//! What the solver remembers from step to step: how hard bodies pushed each
//! other, and the heaps that fell asleep.
//!
//! A heap that lies still is not solved any more. It is looked at every
//! step only to see that nothing about it changed: its bodies, and all that
//! touches it, are as they were. Any difference (a push, a new speed, a
//! support that moved or is gone) wakes the whole heap.
use crate::joint3d::{Joint3d, Pushed};
use crate::shapes::{self, Shapes, TriMesh};
use crate::{Body3d, ASLEEP};
use axiom_runtime::IdMap;
use glam::Vec3;
use std::sync::Arc;

/// Not in a sleeping heap.
pub(crate) const AWAKE: u32 = u32::MAX;

/// How hard two colliders pushed each other, point by point.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held {
    /// Entities of the colliders.
    pub pair: (u32, u32),
    /// Along `pair.0` → `pair.1`.
    pub normal: Vec3,
    /// From the centre of the first body.
    pub place: Vec3,
    pub push: f32,
    pub tangent: Vec3,
}

/// A body as it was when the heap fell asleep.
#[derive(Debug, Clone)]
struct Seen {
    id: u32,
    at: usize,
    body: Body3d,
    mesh: Option<Arc<TriMesh>>,
}

#[derive(Debug, Clone)]
struct Heap {
    members: Vec<Seen>,
    /// What touches them and does not sleep with them.
    around: Vec<Seen>,
    held: Vec<Held>,
    /// The joints of the members and their components, by these.
    joints: Vec<(u32, Joint3d)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Memory {
    /// How long boxes have swayed about which place.
    pub(crate) sways: axiom_runtime::IdMap<(u8, glam::Vec3)>,
    heaps: Vec<Heap>,
    /// Of the last step, by pair.
    held: Vec<Held>,
    /// What the limits of joints pushed with in it.
    pushed: Vec<Pushed>,
}

/// The entities of the bodies, and where one is after others came and went.
struct Places<'a> {
    ids: &'a [u32],
    by_id: Option<IdMap<usize>>,
}

impl Places<'_> {
    fn of(&mut self, seen: &Seen) -> Option<usize> {
        if self.ids.get(seen.at) == Some(&seen.id) {
            return Some(seen.at);
        }
        let ids = self.ids;
        let by_id = self
            .by_id
            .get_or_insert_with(|| ids.iter().enumerate().map(|(at, id)| (*id, at)).collect());
        by_id.get(&seen.id).copied()
    }
}

impl Seen {
    fn new(at: usize, ids: &[u32], bodies: &[Body3d], shapes: &Shapes) -> Self {
        Self {
            id: ids[at],
            at,
            body: bodies[at],
            mesh: shapes.shared(bodies[at].mesh),
        }
    }

    fn same(&mut self, places: &mut Places, bodies: &[Body3d], shapes: &Shapes) -> bool {
        let Some(at) = places.of(self) else {
            return false;
        };
        self.at = at;
        let mesh = match &self.mesh {
            Some(mesh) => shapes
                .shared(self.body.mesh)
                .is_some_and(|now| Arc::ptr_eq(&now, mesh)),
            None => true,
        };
        mesh && bodies[at] == self.body
    }
}

impl Memory {
    /// Wake the heaps something happened to; returns the heap of every body.
    pub(crate) fn begin(
        &mut self,
        ids: &[u32],
        bodies: &mut [Body3d],
        shapes: &Shapes,
    ) -> Vec<u32> {
        let mut places = Places { ids, by_id: None };
        let mut woken = Vec::new();
        self.heaps.retain_mut(|heap| {
            let mut all = heap.members.iter_mut().chain(&mut heap.around);
            let same = all.all(|seen| seen.same(&mut places, bodies, shapes));
            if !same {
                woken.push(Heap {
                    members: std::mem::take(&mut heap.members),
                    around: Vec::new(),
                    held: std::mem::take(&mut heap.held),
                    joints: Vec::new(),
                });
            }
            same
        });
        for heap in woken {
            for member in &heap.members {
                if let Some(at) = places.of(member) {
                    bodies[at].rest = 0;
                }
            }
            self.held.extend(heap.held);
        }
        let mut heap_of = vec![AWAKE; bodies.len()];
        for (index, heap) in self.heaps.iter().enumerate() {
            for member in &heap.members {
                heap_of[member.at] = index as u32;
            }
        }
        for (body, heap) in bodies.iter_mut().zip(&heap_of) {
            if body.rest > ASLEEP && *heap == AWAKE {
                // Nobody remembers its heap: it finds it again.
                body.rest = ASLEEP;
            }
        }
        heap_of
    }

    /// Wake heaps by number.
    pub(crate) fn wake(&mut self, wanted: &[bool], bodies: &mut [Body3d], heap_of: &mut [u32]) {
        let mut kept = Vec::new();
        for (heap, wanted) in std::mem::take(&mut self.heaps).into_iter().zip(wanted) {
            if !wanted {
                for member in &heap.members {
                    heap_of[member.at] = kept.len() as u32;
                }
                kept.push(heap);
                continue;
            }
            for member in &heap.members {
                heap_of[member.at] = AWAKE;
                bodies[member.at].rest = 0;
            }
            self.held.extend(heap.held);
        }
        self.heaps = kept;
    }

    /// Whether the joints of a heap are others than when it fell asleep.
    pub(crate) fn joined_anew(&self, heap: usize, joints: &[(u32, Joint3d)]) -> bool {
        self.heaps[heap].joints != joints
    }

    pub(crate) fn sleeping(&self) -> usize {
        self.heaps.len()
    }

    /// Whether an entity touched the heap when it fell asleep.
    pub(crate) fn knows(&self, heap: u32, id: u32) -> bool {
        self.heaps[heap as usize]
            .around
            .iter()
            .any(|seen| seen.id == id)
    }

    /// Bodies (with their parts) and what touches them sleep from now on.
    pub(crate) fn sleep(
        &mut self,
        members: &[usize],
        around: &[usize],
        (held, joints): (Vec<Held>, Vec<(u32, Joint3d)>),
        (ids, bodies, shapes): (&[u32], &[Body3d], &Shapes),
    ) {
        let see = |list: &[usize]| {
            list.iter()
                .map(|at| Seen::new(*at, ids, bodies, shapes))
                .collect()
        };
        self.heaps.push(Heap {
            members: see(members),
            around: see(around),
            held,
            joints,
        });
    }

    /// What the limits of joints pushed with in the last step.
    pub(crate) fn pushed(&mut self) -> &mut Vec<Pushed> {
        &mut self.pushed
    }

    /// The pushes of the last step, by pair.
    pub(crate) fn take_held(&mut self) -> Vec<Held> {
        let mut held = std::mem::take(&mut self.held);
        held.sort_by_key(|held| held.pair);
        held
    }

    pub(crate) fn set_held(&mut self, held: Vec<Held>) {
        self.held = held;
    }
}

/// Whether two colliders are within `gap` of each other, whatever they are.
pub(crate) fn meet(a: &Body3d, b: &Body3d, shapes: &Shapes, gap: f32) -> bool {
    shapes::contact(a, b, shapes, gap).is_some()
}
