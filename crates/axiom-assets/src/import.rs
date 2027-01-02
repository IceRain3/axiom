use crate::{Mesh, Texture, Vertex, MAX_INDICES, MAX_TEXTURE_SIDE, MAX_VERTICES};
use axiom_core::{Error, Result};
use glam::Vec3;
use std::io::{BufReader, Cursor, Read};
use std::path::{Component, Path, PathBuf};

pub(crate) fn io_error(error: std::io::Error) -> Error {
    Error(error.to_string())
}

pub(crate) fn resolve(root: &Path, path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(Error("asset path must be relative to the root".into()));
    }
    // Push component by component: a canonical Windows root is a verbatim
    // `\\?\` path, where a `/` inside a joined string is not a separator.
    let mut full = root.to_path_buf();
    for part in path.components() {
        if let Component::Normal(name) = part {
            full.push(name);
        }
    }
    let path = full.canonicalize().map_err(|error| {
        Error(format!(
            "{}: {error}",
            path.to_string_lossy().replace('\\', "/")
        ))
    })?;
    if !path.starts_with(root) || !path.is_file() {
        return Err(Error("asset path is outside the root or not a file".into()));
    }
    Ok(path)
}

#[cfg(test)]
mod resolve_tests {
    #[test]
    fn nested_paths_resolve_and_missing_files_are_named() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .canonicalize()
            .unwrap();
        let found = super::resolve(&root, std::path::Path::new("src/import.rs")).unwrap();
        assert!(found.ends_with("import.rs"));
        let missing = super::resolve(&root, std::path::Path::new("textures/none.png"))
            .unwrap_err()
            .0;
        assert!(missing.starts_with("textures/none.png: "), "{missing}");
    }
}

pub(crate) fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path).map_err(io_error)?;
    let size = file.metadata().map_or(0, |meta| meta.len());
    let mut bytes = Vec::with_capacity(size.min(limit) as usize);
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > limit {
        return Err(too_large(size.max(limit + 1), limit));
    }
    Ok(bytes)
}

/// What to say of a file that is larger than it may be.
pub(crate) fn too_large(size: u64, limit: u64) -> Error {
    let mib = |bytes: u64| bytes as f64 / f64::from(1 << 20);
    Error(format!(
        "the file has {:.1} MiB, {} MiB is the most one is read with: save it smaller, or in parts",
        mib(size).max(mib(limit) + 0.1),
        mib(limit).ceil()
    ))
}

/// The largest number a model may have in it.
const MAX_NUMBER: f32 = 1e6;

/// Import triangulated OBJ groups into one indexed mesh.
pub fn decode_mesh(bytes: &[u8]) -> Result<Mesh> {
    decode_mesh_noted(bytes).map(|(mesh, _)| mesh)
}

