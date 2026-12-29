//! Values inside `ctx.state`, `ctx.fields` and `ctx.globals`, in place.
//!
//! `ctx.state` is a map of its own: `let s = ctx.state` copies it, and the
//! copy does not change with the original. `ctx.state.slots[2].hp` needs no
//! copy of the map, nor of the list in it, but the script language takes the
//! map first, a value of it then, and so on. So where a script goes on to a
//! value at once, the name is another one of the same length (lines and
//! columns stay): `stat3` stands for the place itself, which leads on
//! through lists and maps for three steps and is a value then. A script
//! never holds a place: something always follows.
use crate::behaviors::{check_map, check_name, weigh, MAX_STATE_ENTRIES};
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell, Host};
use crate::script_math::{fail, Outcome};
use rhai::{Array, Dynamic, Engine, EvalAltResult, ImmutableString, Map, NativeCallContext};
use rhai::{Position, INT};

/// What scripts write, and the name of its place before the steps.
const PLACES: [(&str, &str); 3] = [
    ("state", "stat"),
    ("fields", "field"),
    ("globals", "global"),
];

/// Values are at most this many maps and lists deep, with a call after them.
const MOST_STEPS: usize = 9;

/// What a list or a map does where it is.
const CALLS: [&str; 9] = [
    "len", "is_empty", "push", "pop", "shift", "clear", "remove", "contains", "truncate",
];

#[derive(Clone, Debug)]
enum Step {
    Name(ImmutableString),
    At(INT),
}

/// Where a map or a list is.
#[derive(Clone)]
struct Place {
    script: usize,
    map: usize,
    path: Vec<Step>,
    /// Steps after which it is a value.
    left: usize,
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    engine.register_type_with_name::<Place>("list or map");
    for (map, (_, name)) in PLACES.into_iter().enumerate() {
        for left in 1..=MOST_STEPS {
            engine.register_get_set(
                format!("{name}{left}"),
                move |ctx: &mut Ctx| Place {
                    script: ctx.script,
                    map,
                    path: Vec::new(),
                    left,
                },
                // What was in it is written already.
                |_: &mut Ctx, _: Place| {},
            );
        }
    }
    let shared = cell.clone();
    engine.register_indexer_get(move |place: &mut Place, name: ImmutableString| {
        lock(&shared).step(place, Step::Name(name))
    });
    let shared = cell.clone();
    engine.register_indexer_get(move |place: &mut Place, at: INT| {
        lock(&shared).step(place, Step::At(at))
    });
    engine.register_indexer_get(|_: &mut Place, at: Dynamic| wrong_index(&at));
    let shared = cell.clone();
    engine.register_indexer_set(
        move |place: &mut Place, name: ImmutableString, value: Dynamic| {
            lock(&shared).put(place, Step::Name(name), value)
        },
    );
    let shared = cell.clone();
    engine.register_indexer_set(move |place: &mut Place, at: INT, value: Dynamic| {
        lock(&shared).put(place, Step::At(at), value)
    });
    engine.register_indexer_set(|_: &mut Place, at: Dynamic, _: Dynamic| {
        wrong_index(&at).map(|_| ())
    });
    calls(engine, cell);
}

