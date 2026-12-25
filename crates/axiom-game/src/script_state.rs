//! One field of `ctx.state`, `ctx.fields` or `ctx.globals` at a time.
//!
//! `ctx.state` is a map of its own: `let s = ctx.state` copies it, and the
//! copy does not change with the original. `ctx.state.hp` needs no such
//! copy, but the script language takes the map first and the field of it
//! then. So where a script goes on to a field at once, the name is another
//! one of the same length (lines and columns stay), which stands for the
//! place itself. A script never holds that place: something always follows.
use crate::behaviors::fits_field;
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell};
use crate::script_math::Outcome;
use rhai::{Dynamic, Engine, ImmutableString, Map};

/// What scripts write, and the name of its place.
const PLACES: [(&str, &str); 3] = [
    ("state", "stat_"),
    ("fields", "field_"),
    ("globals", "global_"),
];

/// Where one of the maps is.
#[derive(Clone)]
struct Place {
    script: usize,
    map: usize,
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    for (map, (_, name)) in PLACES.into_iter().enumerate() {
        engine.register_get_set(
            name,
            move |ctx: &mut Ctx| Place {
                script: ctx.script,
                map,
            },
            // The field is written already.
            |_: &mut Ctx, _: Place| {},
        );
    }
    let shared = cell.clone();
    engine.register_indexer_get(move |place: &mut Place, key: ImmutableString| {
        let mut host = lock(&shared);
        let map = host.map_mut(place.script, place.map);
        map.get(key.as_str()).cloned().unwrap_or(Dynamic::UNIT)
    });
    let shared = cell.clone();
    engine.register_indexer_set(
        move |place: &mut Place, key: ImmutableString, value: Dynamic| -> Outcome<()> {
            let mut host = lock(&shared);
            let map = host.map_mut(place.script, place.map);
            fits_field(PLACES[place.map].0, map, &key, value)
        },
    );
}

impl crate::script_host::Host {
    fn map_mut(&mut self, script: usize, map: usize) -> &mut Map {
        match map {
            0 => &mut self.scripts[script].state,
            1 => &mut self.scripts[script].fields,
            _ => &mut self.globals,
        }
    }
}

/// The source with `ctx.state.name` and `ctx.state["name"]` going to the
/// place; everything else, texts and comments above all, stays.
pub(crate) fn direct(source: &str) -> String {
    let mut reader = Reader {
        text: source.as_bytes(),
        at: 0,
        found: Vec::new(),
    };
    reader.code(false);
    let mut direct = source.to_owned();
    for (at, map) in reader.found {
        let (from, to) = PLACES[map];
        direct.replace_range(at..at + from.len(), to);
    }
    direct
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    found: Vec<(usize, usize)>,
}

impl Reader<'_> {
    fn is(&self, what: &str) -> bool {
        self.text[self.at..].starts_with(what.as_bytes())
    }

    /// Code up to the end, or to the brace that ends a `${…}`.
    fn code(&mut self, inside: bool) {
        let mut open = 0;
        while let Some(&byte) = self.text.get(self.at) {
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
                b'{' => {
                    open += 1;
                    self.at += 1;
                }
                b'}' if inside && open == 0 => return,
                b'}' => {
                    open -= 1;
                    self.at += 1;
                }
                _ if word(byte) => {
                    let begins = self.at;
                    let name = self.word();
                    if name == b"ctx" && self.before(begins) != Some(b'.') {
                        self.field(self.at);
                    }
                }
                _ => self.at += 1,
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
                self.code(true);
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
        let direct = match self.next(ends) {
            (_, Some(b'[')) => true,
            (dot, Some(b'.')) => {
                let (field, _) = self.next(dot + 1);
                let end = self.name(field);
                // `ctx.state.keys()` is asked of the map; `..` is a range.
                end > field && self.next(end).1 != Some(b'(')
            }
            _ => false,
        };
        if direct {
            self.found.push((begins, map));
        }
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
            ("ctx.state.hp -= 1;", "ctx.stat_.hp -= 1;"),
            ("ctx.state[\"hp\"] = 1", "ctx.stat_[\"hp\"] = 1"),
            (
                "ctx.globals.a + ctx.fields.b",
                "ctx.global_.a + ctx.field_.b",
            ),
            ("ctx\n  .state // the\n  .hp", "ctx\n  .state // the\n  .hp"),
            ("ctx\n  .state\n  .hp", "ctx\n  .stat_\n  .hp"),
            ("ctx.state.list.push(1)", "ctx.stat_.list.push(1)"),
            (
                "`${ctx.state.a} ctx.state.a`",
                "`${ctx.stat_.a} ctx.state.a`",
            ),
            (
                "`a``b ${#{x: `${ctx.state.a}`}.x}` + ctx.state.b",
                "`a``b ${#{x: `${ctx.stat_.a}`}.x}` + ctx.stat_.b",
            ),
            ("'\"' + ctx.state.a", "'\"' + ctx.stat_.a"),
            ("\"\\\"\" + ctx.state.a", "\"\\\"\" + ctx.stat_.a"),
            ("#\"a\" b\"# + ctx.state.a", "#\"a\" b\"# + ctx.stat_.a"),
            ("/* /* */ \" */ ctx.state.a", "/* /* */ \" */ ctx.stat_.a"),
            ("\"привет\"; ctx.state.имя", "\"привет\"; ctx.stat_.имя"),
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
