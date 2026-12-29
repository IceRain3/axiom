//! Components a scene has a limited number of. What counts are the objects
//! in the game: copies of prefabs waiting for their turn do not.
use crate::stage::Stage;
use axiom_core::{Error, Result};
use std::collections::BTreeMap;

/// Prepared copies have ids from here on; no scene reaches them.
pub const STOCK_IDS: u32 = 1_000_000_000;

/// Components of a limited kind on one object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limited {
    /// As the Console calls many of them.
    pub title: &'static str,
    pub limit: usize,
    pub count: usize,
}

/// What does not fit into the game any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Over {
    pub title: &'static str,
    pub limit: usize,
    pub live: usize,
    pub more: usize,
}

/// How many of these objects are of the scene itself.
pub fn of_the_scene<'a>(ids: impl IntoIterator<Item = &'a u32>) -> usize {
    ids.into_iter().filter(|id| **id < STOCK_IDS).count()
}

/// An error when a scene has more than the limit.
pub fn check(title: &str, limit: usize, count: usize) -> Result<()> {
    if count > limit {
        return Err(Error(format!(
            "a scene can have at most {limit} {title}, this one has {count}: remove some, or make them while the game runs"
        )));
    }
    Ok(())
}

/// Limited components of many objects.
#[derive(Clone, Debug, Default)]
pub(crate) struct Census {
    of: BTreeMap<u32, Vec<Limited>>,
    /// Those that wait and those in the game together.
    whole: BTreeMap<&'static str, usize>,
}

impl Census {
    pub fn new(of: BTreeMap<u32, Vec<Limited>>) -> Self {
        let mut census = Self::default();
        census.join(Self {
            of,
            whole: BTreeMap::new(),
        });
        census
    }

    pub fn join(&mut self, other: Self) {
        for (node, all) in other.of {
            self.set(node, all);
        }
    }

    pub fn get(&self, node: u32) -> &[Limited] {
        self.of.get(&node).map_or(&[], Vec::as_slice)
    }

    /// Returns what the object had.
    pub fn set(&mut self, node: u32, all: Vec<Limited>) -> Vec<Limited> {
        for own in &all {
            *self.whole.entry(own.title).or_default() += own.count;
        }
        let before = if all.is_empty() {
            self.of.remove(&node)
        } else {
            self.of.insert(node, all)
        };
        let before = before.unwrap_or_default();
        for own in &before {
            if let Some(whole) = self.whole.get_mut(own.title) {
                *whole -= own.count;
            }
        }
        before
    }
}

impl Stage {
    /// How many components of a kind the game has, without those on `but`.
    fn live_count(&self, title: &str, but: Option<u32>) -> usize {
        let mut live = 0;
        for (node, all) in &self.census.of {
            let count: usize = all
                .iter()
                .filter(|own| own.title == title)
                .map(|own| own.count)
                .sum();
            if count == 0 || Some(*node) == but {
                continue;
            }
            let there = self.index.get(node);
            if there.is_some_and(|&at| !self.in_stock(at) && !self.destroyed(at)) {
                live += count;
            }
        }
        live
    }

    /// What one more instance of a pool has of the limited components, by
    /// kind: how many and the limit.
    fn needs(&self, path: &str) -> BTreeMap<&'static str, (usize, usize)> {
        let mut needs = BTreeMap::new();
        let pool = self.pools.iter().find(|pool| pool.path == path);
        let Some(pool) = pool else { return needs };
        let instance = pool.free.last().copied().unwrap_or(0);
        for &at in pool.instances.get(instance).into_iter().flatten() {
            for own in self.census.get(self.objects[at].node) {
                let need = needs.entry(own.title).or_insert((0, own.limit));
                need.0 += own.count;
            }
        }
        needs
    }

    /// The limit one more instance would pass.
    pub fn over_limit(&self, path: &str) -> Option<Over> {
        self.needs(path)
            .into_iter()
            .find_map(|(title, (more, limit))| {
                // All together fit: nothing has to be counted.
                if self.census.whole.get(title).copied().unwrap_or(0) + more <= limit {
                    return None;
                }
                let live = self.live_count(title, None);
                (live + more > limit).then_some(Over {
                    title,
                    limit,
                    live,
                    more,
                })
            })
    }

    /// How many more instances the limits allow.
    pub fn limited_room(&self, path: &str) -> usize {
        let needs = self.needs(path).into_iter();
        needs
            .map(|(title, (more, limit))| {
                limit.saturating_sub(self.live_count(title, None)) / more.max(1)
            })
            .min()
            .unwrap_or(usize::MAX)
    }

    /// Whether an object may have these components instead of its own.
    pub fn may_have(&self, node: u32, all: &[Limited]) -> Result<()> {
        for own in all {
            let before = self.census.get(node).iter();
            let before = before.filter(|other| other.title == own.title);
            if own.count <= before.map(|other| other.count).sum() {
                continue;
            }
            let live = self.live_count(own.title, Some(node));
            if live + own.count > own.limit {
                return Err(Error(format!(
                    "the game has {live} {} of at most {}: destroy some first",
                    own.title, own.limit
                )));
            }
        }
        Ok(())
    }
}

/// The settings of a component within their limits; the error names the
/// first that is not, as scripts call it.
pub fn within(component: &str, fields: &[(&str, &[f32], f32, f32)]) -> Result<()> {
    for (field, values, low, high) in fields {
        if let Some(value) = values.iter().find(|value| !(*low..=*high).contains(*value)) {
            return Err(Error(format!(
                "{field} of {component} is from {low} to {high}, not {value}"
            )));
        }
    }
    Ok(())
}

/// Two settings of which one is not above the other.
pub fn ordered(component: &str, low: (&str, f32), high: (&str, f32)) -> Result<()> {
    if low.1 > high.1 {
        return Err(Error(format!(
            "{} of {component} is {}, more than {}, {}",
            low.0, low.1, high.0, high.1
        )));
    }
    Ok(())
}