/// [`CALLS`] of a place.
fn calls(engine: &mut Engine, cell: &Cell) {
    // See [`unbound`].
    engine.register_fn("_o", |value: Dynamic| value);
    fn len(value: &Dynamic) -> INT {
        let items = value.read_lock::<Array>().map(|items| items.len());
        let len = items.or_else(|| value.read_lock::<Map>().map(|map| map.len()));
        len.unwrap_or(0) as INT
    }
    let shared = cell.clone();
    engine.register_fn("len", move |place: &mut Place| {
        lock(&shared).look(place, len)
    });
    let shared = cell.clone();
    engine.register_fn("is_empty", move |place: &mut Place| {
        lock(&shared).look(place, |value| len(value) == 0)
    });
    let shared = cell.clone();
    engine.register_fn("push", move |place: &mut Place, item: Dynamic| {
        lock(&shared).append(place, item)
    });
    let shared = cell.clone();
    engine.register_fn("clear", move |place: &mut Place| {
        lock(&shared).change(place, |value| {
            if value.is_array() {
                *value = Array::new().into();
            } else if value.is_map() {
                *value = Map::new().into();
            }
            Ok(())
        })
    });
    let shared = cell.clone();
    engine.register_fn("pop", move |place: &mut Place| {
        lock(&shared).change(place, |value| {
            list("pop", value, |items| items.pop().unwrap_or_default())
        })
    });
    let shared = cell.clone();
    engine.register_fn("shift", move |place: &mut Place| {
        lock(&shared).change(place, |value| {
            list("shift", value, |items| match items.is_empty() {
                true => Dynamic::UNIT,
                false => items.remove(0),
            })
        })
    });
    let shared = cell.clone();
    engine.register_fn("truncate", move |place: &mut Place, len: INT| {
        lock(&shared).change(place, |value| {
            list("truncate", value, |items| {
                items.truncate(len.max(0) as usize)
            })
        })
    });
    let shared = cell.clone();
    engine.register_fn("remove", move |place: &mut Place, at: INT| {
        lock(&shared).change(place, |value| {
            list("remove", value, |items| match index(items.len(), at) {
                Some(at) => items.remove(at),
                None => Dynamic::UNIT,
            })
        })
    });
    let shared = cell.clone();
    engine.register_fn("remove", move |place: &mut Place, name: ImmutableString| {
        lock(&shared).change(place, |value| match value.write_lock::<Map>() {
            Some(mut map) => Ok(map.remove(name.as_str()).unwrap_or_default()),
            None => fail("remove: a list takes the number of an item"),
        })
    });
    let shared = cell.clone();
    engine.register_fn(
        "contains",
        move |context: NativeCallContext, place: &mut Place, what: Dynamic| -> Outcome<bool> {
            let known = lock(&shared).look(place, |value| {
                let map = value.read_lock::<Map>()?;
                let name = what.read_lock::<ImmutableString>()?;
                Some(map.contains_key(name.as_str()))
            });
            if let Some(known) = known {
                return Ok(known);
            }
            // Items are compared as the language does it.
            let mut value = lock(&shared).look(place, Dynamic::clone);
            context
                .call_native_fn_raw("contains", true, &mut [&mut value, &mut what.clone()])
                .and_then(|found| found.as_bool().or_else(|_| fail("contains gave no answer")))
        },
    );
}

fn list<T>(call: &str, value: &mut Dynamic, change: impl FnOnce(&mut Array) -> T) -> Outcome<T> {
    match value.write_lock::<Array>() {
        Some(mut items) => Ok(change(&mut items)),
        None => fail(format!("{call} is for lists; this is a map")),
    }
}

/// Where an item is; a negative number counts from the end.
fn index(len: usize, at: INT) -> Option<usize> {
    let at = if at < 0 { at + len as INT } else { at };
    usize::try_from(at).ok().filter(|at| *at < len)
}

fn wrong_index(at: &Dynamic) -> Outcome<Dynamic> {
    let kind = at.type_name();
    fail(format!(
        "a list takes the number of an item in [], a map takes a name, not {kind}"
    ))
}

fn leads_on(value: &Dynamic) -> bool {
    value.is::<Array>() || value.is::<Map>()
}

/// Look at what is at the end of a path.
fn seen<T>(
    value: Option<&Dynamic>,
    path: &[Step],
    look: &mut dyn FnMut(Option<&Dynamic>) -> T,
) -> T {
    let (Some(value), Some((step, rest))) = (value, path.split_first()) else {
        return look(value.filter(|_| path.is_empty()));
    };
    match step {
        Step::Name(name) => match value.read_lock::<Map>() {
            Some(map) => seen(map.get(name.as_str()), rest, look),
            None => look(None),
        },
        Step::At(at) => match value.read_lock::<Array>() {
            Some(items) => seen(index(items.len(), *at).map(|at| &items[at]), rest, look),
            None => look(None),
        },
    }
}

/// Change what is at the end of a path.
fn changed<T>(
    value: Option<&mut Dynamic>,
    path: &[Step],
    change: &mut dyn FnMut(Option<&mut Dynamic>) -> T,
) -> T {
    let Some((step, rest)) = path.split_first() else {
        return change(value);
    };
    let Some(value) = value else {
        return change(None);
    };
    match step {
        Step::Name(name) => match value.write_lock::<Map>() {
            Some(mut map) => changed(map.get_mut(name.as_str()), rest, change),
            None => change(None),
        },
        Step::At(at) => match value.write_lock::<Array>() {
            Some(mut items) => {
                let at = index(items.len(), *at);
                changed(at.map(|at| &mut items[at]), rest, change)
            }
            None => change(None),
        },
    }
}

