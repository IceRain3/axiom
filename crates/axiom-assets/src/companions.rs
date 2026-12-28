//! Files a model needs beside it: buffers and pictures of a `.gltf`,
//! materials of an `.obj` and the pictures of those. They are found only in
//! the folder of the model or below it.
use crate::{gltf_import, import};
use axiom_core::Result;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// The most an `.mtl` file may take.
pub(crate) const MAX_MTL: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Companions {
    /// By their paths from the folder of the model.
    pub found: BTreeSet<PathBuf>,
    /// Names as the model has them.
    pub missing: BTreeSet<String>,
}

/// What a name in a model means: a file in its folder or below, written the
/// way of Windows too. A place elsewhere is looked for beside the model, as
/// exporters write where the pictures were on the author's disk.
pub(crate) fn beside(folder: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim().trim_matches('"').replace('\\', "/");
    let whole = Path::new(&name);
    let plain = !name.contains(':')
        && whole
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    let last = name.rsplit(['/', ':']).next().unwrap_or_default();
    let there = |path: &Path| import::resolve(folder, path).is_ok_and(|file| file.is_file());
    let clean: PathBuf = whole
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .collect();
    if plain && there(&clean) {
        return Some(clean);
    }
    let last = Path::new(last);
    (!last.as_os_str().is_empty() && there(last)).then(|| last.to_owned())
}

/// The picture a line of an `.mtl` names after its options: the longest rest
/// of the line that is a file, as names may have spaces.
pub(crate) fn picture_of(folder: &Path, value: &str) -> std::result::Result<PathBuf, String> {
    let value = value.trim();
    let mut rest = value;
    loop {
        if let Some(found) = beside(folder, rest) {
            return Ok(found);
        }
        match rest.split_once(char::is_whitespace) {
            Some((_, more)) => rest = more.trim_start(),
            None => break,
        }
    }
    // Nothing there: the name without the options before it.
    let mut words = value.split_whitespace().peekable();
    while let Some(option) = words.next_if(|word| word.starts_with('-')) {
        let numbers = match option {
            "-bm" | "-boost" | "-texres" | "-blendu" | "-blendv" | "-cc" | "-clamp"
            | "-imfchan" | "-type" => 1,
            "-mm" => 2,
            _ => 3,
        };
        (0..numbers).for_each(|_| {
            words.next_if(|word| !word.contains('.') || word.parse::<f32>().is_ok());
        });
    }
    Err(words.collect::<Vec<_>>().join(" "))
}

/// Values of an `.obj` or `.mtl` whose first word is one of `keys`.
fn values<'a>(text: &'a str, keys: &'a [&str]) -> impl Iterator<Item = &'a str> + 'a {
    text.lines().filter_map(|line| {
        let (key, value) = line.trim().split_once(char::is_whitespace)?;
        let known = keys.iter().any(|own| own.eq_ignore_ascii_case(key));
        known.then(|| value.trim())
    })
}

/// The `.mtl` files of an `.obj`.
pub(crate) fn materials_of(folder: &Path, obj: &str) -> Companions {
    let mut out = Companions::default();
    for value in values(obj, &["mtllib"]) {
        // One name with spaces, or several names.
        match beside(folder, value) {
            Some(file) => {
                out.found.insert(file);
            }
            None => {
                for name in value.split_whitespace() {
                    match beside(folder, name) {
                        Some(file) => {
                            out.found.insert(file);
                        }
                        None => {
                            out.missing.insert(name.to_owned());
                        }
                    }
                }
            }
        }
    }
    out
}

const PICTURES: [&str; 15] = [
    "map_Kd", "map_Ka", "map_Ks", "map_Ke", "map_Ns", "map_d", "map_Bump", "bump", "norm", "disp",
    "decal", "refl", "map_Pr", "map_Pm", "map_Tr",
];

