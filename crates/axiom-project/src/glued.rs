//! Paths of files that scripts put together from parts. A build cannot see
//! which files they mean, so it says where they are.
use crate::Project;
use axiom_core::Result;
use std::collections::BTreeSet;
use std::path::Path;

/// A piece of a path in a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GluedPath {
    pub script: String,
    pub line: usize,
    pub text: String,
}

/// Files scripts name with their extension.
pub(crate) const KINDS: [&str; 21] = [
    ".aprefab",
    ".ascene",
    ".aanim",
    ".aavatar",
    ".ashapes",
    ".acontroller",
    ".amat",
    ".wasm",
    ".json",
    ".png",
    ".jpg",
    ".jpeg",
    ".webp",
    ".bmp",
    ".tga",
    ".wav",
    ".ogg",
    ".mp3",
    ".flac",
    ".ttf",
    ".otf",
];

pub(crate) fn names_a_file(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    KINDS.iter().any(|kind| text.ends_with(kind))
}

/// A text of a script, with `${…}` left out.
#[derive(Debug, Default, PartialEq)]
struct Literal {
    line: usize,
    /// What is before, between and after the `${…}`.
    parts: Vec<String>,
    /// Something is added to it, or it to something.
    joined: bool,
}

fn literals(source: &str) -> Vec<Literal> {
    let text = source.as_bytes();
    let (mut at, mut line, mut found) = (0, 1, Vec::<Literal>::new());
    let mut before = b' ';
    while let Some(&byte) = text.get(at) {
        let rest = &text[at..];
        let end = if rest.starts_with(b"//") {
            rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len())
        } else if rest.starts_with(b"/*") {
            let closed = rest.windows(2).position(|pair| pair == b"*/");
            closed.map_or(rest.len(), |closed| closed + 2)
        } else if matches!(byte, b'"' | b'`') {
            let (parts, end) = literal(&source[at..], byte);
            let after = source[at + end..].trim_start().as_bytes();
            found.push(Literal {
                line,
                parts,
                // `a + "b"`, `a += "b"` and `"a" + b`.
                joined: before == b'+' || after.first() == Some(&b'+'),
            });
            before = byte;
            end
        } else {
            if !byte.is_ascii_whitespace() && !(before == b'+' && byte == b'=') {
                before = byte;
            }
            1
        };
        line += rest[..end].iter().filter(|b| **b == b'\n').count();
        at += end;
    }
    found
}

/// The parts of the text that begins `source`, and where it ends.
fn literal(source: &str, quote: u8) -> (Vec<String>, usize) {
    let mut parts = vec![String::new()];
    let mut letters = source.char_indices().skip(1).peekable();
    while let Some((at, letter)) = letters.next() {
        let last = parts.last_mut().expect("there is one");
        match letter {
            '\\' if quote == b'"' => {
                letters.next();
                last.push(' ');
            }
            _ if letter as u32 == u32::from(quote) => return (parts, at + 1),
            '$' if quote == b'`' && letters.peek().is_some_and(|next| next.1 == '{') => {
                let mut open = 0;
                let mut quoted = false;
                for (_, letter) in letters.by_ref() {
                    quoted ^= letter == '"';
                    if quoted {
                        continue;
                    }
                    open += i32::from(letter == '{') - i32::from(letter == '}');
                    if open == 0 {
                        break;
                    }
                }
                parts.push(String::new());
            }
            _ => last.push(letter),
        }
    }
    (parts, source.len())
}

impl Project {
    /// Where the scripts among `files` put paths of the project together,
    /// except those that lead into `folders`.
    pub fn glued_paths(
        root: &Path,
        files: &BTreeSet<String>,
        folders: &[String],
    ) -> Result<Vec<GluedPath>> {
        let mut glued = Vec::new();
        for script in files.iter().filter(|path| path.ends_with(".rhai")) {
            let source = Self::read_script(root, script)?;
            for text in literals(&source) {
                if leads_to_files(root, files, folders, &text) {
                    glued.push(GluedPath {
                        script: script.clone(),
                        line: text.line,
                        text: text.parts.join("…"),
                    });
                }
            }
        }
        Ok(glued)
    }
}

fn leads_to_files(
    root: &Path,
    files: &BTreeSet<String>,
    folders: &[String],
    text: &Literal,
) -> bool {
    let (first, last) = (&text.parts[0], &text.parts[text.parts.len() - 1]);
    let whole = text.parts.len() == 1;
    if whole && files.contains(first) {
        return false;
    }
    // `"Weapons/" + name` and `Weapons/${name}/Fire`.
    let folder = first.rsplit_once('/').map(|(folder, _)| folder);
    let folder = folder.filter(|folder| {
        !folder.is_empty()
            && !folder.contains(['\\', ':', '\n', '\0'])
            && !folder
                .split('/')
                .any(|part| part.is_empty() || part.starts_with('.'))
            && root.join(folder).is_dir()
    });
    if let Some(folder) = folder {
        let packed = |known: &String| {
            let known = known.trim_end_matches('/');
            folder == known || folder.starts_with(&format!("{known}/"))
        };
        return (text.joined || !whole) && !folders.iter().any(packed);
    }
    // `base + "_b.json"`, also from a list of endings.
    let ending = names_a_file(last) && (text.joined || !whole || last.starts_with(['_', '-', '.']));
    let found = |path: &String| {
        let packed = folders
            .iter()
            .any(|folder| path.starts_with(folder.as_str()));
        packed && path.ends_with(last.as_str())
    };
    ending && last.len() <= 256 && !files.iter().any(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_in_parts_are_found_and_whole_ones_are_not() {
        let root = std::env::temp_dir().join(format!("axiom-glued-{}", std::process::id()));
        let write = |path: &str, text: &str| {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write("Models/gun_b.json", "{}");
        write("Weapons/Rifle/Fire.aanim", "{}");
        write(
            "Scripts/A.rhai",
            r#"// base + "_a.json"
fn update(ctx) { /* "Models/" + x
    */ let base = "Models/gun";
    ctx.model = base + "_b.json";
    ctx.model = "Models/gun_b.json";
    ctx.model = "Models/" + ctx.state.name;
    ctx.add_animation(`Weapons/${ctx.state.name + "}"}/Fire`);
    let ends = ["_c.json", "_d.png"];
    base += ".png";
    print("score: " + 5 + "/10"); print(`${ctx.x}/${ctx.y}`); print("say \"_e.json\"");
}"#,
        );
        let files: BTreeSet<String> = [
            "Models/gun_b.json",
            "Scripts/A.rhai",
            "Weapons/Rifle/Fire.aanim",
        ]
        .map(str::to_owned)
        .into();
        let glued = |folders: &[&str]| -> Vec<(usize, String)> {
            let folders: Vec<String> = folders.iter().map(|path| path.to_string()).collect();
            let found = Project::glued_paths(&root, &files, &folders).unwrap();
            assert!(found.iter().all(|one| one.script == "Scripts/A.rhai"));
            found.into_iter().map(|one| (one.line, one.text)).collect()
        };
        let all = [
            (4, "_b.json"),
            (6, "Models/"),
            (7, "Weapons/…/Fire"),
            (8, "_c.json"),
            (8, "_d.png"),
            (9, ".png"),
        ]
        .map(|(line, text)| (line, text.to_owned()));
        assert_eq!(glued(&[]), all);
        // What a whole folder has is no riddle.
        assert_eq!(glued(&["Models", "Weapons"]), all[3..]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
