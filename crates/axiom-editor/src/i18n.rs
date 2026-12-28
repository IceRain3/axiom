//! The editor's language. Texts are written in the code in one language
//! (Russian, with Unity's English names for components) and looked up when
//! they are drawn: `lang/ru.json` and `lang/en.json` map the written text to
//! the shown one, for the native UI and the plugins alike. A plugin of
//! another author brings its own `lang/ru.json` and `lang/en.json`.
//!
//! In a key `{}` stands for anything; in its translation `{}` puts that text
//! back as it was and `{t}` translates it too: `"Открыть {}": "Open {}"`.
//! What has no translation is shown as written, so names of objects and
//! files stay what they are.
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Russian,
    English,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::Russian, Self::English];

    /// Its own name, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::Russian => "Русский",
            Self::English => "English",
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    fn built_in(self) -> &'static str {
        match self {
            Self::Russian => include_str!("../lang/ru.json"),
            Self::English => include_str!("../lang/en.json"),
        }
    }
}

/// A key with `{}`: the fixed parts and the translation.
struct Template {
    parts: Vec<String>,
    shown: String,
}

impl Template {
    /// What stands at the `{}`s when `text` fits the key.
    fn captures<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (first, rest) = self.parts.split_first()?;
        let mut left = text.strip_prefix(first.as_str())?;
        let mut found = Vec::new();
        for (index, part) in rest.iter().enumerate() {
            let at = if index + 1 == rest.len() {
                left.len().checked_sub(part.len())?
            } else {
                left.find(part.as_str())?
            };
            if !left.is_char_boundary(at) || &left[at..at + part.len()] != part.as_str() {
                return None;
            }
            found.push(&left[..at]);
            left = &left[at + part.len()..];
        }
        left.is_empty().then_some(found)
    }
}

#[derive(Default)]
struct Dictionary {
    exact: HashMap<String, String>,
    templates: Vec<Template>,
}

impl Dictionary {
    /// Add the entries of a JSON object; known keys are kept.
    fn add(&mut self, json: &str) -> Result<(), String> {
        let entries: BTreeMap<String, String> =
            serde_json::from_str(json).map_err(|error| error.to_string())?;
        for (key, shown) in entries {
            if key.contains("{}") {
                let parts = key.split("{}").map(str::to_owned).collect();
                self.templates.push(Template { parts, shown });
            } else {
                self.exact.entry(key).or_insert(shown);
            }
        }
        // The most definite key wins.
        self.templates
            .sort_by_key(|key| std::cmp::Reverse(key.parts.iter().map(String::len).sum::<usize>()));
        Ok(())
    }

    fn find(&self, text: &str, depth: usize) -> Option<String> {
        if let Some(shown) = self.exact.get(text) {
            return Some(shown.clone());
        }
        let (template, found) = self
            .templates
            .iter()
            .find_map(|template| Some((template, template.captures(text)?)))?;
        let mut out = String::with_capacity(text.len() * 2);
        let mut rest = template.shown.as_str();
        for piece in found {
            let (plain, again) = (rest.find("{}"), rest.find("{t}"));
            let (at, translate) = match (plain, again) {
                (Some(a), Some(b)) => (a.min(b), b < a),
                (Some(a), None) => (a, false),
                (None, Some(b)) => (b, true),
                (None, None) => break,
            };
            out.push_str(&rest[..at]);
            match translate.then(|| self.find(piece, depth + 1)).flatten() {
                Some(shown) if depth < 4 => out.push_str(&shown),
                _ => out.push_str(piece),
            }
            rest = &rest[at + if translate { 3 } else { 2 }..];
        }
        out.push_str(rest);
        Some(out)
    }
}

/// Texts looked up lately; many are drawn every frame.
const MEMORY: usize = 8192;

struct Shown {
    language: Language,
    dictionary: Dictionary,
    memory: HashMap<String, Option<Rc<str>>>,
}