impl Host {
    fn map(&self, script: usize, map: usize) -> &Map {
        match map {
            0 => &self.scripts[script].state,
            1 => &self.scripts[script].fields,
            _ => &self.globals,
        }
    }

    /// One of the maps, and how many values more surely fit into it.
    fn map_mut(&mut self, script: usize, map: usize) -> (&mut Map, &mut usize) {
        if map == 2 {
            return (&mut self.globals, &mut self.globals_room);
        }
        let instance = &mut self.scripts[script];
        let [state, fields] = &mut instance.room;
        match map {
            0 => (&mut instance.state, state),
            _ => (&mut instance.fields, fields),
        }
    }

    /// The map or the list of a place that is inside another.
    fn look<T>(&self, place: &Place, look: impl Fn(&Dynamic) -> T) -> T {
        let map = self.map(place.script, place.map);
        let mut look = |value: Option<&Dynamic>| look(value.unwrap_or(&Dynamic::UNIT));
        match place.path.split_first() {
            Some((Step::Name(name), rest)) => seen(map.get(name.as_str()), rest, &mut look),
            _ => look(None),
        }
    }

    fn change<T>(
        &mut self,
        place: &Place,
        change: impl FnOnce(&mut Dynamic) -> Outcome<T>,
    ) -> Outcome<T> {
        let (map, _) = self.map_mut(place.script, place.map);
        let mut change = Some(change);
        let mut once = |value: Option<&mut Dynamic>| match (value, change.take()) {
            (Some(value), Some(change)) => change(value),
            _ => fail("the list or map is not there any more"),
        };
        match place.path.split_first() {
            Some((Step::Name(name), rest)) => changed(map.get_mut(name.as_str()), rest, &mut once),
            _ => once(None),
        }
    }

    /// What a step leads to: a list or map on the way stays where it is.
    fn step(&self, place: &Place, step: Step) -> Outcome<Dynamic> {
        let left = place.left.saturating_sub(1);
        let give = |value: Option<&Dynamic>| match value {
            Some(value) if left > 0 && leads_on(value) => None,
            value => Some(value.cloned().unwrap_or(Dynamic::UNIT)),
        };
        let found = if place.path.is_empty() {
            match &step {
                Step::Name(name) => give(self.map(place.script, place.map).get(name.as_str())),
                Step::At(at) => return wrong_index(&Dynamic::from(*at)),
            }
        } else {
            self.look(place, |value| -> Outcome<Option<Dynamic>> {
                if let Some(items) = value.read_lock::<Array>() {
                    return match &step {
                        Step::At(at) => match index(items.len(), *at) {
                            Some(at) => Ok(give(Some(&items[at]))),
                            None => Err(Box::new(EvalAltResult::ErrorArrayBounds(
                                items.len(),
                                *at,
                                Position::NONE,
                            ))),
                        },
                        Step::Name(name) => match name.as_str() {
                            "len" => Ok(Some(Dynamic::from(items.len() as INT))),
                            "is_empty" => Ok(Some(Dynamic::from(items.is_empty()))),
                            _ => fail(format!("a list has no \"{name}\"; it takes a number in []")),
                        },
                    };
                }
                match (&step, value.read_lock::<Map>()) {
                    (Step::Name(name), Some(map)) => Ok(give(map.get(name.as_str()))),
                    (Step::At(at), _) => wrong_index(&Dynamic::from(*at)).map(Some),
                    (_, None) => Ok(Some(Dynamic::UNIT)),
                }
            })?
        };
        Ok(found.unwrap_or_else(|| {
            let mut path = Vec::with_capacity(place.path.len() + 1);
            path.extend_from_slice(&place.path);
            path.push(step);
            Dynamic::from(Place {
                path,
                left,
                ..*place
            })
        }))
    }