/// [`decode_mesh`], and what was wrong with the file and put right: normals
/// that are missing or have no length are worked out from the faces, missing
/// places in the texture are zero.
pub fn decode_mesh_noted(bytes: &[u8]) -> Result<(Mesh, Vec<String>)> {
    if bytes.len() > crate::MAX_MESH_BYTES {
        return Err(Error(format!(
            "the model takes {} MiB of at most {}; make it simpler or split it",
            bytes.len().div_ceil(1 << 20),
            crate::MAX_MESH_BYTES >> 20
        )));
    }
    // What the reader stumbled over, by the line of the file.
    let explained = |why: &str| {
        let found = explain(&String::from_utf8_lossy(bytes));
        Error(found.unwrap_or_else(|| why.to_owned()))
    };
    let (models, materials) = tobj::load_obj_buf(
        &mut BufReader::new(Cursor::new(bytes)),
        &tobj::GPU_LOAD_OPTIONS,
        |_| Err(tobj::LoadError::OpenFileFailed),
    )
    .map_err(|error| explained(&error.to_string()))?;
    // MTL files are intentionally unsupported: the Axiom manifest supplies material data.
    materials.map_err(|error| explained(&error.to_string()))?;
    let mut result = Mesh {
        vertices: Vec::new(),
        indices: Vec::new(),
    };
    // Vertices whose normal is of no use.
    let mut bare = Vec::new();
    let mut flat = false;
    for model in models {
        let mesh = model.mesh;
        let count = mesh.positions.len() / 3;
        if count > MAX_VERTICES - result.vertices.len()
            || mesh.indices.len() > MAX_INDICES - result.indices.len()
        {
            return Err(Error(format!(
                "the model has more than {MAX_VERTICES} vertices or {} triangles; make it simpler or split it",
                MAX_INDICES / 3
            )));
        }
        let (normals, uvs) = (!mesh.normals.is_empty(), !mesh.texcoords.is_empty());
        if count == 0
            || mesh.positions.len() != count * 3
            || normals && mesh.normals.len() != count * 3
            || uvs && mesh.texcoords.len() != count * 2
            || mesh.indices.is_empty()
            || !mesh.indices.len().is_multiple_of(3)
        {
            return Err(explained("the faces of the model do not fit its vertices"));
        }
        flat |= !uvs;
        let base = result.vertices.len() as u32;
        for i in 0..count {
            let three = |values: &[f32]| [values[i * 3], values[i * 3 + 1], values[i * 3 + 2]];
            let good = |values: &[f32]| {
                values
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= MAX_NUMBER)
            };
            let position = three(&mesh.positions);
            let mut normal = if normals {
                three(&mesh.normals)
            } else {
                [0.0; 3]
            };
            let uv = match uvs {
                true => [mesh.texcoords[i * 2], 1.0 - mesh.texcoords[i * 2 + 1]],
                false => [0.0; 2],
            };
            if !good(&position) || !good(&uv) {
                return Err(explained("a vertex of the model is out of range"));
            }
            if !good(&normal) || normal.iter().map(|v| v * v).sum::<f32>() < 1e-8 {
                normal = [0.0; 3];
                bare.push(result.vertices.len());
            }
            result.vertices.push(Vertex {
                position,
                normal,
                uv,
            });
        }
        for index in mesh.indices {
            if index as usize >= count {
                return Err(explained("a face names a vertex that is not there"));
            }
            result.indices.push(base + index);
        }
    }
    if result.indices.is_empty() {
        return Err(explained("the model has no triangles"));
    }
    let mut notes = Vec::new();
    if !bare.is_empty() {
        give_normals(&mut result, &bare);
        notes.push(format!(
            "{} of {} vertices had no usable normal; it was worked out from the faces",
            bare.len(),
            result.vertices.len()
        ));
    }
    if flat {
        notes.push("the model has no texture coordinates; pictures are not seen on it".into());
    }
    Ok((result, notes))
}

/// Normals from the faces around, each by its angle there. Vertices in one
/// place share theirs.
fn give_normals(mesh: &mut Mesh, bare: &[usize]) {
    use std::collections::HashMap;
    let place = |vertex: &Vertex| vertex.position.map(|v| (v + 0.0).to_bits());
    let mut sums: HashMap<[u32; 3], Vec3> = bare
        .iter()
        .map(|at| (place(&mesh.vertices[*at]), Vec3::ZERO))
        .collect();
    for face in mesh.indices.as_chunks::<3>().0 {
        let corners = face.map(|at| mesh.vertices[at as usize]);
        let [a, b, c] = corners.map(|corner| Vec3::from_array(corner.position));
        // A sliver has no side to look to.
        let Some(normal) = (b - a).cross(c - a).try_normalize() else {
            continue;
        };
        for (corner, sides) in corners
            .iter()
            .zip([[b - a, c - a], [c - b, a - b], [a - c, b - c]])
        {
            if let Some(sum) = sums.get_mut(&place(corner)) {
                *sum += normal * sides[0].angle_between(sides[1]);
            }
        }
    }
    for at in bare {
        let sum = sums[&place(&mesh.vertices[*at])];
        // Nothing but slivers around: up is as good as any.
        mesh.vertices[*at].normal = sum.normalize_or(Vec3::Y).to_array();
    }
}