thread_local! {
    /// None: texts are shown as written (tests, headless use).
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

/// The language in use, None before [`set_language`].
pub fn language() -> Option<Language> {
    SHOWN.with_borrow(|shown| shown.as_ref().map(|shown| shown.language))
}

/// Show texts of this thread (the UI's) in `language`. `plugins` is the
/// folder whose plugins may bring dictionaries; returns what is wrong with
/// theirs.
pub fn set_language(language: Language, plugins: Option<&Path>) -> Vec<String> {
    let mut dictionary = Dictionary::default();
    dictionary
        .add(language.built_in())
        .expect("the built-in dictionary is valid (tested)");
    let mut problems = Vec::new();
    let folders = plugins.and_then(|folder| std::fs::read_dir(folder).ok());
    let mut files: Vec<_> = folders
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            let name = format!("lang/{}.json", language.code());
            entry.path().join(name)
        })
        .filter(|file| {
            std::fs::metadata(file).is_ok_and(|data| data.is_file() && data.len() < 1 << 20)
        })
        .collect();
    files.sort();
    for file in files {
        let added = std::fs::read_to_string(&file)
            .map_err(|error| error.to_string())
            .and_then(|text| dictionary.add(&text));
        if let Err(error) = added {
            problems.push(format!("{}: {error}", file.display()));
        }
    }
    SHOWN.set(Some(Shown {
        language,
        dictionary,
        memory: HashMap::new(),
    }));
    problems
}

/// `text` in the language in use, None when it has no translation.
pub fn translation(text: &str) -> Option<Rc<str>> {
    SHOWN.with_borrow_mut(|shown| {
        let shown = shown.as_mut()?;
        if let Some(known) = shown.memory.get(text) {
            return known.clone();
        }
        let found = shown.dictionary.find(text, 0).map(Rc::from);
        if shown.memory.len() >= MEMORY {
            shown.memory.clear();
        }
        shown.memory.insert(text.to_owned(), found.clone());
        found
    })
}

/// `text` in the language in use, or as it is.
pub fn t(text: &str) -> String {
    translation(text).map_or_else(|| text.to_owned(), |shown| shown.to_string())
}