    /// Write one value; all stays as it was when it may not be kept.
    fn put(&mut self, place: &Place, step: Step, value: Dynamic) -> Outcome<()> {
        if value.is::<Place>() {
            // What was in it is written already.
            return Ok(());
        }
        let key = PLACES[place.map].0;
        let weight = weigh(key, &value, place.path.len())?;
        if let Step::Name(name) = &step {
            check_name(key, name)?;
        }
        let before = self.exchange(place, &step, Some(value))?;
        // One value for another: there are no more of them than before.
        let more = weight - usize::from(before.is_some());
        let checked = self.weighed(place, more);
        if checked.is_err() {
            self.exchange(place, &step, before)?;
        }
        checked
    }

    /// Put a value (or nothing) at a step; what was there.
    fn exchange(
        &mut self,
        place: &Place,
        step: &Step,
        value: Option<Dynamic>,
    ) -> Outcome<Option<Dynamic>> {
        fn named(map: &mut Map, name: &str, value: Option<Dynamic>) -> Option<Dynamic> {
            match (value, map.get_mut(name)) {
                (Some(value), Some(kept)) => Some(std::mem::replace(kept, value)),
                (Some(value), None) => map.insert(name.into(), value),
                (None, _) => map.remove(name),
            }
        }
        if place.path.is_empty() {
            let (map, _) = self.map_mut(place.script, place.map);
            return match step {
                Step::Name(name) => Ok(named(map, name, value)),
                Step::At(at) => wrong_index(&Dynamic::from(*at)).map(|_| None),
            };
        }
        self.change(place, |inside| {
            if let Some(mut map) = inside.write_lock::<Map>() {
                return match step {
                    Step::Name(name) => Ok(named(&mut map, name, value)),
                    Step::At(at) => wrong_index(&Dynamic::from(*at)).map(|_| None),
                };
            }
            let Some(mut items) = inside.write_lock::<Array>() else {
                return fail("the list or map is not there any more");
            };
            let len = items.len();
            match step {
                Step::At(at) => match (index(len, *at), value) {
                    (Some(at), Some(value)) => Ok(Some(std::mem::replace(&mut items[at], value))),
                    _ => Err(Box::new(EvalAltResult::ErrorArrayBounds(
                        len,
                        *at,
                        Position::NONE,
                    ))),
                },
                Step::Name(name) => fail(format!("\"{name}\" of a list cannot be written")),
            }
        })
    }

    fn append(&mut self, place: &Place, item: Dynamic) -> Outcome<()> {
        let weight = weigh(PLACES[place.map].0, &item, place.path.len())?;
        self.change(place, |value| list("push", value, |items| items.push(item)))?;
        let checked = self.weighed(place, weight);
        if checked.is_err() {
            self.change(place, |value| list("push", value, |items| items.pop()))?;
        }
        checked
    }

    /// There are this many values more: the whole map is only counted when
    /// they may be too many.
    fn weighed(&mut self, place: &Place, more: usize) -> Outcome<()> {
        let (map, room) = self.map_mut(place.script, place.map);
        if more == 0 {
            return Ok(());
        }
        *room = if more <= *room && map.len() <= MAX_STATE_ENTRIES {
            *room - more
        } else {
            check_map(PLACES[place.map].0, map)?
        };
        Ok(())
    }

    /// Write a field of another script's `state` or `fields`.
    pub fn set_field(
        &mut self,
        script: usize,
        part: &str,
        key: &str,
        value: Dynamic,
    ) -> Outcome<()> {
        let place = Place {
            script,
            map: usize::from(part == "fields"),
            path: Vec::new(),
            left: 1,
        };
        self.put(&place, Step::Name(key.into()), value)
    }
}

/// The source with `ctx.state.name` and `ctx.state["name"]` going to the
/// place, with the steps that follow; everything else, texts and comments
/// above all, stays.
pub(crate) fn direct(source: &str) -> String {
    let source = &unbound(source);
    let mut reader = Reader::new(source);
    reader.code(None);
    let mut direct = source.to_string();
    for (at, map, steps) in reader.found {
        let (from, to) = PLACES[map];
        direct.replace_range(at..at + from.len(), &format!("{to}{steps}"));
    }
    direct
}

/// List functions that change the list they are called on.
const CHANGES: [&str; 8] = [
    "sort", "sort_by", "retain", "drain", "splice", "dedup", "for_each", "extract",
];

