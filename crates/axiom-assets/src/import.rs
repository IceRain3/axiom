use crate::{Mesh, Texture, Vertex, MAX_INDICES, MAX_TEXTURE_SIDE, MAX_VERTICES};
use axiom_core::{Error, Result};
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
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(io_error)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > limit {
        return Err(Error("asset file exceeds byte limit".into()));
    }
    Ok(bytes)
}

/// Import triangulated OBJ groups into one indexed mesh. Normals and UVs are required.
pub fn decode_mesh(bytes: &[u8]) -> Result<Mesh> {
    if bytes.len() > crate::MAX_MESH_BYTES {
        return Err(Error("OBJ exceeds byte limit".into()));
    }
    let (models, materials) = tobj::load_obj_buf(
        &mut BufReader::new(Cursor::new(bytes)),
        &tobj::GPU_LOAD_OPTIONS,
        |_| Err(tobj::LoadError::OpenFileFailed),
    )
    .map_err(|error| Error(error.to_string()))?;
    // MTL files are intentionally unsupported: the Axiom manifest supplies material data.
    materials.map_err(|error| Error(error.to_string()))?;
    let mut result = Mesh {
        vertices: Vec::new(),
        indices: Vec::new(),
    };
    for model in models {
        let mesh = model.mesh;
        let count = mesh.positions.len() / 3;
        if count == 0
            || mesh.positions.len() != count * 3
            || mesh.normals.len() != count * 3
            || mesh.texcoords.len() != count * 2
            || mesh.indices.is_empty()
            || !mesh.indices.len().is_multiple_of(3)
            || count > MAX_VERTICES - result.vertices.len()
            || mesh.indices.len() > MAX_INDICES - result.indices.len()
        {
            return Err(Error("invalid OBJ mesh or missing normals/UVs".into()));
        }
        let base = result.vertices.len() as u32;
        for i in 0..count {
            let position = [
                mesh.positions[i * 3],
                mesh.positions[i * 3 + 1],
                mesh.positions[i * 3 + 2],
            ];
            let normal = [
                mesh.normals[i * 3],
                mesh.normals[i * 3 + 1],
                mesh.normals[i * 3 + 2],
            ];
            let uv = [mesh.texcoords[i * 2], 1.0 - mesh.texcoords[i * 2 + 1]];
            if position
                .iter()
                .chain(&normal)
                .chain(&uv)
                .any(|v| !v.is_finite() || v.abs() > 1e6)
                || normal.iter().map(|v| v * v).sum::<f32>() < 1e-8
            {
                return Err(Error("invalid OBJ vertex".into()));
            }
            result.vertices.push(Vertex {
                position,
                normal,
                uv,
            });
        }
        for index in mesh.indices {
            if index as usize >= count {
                return Err(Error("OBJ index outside vertex range".into()));
            }
            result.indices.push(base + index);
        }
    }
    if result.indices.is_empty() {
        return Err(Error("OBJ contains no triangles".into()));
    }
    Ok(result)
}

/// The mean of the pixels that fall into each of the smaller picture.
pub(crate) fn shrink(texture: &Texture, width: u32, height: u32) -> Vec<u8> {
    let pixels: image::ImageBuffer<image::Rgba<u8>, &[u8]> =
        image::ImageBuffer::from_raw(texture.width, texture.height, texture.rgba.as_slice())
            .expect("validated texture");
    image::imageops::thumbnail(&pixels, width, height).into_raw()
}

pub fn decode_texture(bytes: &[u8]) -> Result<Texture> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(Error("texture exceeds byte limit".into()));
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
    fn invalid_inputs_are_rejected() {
        assert!(decode_mesh(b"not a model").is_err());
        assert!(decode_mesh(b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").is_err());
        assert!(decode_texture(b"not an image").is_err());
        assert!(Texture {
            width: 2,
            height: 2,
            rgba: vec![0; 4]
        }
        .validate()
        .is_err());
    }
}