/// The first thing in the text of an OBJ that cannot be read, with its line.
fn explain(text: &str) -> Option<String> {
    let mut counts = [0i64; 3];
    let mut faces = 0;
    for (at, line) in text.lines().enumerate() {
        let told = |why: String| Some(format!("line {}: {why}", at + 1));
        let line = line.split('#').next().unwrap_or_default();
        let mut words = line.split_whitespace();
        let Some(kind) = words.next() else {
            continue;
        };
        let list = ["v", "vt", "vn"].iter().position(|own| *own == kind);
        if let Some(list) = list {
            let needed = [3, 2, 3][list];
            let mut numbers = 0;
            for word in words.take(needed) {
                match word.parse::<f32>() {
                    Ok(v) if list == 2 || v.is_finite() && v.abs() <= MAX_NUMBER => numbers += 1,
                    Ok(_) => return told(format!("{word} is out of range, at most {MAX_NUMBER}")),
                    Err(_) => return told(format!("{word} is not a number")),
                }
            }
            if numbers < needed {
                return told(format!("{kind} needs {needed} numbers, it has {numbers}"));
            }
            counts[list] += 1;
        } else if kind == "f" {
            faces += 1;
            let mut corners = 0;
            for corner in words {
                corners += 1;
                for (list, index) in corner.split('/').enumerate().take(3) {
                    if index.is_empty() && list > 0 {
                        continue;
                    }
                    let Ok(index) = index.parse::<i64>() else {
                        return told(format!("{corner} is not a corner of a face"));
                    };
                    let there = counts[list];
                    if index == 0 || index > there || -index > there {
                        let what = ["vertex", "texture coordinate", "normal"][list];
                        return told(format!(
                            "the face names {what} {index}, up to here there are {there}"
                        ));
                    }
                }
            }
            if corners < 3 {
                return told(format!("a face needs 3 corners, it has {corners}"));
            }
        }
    }
    (faces == 0).then(|| "the file has no faces (lines that begin with f)".into())
}

/// The mean of the pixels that fall into each of the smaller picture.
pub(crate) fn shrink(texture: &Texture, width: u32, height: u32) -> Vec<u8> {
    let pixels: image::ImageBuffer<image::Rgba<u8>, &[u8]> =
        image::ImageBuffer::from_raw(texture.width, texture.height, texture.rgba.as_slice())
            .expect("validated texture");
    image::imageops::thumbnail(&pixels, width, height).into_raw()
}

/// The pixels of a picture across and down, from the beginning of its file.
pub fn picture_size(file: &std::path::Path) -> Result<[u32; 2]> {
    let reader = image::ImageReader::open(file).map_err(io_error)?;
    let reader = reader.with_guessed_format().map_err(io_error)?;
    let size = reader.into_dimensions();
    let (width, height) = size.map_err(|error| Error(error.to_string()))?;
    Ok([width, height])
}