/// The source with `ctx.state.list.filter(|x| … ctx …)` taking the list out
/// first, as `_o(ctx.state.list).filter(…)`: a variable that is worked on
/// cannot be seen by the function that is called meanwhile. `_o` gives back
/// what it is given.
pub(crate) fn unbound(source: &str) -> std::borrow::Cow<'_, str> {
    if !source.contains('|') {
        return source.into();
    }
    let mut reader = Reader::new(source);
    reader.seeking = true;
    reader.code(None);
    let code = reader.code;
    let blank = |byte: &u8| byte.is_ascii_whitespace();
    // The bracket that closes the one at `at`, or opens the one there.
    let closes = |at: usize| {
        let mut open = 0;
        (at..code.len()).find(|at| {
            open += match code[*at] {
                b'(' | b'[' | b'{' => 1,
                b')' | b']' | b'}' => -1,
                _ => 0,
            };
            open == 0
        })
    };
    let opens = |at: usize| {
        let mut open = 0;
        (0..=at).rev().find(|at| {
            open += match code[*at] {
                b')' | b']' | b'}' => 1,
                b'(' | b'[' | b'{' => -1,
                _ => 0,
            };
            open == 0
        })
    };
    let before = |at: usize| (0..at).rev().find(|at| !blank(&code[*at]));
    let begins = |end: usize| {
        let part = code[..=end].iter().rev().take_while(|byte| word(**byte));
        end + 1 - part.count()
    };
    // Where the chain that ends at `end` begins, if that is a name.
    let root = |mut end: usize| loop {
        while matches!(code[end], b')' | b']') {
            end = before(opens(end)?)?;
        }
        if !word(code[end]) {
            return None;
        }
        let from = begins(end);
        match before(from).filter(|at| code[*at] == b'.') {
            Some(dot) => end = before(dot).map(|at| at - usize::from(code[at] == b'?'))?,
            None => return Some(from),
        }
    };
    let mut marks: Vec<(usize, &str)> = Vec::new();
    for open in (0..code.len()).filter(|at| code[*at] == b'(') {
        let call = || {
            let end = before(open).filter(|at| word(code[*at]))?;
            let name = begins(end);
            let dot = before(name).filter(|at| code[*at] == b'.')?;
            let changes = CHANGES
                .iter()
                .any(|own| own.as_bytes() == &code[name..=end]);
            let inside = &code[open + 1..closes(open)?];
            // A function begins an argument.
            let mut last = b',';
            let function = inside.iter().filter(|byte| !blank(byte)).any(|byte| {
                let begins = *byte == b'|' && last == b',';
                last = *byte;
                begins
            });
            let of = before(dot)?;
            let from = root(of)?;
            let long = code[from..].iter().take_while(|byte| word(**byte)).count();
            let name = &code[from..from + long];
            // The variable itself is no part of anything.
            let whole = from + long > of;
            let seen = inside.split(|byte| !word(*byte)).any(|own| own == name);
            (function && seen && !whole && !changes).then_some((from, dot))
        };
        if let Some((from, dot)) = call() {
            marks.extend([(from, "_o("), (dot, ")")]);
        }
    }
    marks.sort_by_key(|(at, _)| *at);
    let mut out = source.to_owned();
    for (at, mark) in marks.into_iter().rev() {
        out.insert_str(at, mark);
    }
    out.into()
}

struct Reader<'a> {
    /// The text without its comments and quoted parts: blanks are there.
    code: Vec<u8>,
    text: &'a [u8],
    at: usize,
    /// Where a map is named, which one, and the steps after it.
    found: Vec<(usize, usize, usize)>,
    /// Only looks for an end.
    seeking: bool,
}

impl<'a> Reader<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            code: vec![b' '; source.len()],
            text: source.as_bytes(),
            at: 0,
            found: Vec::new(),
            seeking: false,
        }
    }
}