/// Whether a word of an `.mtl` names a picture.
pub(crate) fn is_picture(key: &str) -> bool {
    PICTURES.iter().any(|own| own.eq_ignore_ascii_case(key))
}

fn of_obj(path: &Path, folder: &Path) -> Result<Companions> {
    let bytes = import::read(path, crate::MAX_MESH_BYTES as u64)?;
    let mut out = materials_of(folder, &String::from_utf8_lossy(&bytes));
    for file in out.found.clone() {
        let text = import::read(&folder.join(&file), MAX_MTL)?;
        let within = file.parent().map(Path::to_owned).unwrap_or_default();
        for value in values(&String::from_utf8_lossy(&text), &PICTURES) {
            match picture_of(&folder.join(&within), value) {
                Ok(picture) => {
                    out.found.insert(within.join(picture));
                }
                Err(name) => {
                    out.missing.insert(name);
                }
            }
        }
    }
    Ok(out)
}

fn of_gltf(path: &Path, folder: &Path) -> Result<Companions> {
    let bytes = import::read(path, gltf_import::MAX_INPUT)?;
    let mut out = Companions::default();
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        // The import tells what is wrong with it.
        return Ok(out);
    };
    let lists = ["buffers", "images"].iter();
    let entries = lists.flat_map(|key| document[key].as_array().into_iter().flatten());
    for uri in entries.filter_map(|entry| entry["uri"].as_str()) {
        if uri.starts_with("data:") {
            continue;
        }
        let name = gltf_import::percent_decode(uri).unwrap_or_else(|_| uri.to_owned());
        // The import takes no other place, so one beside is of no use.
        let file = Path::new(&name);
        match import::resolve(folder, file) {
            Ok(found) if found.is_file() => out.found.insert(file.to_owned()),
            _ => out.missing.insert(name),
        };
    }
    Ok(out)
}

/// The files a model takes from its folder. Other models are whole.
pub fn companions(path: &Path) -> Result<Companions> {
    let path = path.canonicalize().map_err(import::io_error)?;
    let folder = path.parent().unwrap_or(Path::new("."));
    let extension = path.extension().map(|text| text.to_ascii_lowercase());
    match extension.as_deref().and_then(|text| text.to_str()) {
        Some("gltf") => of_gltf(&path, folder),
        Some("obj") => of_obj(&path, folder),
        _ => Ok(Companions::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_name_the_files_they_need() {
        let folder = std::env::temp_dir().join(format!("axiom-companions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("tex")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
        for name in ["my wall.png", "tex/n.png", "data one.bin", "rough.png"] {
            write(name, "x");
        }
        write(
            "house.mtl",
            "newmtl a\nmap_Kd my wall.png\nmap_Bump -bm 0.5 tex\\n.png\n\
             map_Pr C:\\Users\\me\\rough.png\nmap_Ks -s 1 1 1 lost one.png\n",
        );
        write("house.obj", "mtllib house.mtl none.mtl\nv 0 0 0\n");
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<BTreeSet<_>>();
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let found = companions(&folder.join("house.obj")).unwrap();
        assert_eq!(
            found.found,
            paths(&["house.mtl", "my wall.png", "tex/n.png", "rough.png"])
        );
        assert_eq!(found.missing, names(&["lost one.png", "none.mtl"]));
        write(
            "ship.gltf",
            r#"{"buffers": [{"uri": "data%20one.bin"}, {"uri": "data:;base64,AA=="}],
                "images": [{"uri": "tex/n.png"}, {"uri": "../up.png"}, {"bufferView": 1}]}"#,
        );
        let found = companions(&folder.join("ship.gltf")).unwrap();
        assert_eq!(found.found, paths(&["data one.bin", "tex/n.png"]));
        assert_eq!(found.missing, names(&["../up.png"]));
        write("whole.fbx", "x");
        assert_eq!(
            companions(&folder.join("whole.fbx")).unwrap(),
            Companions::default()
        );
        assert!(companions(&folder.join("nothing.obj")).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