pub fn decode_texture(bytes: &[u8]) -> Result<Texture> {
    if bytes.len() as u64 > crate::picture::MAX_FILE_BYTES {
        return Err(too_large(
            bytes.len() as u64,
            crate::picture::MAX_FILE_BYTES,
        ));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(io_error)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_SIDE);
    limits.max_image_height = Some(MAX_TEXTURE_SIDE);
    // The pixels of the largest picture, and room to decode them.
    limits.max_alloc = Some(u64::from(MAX_TEXTURE_SIDE).pow(2) * 4 + (256 << 20));
    reader.limits(limits);
    let rgba = reader
        .decode()
        .map_err(|error| Error(error.to_string()))?
        .into_rgba8();
    let texture = Texture {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    };
    texture.validate()?;
    Ok(texture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_pictures_are_read_and_made_to_fit() {
        let side = 3000;
        let image = image::RgbaImage::from_fn(side, 10, |x, _| {
            image::Rgba([if x < side / 2 { 200 } else { 40 }, 0, 0, 255])
        });
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let texture = decode_texture(png.get_ref()).unwrap();
        assert_eq!((texture.width, texture.height), (3000, 10));
        assert!(matches!(
            texture.fitted(3000),
            std::borrow::Cow::Borrowed(_)
        ));
        let small = texture.fitted(300).into_owned();
        assert_eq!((small.width, small.height), (300, 1));
        small.validate().unwrap();
        assert_eq!((small.rgba[0], small.rgba[299 * 4]), (200, 40));
        assert_eq!(texture.fitted(1).rgba.len(), 4);
    }

    #[test]
    fn a_file_that_is_too_large_says_how_large_it_may_be() {
        let path = std::env::temp_dir().join(format!("axiom-large-{}", std::process::id()));
        std::fs::write(&path, vec![0; (3 << 20) + 200_000]).unwrap();
        assert_eq!(read(&path, 4 << 20).unwrap().len(), (3 << 20) + 200_000);
        let error = read(&path, 2 << 20).unwrap_err().0;
        assert!(error.contains("has 3.2 MiB, 2 MiB is the most"), "{error}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        assert!(decode_mesh(b"not a model").is_err());
        assert!(decode_texture(b"not an image").is_err());
        assert!(Texture {
            width: 2,
            height: 2,
            rgba: vec![0; 4]
        }
        .validate()
        .is_err());
    }

    /// Two faces of a roof: one good normal, others of no length.
    #[test]
    fn normals_of_no_use_come_from_the_faces() {
        let roof = |normals: &str, faces: &str| {
            let text = format!(
                "v 0 0 0\nv 0 0 2\nv 1 1 0\nv 1 1 2\nv 2 0 0\nv 2 0 2\nvt 0 0\n{normals}{faces}"
            );
            decode_mesh_noted(text.as_bytes()).unwrap()
        };
        let faces = "f 1/1/1 2/1/1 4/1/1 3/1/1\nf 3/1/1 4/1/1 6/1/1 5/1/1\n";
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        let half = 0.5f32.sqrt();
        for normals in ["vn 0 0 0\n", "vn NaN 0 0\n", "vn 1e9 0 0\n"] {
            let (mesh, notes) = roof(normals, faces);
            mesh.validate().unwrap();
            assert_eq!(notes.len(), 1);
            assert!(notes[0].contains("6 of 6"), "{notes:?}");
            for vertex in &mesh.vertices {
                let wanted = match vertex.position[0] {
                    0.0 => [-half, half, 0.0],
                    2.0 => [half, half, 0.0],
                    // Both sides meet there.
                    _ => [0.0, 1.0, 0.0],
                };
                assert!(close(vertex.normal, wanted), "{vertex:?}");
            }
        }
        // Only the bad ones are replaced.
        let some = "f 1/1/2 2/1/2 4/1/1 3/1/1\n";
        let (mesh, notes) = roof("vn 0 0 0\nvn 1 0 0\n", some);
        assert!(notes[0].contains("2 of 4"), "{notes:?}");
        let kept = mesh
            .vertices
            .iter()
            .filter(|own| own.normal == [1.0, 0.0, 0.0]);
        assert_eq!(kept.count(), 2);
        // None at all, no picture either, and a sliver without a side.
        let (mesh, notes) =
            decode_mesh_noted(b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\nv 3 0 0\nf 1 2 4\n").unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(mesh.vertices[2].normal, [0.0, 0.0, 1.0]);
        mesh.validate().unwrap();
        let (_, notes) = roof("vn 0 1 0\n", faces);
        assert!(notes.is_empty());
    }

    #[test]
    fn what_cannot_be_read_is_told_with_its_line() {
        let start = "# a model\nv 0 0 0\nv 1 0 0\nv 0 1 0\n";
        for (rest, why) in [
            ("v 1 2\nf 1 2 4\n", "line 5: v needs 3 numbers, it has 2"),
            ("v 1 x 2\nf 1 2 3\n", "line 5: x is not a number"),
            (
                "v 1 9e9 2\nf 1 2 4\n",
                "line 5: 9e9 is out of range, at most 1000000",
            ),
            (
                "f 1 2 7\n",
                "line 5: the face names vertex 7, up to here there are 3",
            ),
            ("f 1 2 3\nf 1 2 -4\n", "line 6: the face names vertex -4"),
            (
                "vt 0 0\nf 1/1 2/1 3/5\n",
                "line 6: the face names texture coordinate 5",
            ),
            ("f 1 2 b\n", "line 5: b is not a corner of a face"),
            ("", "the file has no faces"),
        ] {
            let error = decode_mesh(format!("{start}{rest}").as_bytes())
                .unwrap_err()
                .0;
            assert!(error.starts_with(why), "{rest}: {error}");
        }
    }
}