impl Reader<'_> {
    fn is(&self, what: &str) -> bool {
        self.text[self.at..].starts_with(what.as_bytes())
    }

    /// Code up to the end, or to the brace that ends a `${…}` or an `[…]`.
    fn code(&mut self, end: Option<u8>) {
        let mut open = 0;
        while let Some(&byte) = self.text.get(self.at) {
            let from = self.at;
            let quotes =
                matches!(byte, b'"' | b'\'' | b'`' | b'#') || self.is("//") || self.is("/*");
            match byte {
                b'/' if self.is("//") => {
                    while self.text.get(self.at).is_some_and(|byte| *byte != b'\n') {
                        self.at += 1;
                    }
                }
                b'/' if self.is("/*") => self.comment(),
                b'"' | b'\'' => self.quoted(byte),
                b'`' => self.template(),
                b'#' => self.hashes(),
                _ if open == 0 && Some(byte) == end => return,
                b'{' | b'[' => {
                    open += 1;
                    self.at += 1;
                }
                b'}' | b']' => {
                    open -= 1;
                    self.at += 1;
                }
                _ if word(byte) => {
                    let begins = self.at;
                    let name = self.word();
                    if name == b"ctx" && !self.seeking && self.before(begins) != Some(b'.') {
                        self.field(self.at);
                    }
                }
                _ => self.at += 1,
            }
            if !quotes && !self.code.is_empty() {
                let to = self.at.min(self.text.len());
                self.code[from..to].copy_from_slice(&self.text[from..to]);
            }
        }
    }

    /// Comments may hold others.
    fn comment(&mut self) {
        let mut open = 0;
        while self.at < self.text.len() {
            if self.is("/*") {
                open += 1;
                self.at += 2;
            } else if self.is("*/") {
                open -= 1;
                self.at += 2;
                if open == 0 {
                    return;
                }
            } else {
                self.at += 1;
            }
        }
    }

    fn quoted(&mut self, quote: u8) {
        self.at += 1;
        while let Some(&byte) = self.text.get(self.at) {
            self.at += if byte == b'\\' { 2 } else { 1 };
            if byte == quote {
                break;
            }
        }
        self.at = self.at.min(self.text.len());
    }

    /// `text ${code} text`; two backticks in it are one.
    fn template(&mut self) {
        self.at += 1;
        while self.at < self.text.len() {
            if self.is("``") {
                self.at += 2;
            } else if self.is("${") {
                self.at += 2;
                self.code(Some(b'}'));
                self.at += 1;
            } else {
                self.at += 1;
                if self.text[self.at - 1] == b'`' {
                    return;
                }
            }
        }
        self.at = self.at.min(self.text.len());
    }

    /// `#{` begins a map; `#"…"#` and `##"…"##` are texts as they stand.
    fn hashes(&mut self) {
        let begins = self.at;
        while self.text.get(self.at) == Some(&b'#') {
            self.at += 1;
        }
        if self.text.get(self.at) != Some(&b'"') {
            return;
        }
        let end = format!("\"{}", "#".repeat(self.at - begins));
        self.at += 1;
        while self.at < self.text.len() && !self.is(&end) {
            self.at += 1;
        }
        self.at = (self.at + end.len()).min(self.text.len());
    }

    fn word(&mut self) -> &[u8] {
        let begins = self.at;
        self.at += self.text[begins..].iter().take_while(|b| word(**b)).count();
        &self.text[begins..self.at]
    }

    fn before(&self, at: usize) -> Option<u8> {
        let before = self.text[..at].iter().rev();
        before.copied().find(|byte| !byte.is_ascii_whitespace())
    }

    /// The next place and byte that is not a space.
    fn next(&self, mut at: usize) -> (usize, Option<u8>) {
        while self.text.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        (at, self.text.get(at).copied())
    }

    fn name(&self, at: usize) -> usize {
        let name = self.text[at..].iter().take_while(|b| word(**b));
        at + name.count()
    }

    /// After `ctx`: one of the maps, and a field of it that is no call.
    fn field(&mut self, at: usize) {
        let (dot, Some(b'.')) = self.next(at) else {
            return;
        };
        let (begins, _) = self.next(dot + 1);
        let ends = self.name(begins);
        let name = &self.text[begins..ends];
        let Some(map) = PLACES
            .iter()
            .position(|(known, _)| known.as_bytes() == name)
        else {
            return;
        };
        let steps = self.steps(ends);
        if steps > 0 {
            self.found.push((begins, map, steps.min(MOST_STEPS)));
        }
    }

    /// How many fields and items follow one another here. A call that is
    /// done in place is one more: `ctx.state.keys()` is asked of a copy.
    fn steps(&self, mut at: usize) -> usize {
        let mut steps = 0;
        loop {
            let (mark, byte) = self.next(at);
            // `?.` and `?[` stop at nothing; `..` is a range.
            let mark = mark + usize::from(byte == Some(b'?'));
            match self.text.get(mark) {
                Some(b'[') => match self.closing(mark + 1) {
                    Some(end) => at = end,
                    None => return steps,
                },
                Some(b'.') => {
                    let (field, _) = self.next(mark + 1);
                    at = self.name(field);
                    if self.next(at).1 == Some(b'(') {
                        let name = &self.text[field..at];
                        let here = CALLS.iter().any(|call| call.as_bytes() == name);
                        return steps + usize::from(here && steps > 0);
                    }
                    if at == field {
                        return steps;
                    }
                }
                _ => return steps,
            }
            steps += 1;
        }
    }

    /// After the bracket that ends what begins here.
    fn closing(&self, at: usize) -> Option<usize> {
        let mut inside = Reader {
            code: Vec::new(),
            text: self.text,
            at,
            found: Vec::new(),
            seeking: true,
        };
        inside.code(Some(b']'));
        (inside.at < self.text.len()).then_some(inside.at + 1)
    }
}