/// Whether a search for `needle` (lower case) finds `text`: as shown or as
/// written, so a component is found by its Russian and its English name.
pub fn matches(text: &str, needle: &str) -> bool {
    text.to_lowercase().contains(needle)
        || translation(text).is_some_and(|shown| shown.to_lowercase().contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictionary(json: &str) -> Dictionary {
        let mut dictionary = Dictionary::default();
        dictionary.add(json).unwrap();
        dictionary
    }

    #[test]
    fn templates_keep_or_translate_what_they_hold() {
        let words = dictionary(
            r#"{"Куб": "Cube", "Удалить {}": "Remove {}", "Инспектор · {}": "Inspector · {t}",
                "{} из {}": "{} of {}", "Удалить все {}": "Remove all {}"}"#,
        );
        let find = |text: &str| words.find(text, 0);
        assert_eq!(find("Куб").as_deref(), Some("Cube"));
        assert_eq!(find("Удалить Куб").as_deref(), Some("Remove Куб"));
        assert_eq!(find("Удалить все 3").as_deref(), Some("Remove all 3"));
        assert_eq!(find("Инспектор · Куб").as_deref(), Some("Inspector · Cube"));
        assert_eq!(find("Инспектор · Мяч").as_deref(), Some("Inspector · Мяч"));
        assert_eq!(find("2 из 5").as_deref(), Some("2 of 5"));
        assert_eq!(find("Мяч"), None);
        assert_eq!(find("Удали"), None);
    }

    /// What the engine says of its limits is told in Russian, also with
    /// what the editor adds to it.
    #[test]
    fn limits_are_told_in_russian() {
        let words = dictionary(Language::Russian.built_in());
        let hung = "update took more than 10000000 operations in one call: a loop never ends or its work is too much for one tick, in hunt (line 3); do it in parts or in a module, or raise the limit in File › Build Settings — скрипт выключен до перезапуска игры";
        let told = words.find(hung, 0).unwrap();
        assert!(
            told.starts_with("update: больше 10000000 операций"),
            "{told}"
        );
        assert!(told.contains("место: hunt (line 3)") && told.ends_with("перезапуска игры"));
        let model = "the model Models/A.json: Models/A.obj: line 6: the face names vertex 9, up to here there are 3";
        assert_eq!(
            words.find(model, 0).unwrap(),
            "модель Models/A.json: Models/A.obj: строка 6: грань называет вершину 9, а до этого места их 3"
        );
        let picture = "a picture of 9000 × 64 pixels is drawn at 8192 × 58: this graphics card takes at most 8192 on a side";
        assert!(words
            .find(picture, 0)
            .unwrap()
            .contains("берёт не больше 8192"));
    }

    #[test]
    fn texts_stay_as_written_until_a_language_is_set() {
        assert_eq!(t("Файл"), "Файл");
        set_language(Language::English, None);
        assert_eq!(t("Файл"), "File");
        assert_eq!(t("Box Collider"), "Box Collider");
        set_language(Language::Russian, None);
        assert_eq!(t("Файл"), "Файл");
        assert_eq!(t("Box Collider"), "Коллайдер куба");
        assert!(matches("Box Collider", "куба") && matches("Box Collider", "box"));
        assert!(!matches("Box Collider", "сфер"));
        assert_eq!(t("Player 1"), "Player 1");
    }

    /// Dictionaries of plugins add words and never replace the editor's.
    #[test]
    fn plugins_bring_their_own_words() {
        let root = std::env::temp_dir().join(format!("axiom-lang-{}", std::process::id()));
        std::fs::create_dir_all(root.join("mine/lang")).unwrap();
        std::fs::create_dir_all(root.join("broken/lang")).unwrap();
        std::fs::write(
            root.join("mine/lang/en.json"),
            r#"{"Мой инструмент": "My tool", "Файл": "Nope"}"#,
        )
        .unwrap();
        std::fs::write(root.join("broken/lang/en.json"), "[").unwrap();
        let problems = set_language(Language::English, Some(&root));
        assert_eq!(problems.len(), 1);
        assert_eq!(t("Мой инструмент"), "My tool");
        assert_eq!(t("Файл"), "File");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The placeholders of every key are used by its translation.
    #[test]
    fn dictionaries_are_whole() {
        for language in Language::ALL {
            let entries: BTreeMap<String, String> =
                serde_json::from_str(language.built_in()).unwrap();
            for (key, shown) in entries {
                let holes = shown.matches("{}").count() + shown.matches("{t}").count();
                assert_eq!(key.matches("{}").count(), holes, "{key:?}: {shown:?}");
                assert!(!shown.trim().is_empty(), "{key:?}");
            }
        }
    }

    /// String literals of a source file, without comments and tests;
    /// `{…}` of formats become `{}`.
    fn literals(source: &str) -> Vec<String> {
        let source = source
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or_default();
        let mut found = Vec::new();
        let mut rest = source;
        while let Some(at) = rest.find(['"', '/', '\'']) {
            let tail = &rest[at..];
            if tail.starts_with("//") {
                rest = tail.find('\n').map_or("", |end| &tail[end..]);
            } else if let Some(after) = tail.strip_prefix("'\"'") {
                rest = after;
            } else if let Some(body) = tail.strip_prefix('"') {
                let mut text = String::new();
                let mut chars = body.char_indices();
                let mut end = body.len();
                while let Some((index, c)) = chars.next() {
                    match c {
                        '"' => {
                            end = index + 1;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some((_, 'n')) => text.push('\n'),
                            // A line continued: its indent does not count.
                            Some((_, '\n')) => {
                                while chars.clone().next().is_some_and(|(_, c)| c.is_whitespace()) {
                                    chars.next();
                                }
                            }
                            Some((_, c)) => text.push(c),
                            None => {}
                        },
                        c => text.push(c),
                    }
                }
                found.push(text);
                rest = &body[end..];
            } else {
                rest = &tail[1..];
            }
        }
        found
    }

    /// `text` of a `format!` with something in place of its `{…}`.
    fn filled(text: &str) -> String {
        let mut out = String::new();
        let mut inside = false;
        for c in text.chars() {
            match c {
                '{' => inside = true,
                '}' if inside => {
                    out.push('7');
                    inside = false;
                }
                c if !inside => out.push(c),
                _ => {}
            }
        }
        out
    }

    fn cyrillic(text: &str) -> bool {
        text.chars()
            .any(|c| ('а'..='я').contains(&c) || ('А'..='Я').contains(&c))
    }

    /// Whatever the editor and its plugins write in Russian has English.
    #[test]
    fn every_russian_text_has_english() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        let mut folders = vec![root.join("plugins"), root.join("crates/axiom-editor/src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() && !path.ends_with("target") && !path.ends_with("tests") {
                    folders.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
        assert!(files.len() > 100);
        let mut english = Dictionary::default();
        english.add(Language::English.built_in()).unwrap();
        let mut missing = Vec::new();
        for file in files {
            // Git on Windows ends lines with \r\n.
            let source = std::fs::read_to_string(&file)
                .unwrap()
                .replace("\r\n", "\n");
            for text in literals(&source) {
                // Command descriptions for programs, the choice of the
                // language, and words looked for in the status.
                let other = text.starts_with("Компонент/")
                    || ["Русский", "Язык · Language", "ошибка", "нельзя"].contains(&text.as_str());
                if !cyrillic(&text) || other {
                    continue;
                }
                let shown = [text.clone(), filled(&text)]
                    .iter()
                    .find_map(|text| english.find(text, 0));
                if shown.is_none_or(|shown| cyrillic(&shown)) {
                    missing.push(format!("{}: {text}", file.display()));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "lang/en.json lacks:\n{}",
            missing.join("\n")
        );
    }
}