/// A letter of a name; names have no others, and what is not ASCII is best
/// taken for one.
fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fields_that_follow_at_once_go_to_the_place() {
        for (from, to) in [
            ("ctx.state.hp -= 1;", "ctx.stat1.hp -= 1;"),
            ("ctx.state[\"hp\"] = 1", "ctx.stat1[\"hp\"] = 1"),
            (
                "ctx.globals.a + ctx.fields.b",
                "ctx.global1.a + ctx.field1.b",
            ),
            ("ctx\n  .state // the\n  .hp", "ctx\n  .state // the\n  .hp"),
            ("ctx\n  .state\n  .hp", "ctx\n  .stat1\n  .hp"),
            ("ctx.state.list.push(1)", "ctx.stat2.list.push(1)"),
            (
                "`${ctx.state.a} ctx.state.a`",
                "`${ctx.stat1.a} ctx.state.a`",
            ),
            (
                "`a``b ${#{x: `${ctx.state.a}`}.x}` + ctx.state.b",
                "`a``b ${#{x: `${ctx.stat1.a}`}.x}` + ctx.stat1.b",
            ),
            ("'\"' + ctx.state.a", "'\"' + ctx.stat1.a"),
            ("\"\\\"\" + ctx.state.a", "\"\\\"\" + ctx.stat1.a"),
            ("#\"a\" b\"# + ctx.state.a", "#\"a\" b\"# + ctx.stat1.a"),
            ("/* /* */ \" */ ctx.state.a", "/* /* */ \" */ ctx.stat1.a"),
            ("\"привет\"; ctx.state.имя", "\"привет\"; ctx.stat1.имя"),
            (
                "ctx.state.slots[ctx.state.at + 1].hp += 1",
                "ctx.stat3.slots[ctx.stat1.at + 1].hp += 1",
            ),
            (
                "ctx.state[a[1]][\"]\"]?.b?[2]",
                "ctx.stat4[a[1]][\"]\"]?.b?[2]",
            ),
            ("ctx.state.a.b.len() + 1", "ctx.stat3.a.b.len() + 1"),
            ("ctx.state.a.b.keys()", "ctx.stat2.a.b.keys()"),
            ("ctx.state.a..b", "ctx.stat1.a..b"),
            ("ctx.state.a ?? 1", "ctx.stat1.a ?? 1"),
            ("ctx.state.a[1", "ctx.stat1.a[1"),
            (
                "ctx.state.a.b.c.d.e.f.g.h.i.j",
                "ctx.stat9.a.b.c.d.e.f.g.h.i.j",
            ),
        ] {
            assert_eq!(direct(from), to);
        }
        for same in [
            "let s = ctx.state; s.hp",
            "ctx.state = #{}",
            "ctx.state.keys()",
            "ctx.state.remove (\"a\")",
            "\"a\" in ctx.state",
            "\"ctx.state.a\" + 'c'",
            "// ctx.state.a\n/* ctx.state.a */",
            "#\"ctx.state.a\"#",
            "my.ctx.state.a",
            "myctx.state.a",
            "ctx.states.a",
            "enemy.state.a",
            // Broken texts are left to the language itself.
            "\"ctx.state.a",
            "`${ctx",
            "/* ctx.state.a",
            "#\"ctx.state.a",
            "ctx.",
            "\"\\",
        ] {
            assert_eq!(direct(same), same);
        }
    }
}
