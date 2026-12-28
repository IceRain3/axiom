//! Terrain meshes: like Unity's TerrainData asset, a Terrain component's
//! heights are generated into files under `Terrains/` (an OBJ mesh and its
//! manifest), and the object's mesh points at them. Each generation gets
//! new file names so views reload it; older generations are removed.
use axiom_core::{Error, Result};
use axiom_project::Project;
use std::fmt::Write as _;
use std::path::Path;

/// Folder of a terrain's files under the asset root.
pub(crate) fn folder(project: &Project, id: u32) -> String {
    let name = project
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .map_or("Terrain", |node| node.name.as_str());
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    format!("Terrains/{clean}-{id}")
}

/// Grey values (0..1) of an image under the asset root.
fn heightmap(root: &Path, path: &str) -> Result<(u32, u32, Vec<f32>)> {
    let file = axiom_assets::surfaces::resource_path(root, path)?;
    let bytes = std::fs::read(&file).map_err(|error| Error(format!("{path}: {error}")))?;
    let texture = axiom_assets::decode_texture(&bytes)?;
    let values = texture
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            (0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])) / 255.0
        })
        .collect();
    Ok((texture.width, texture.height, values))
}

/// Generate the terrain of object `id` in `candidate` (its Terrain
/// settings) and point the object's mesh at it.
pub fn generate(root: &Path, candidate: &mut Project, id: u32) -> Result<()> {
    let settings = candidate
        .effects
        .terrains
        .get(&id)
        .cloned()
        .ok_or_else(|| Error("the object has no Terrain".into()))?;
    let image = match settings.source {
        axiom_project::TerrainSource::Heightmap if !settings.heightmap.is_empty() => {
            Some(heightmap(root, &settings.heightmap)?)
        }
        _ => None,
    };
    let heights = settings.heights(
        image
            .as_ref()
            .map(|(width, height, values)| (*width, *height, values.as_slice())),
    );
    let n = settings.resolution as usize;
    let [width, height, length] = settings.size;
    let at = |i: usize, j: usize| heights[j.min(n - 1) * n + i.min(n - 1)] * height;
    let step = [width / (n - 1) as f32, length / (n - 1) as f32];
    let mut obj = String::with_capacity(n * n * 64);
    for j in 0..n {
        for i in 0..n {
            let x = i as f32 * step[0];
            let z = j as f32 * step[1];
            writeln!(obj, "v {x:.3} {:.3} {z:.3}", at(i, j)).expect("string");
        }
    }
    for j in 0..n {
        for i in 0..n {
            let u = i as f32 / (n - 1) as f32 * settings.tiling;
            let v = j as f32 / (n - 1) as f32 * settings.tiling;
            writeln!(obj, "vt {u:.4} {v:.4}").expect("string");
        }
    }
    for j in 0..n {
        for i in 0..n {
            let dx = (at(i + 1, j) - at(i.saturating_sub(1), j))
                / (step[0] * ((i + 1).min(n - 1) - i.saturating_sub(1)) as f32);
            let dz = (at(i, j + 1) - at(i, j.saturating_sub(1)))
                / (step[1] * ((j + 1).min(n - 1) - j.saturating_sub(1)) as f32);
            let normal = glam::Vec3::new(-dx, 1.0, -dz).normalize();
            writeln!(obj, "vn {:.3} {:.3} {:.3}", normal.x, normal.y, normal.z).expect("string");
        }
    }
    for j in 0..n - 1 {
        for i in 0..n - 1 {
            let a = j * n + i + 1;
            let b = a + 1;
            let c = a + n;
            let d = c + 1;
            // Counter-clockwise seen from above.
            writeln!(obj, "f {a}/{a}/{a} {c}/{c}/{c} {b}/{b}/{b}").expect("string");
            writeln!(obj, "f {b}/{b}/{b} {c}/{c}/{c} {d}/{d}/{d}").expect("string");
        }
    }
    axiom_assets::decode_mesh(obj.as_bytes())?;
    let folder = folder(candidate, id);
    let dir = root.join(&folder);
    std::fs::create_dir_all(&dir).map_err(|error| Error(format!("{folder}: {error}")))?;
    // The next generation number, and the old files to remove.
    let mut generation = 0u32;
    let mut old = Vec::new();
    for entry in std::fs::read_dir(&dir)
        .map_err(|error| Error(error.to_string()))?
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().to_string();
        let number = name
            .strip_prefix("terrain-")
            .or_else(|| name.strip_prefix("material-"))
            .or_else(|| name.strip_prefix("albedo-"))
            .and_then(|rest| rest.split('.').next())
            .and_then(|digits| digits.parse::<u32>().ok());
        if let Some(number) = number {
            generation = generation.max(number + 1);
            old.push(entry.path());
        }
    }
    let texture = if settings.texture.is_empty() {
        let white = dir.join("white.ppm");
        if !white.exists() {
            std::fs::write(&white, b"P3\n1 1\n255\n255 255 255\n")
                .map_err(|error| Error(error.to_string()))?;
        }
        "white.ppm".to_string()
    } else {
        let source = axiom_assets::surfaces::resource_path(root, &settings.texture)?;
        let extension = source
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let name = format!("albedo-{generation}.{extension}");
        std::fs::copy(&source, dir.join(&name)).map_err(|error| Error(error.to_string()))?;
        name
    };
    let mesh = format!("terrain-{generation}.obj");
    std::fs::write(dir.join(&mesh), obj).map_err(|error| Error(error.to_string()))?;
    let [r, g, b] = settings.color;
    let manifest = serde_json::json!({
        "mesh": format!("{folder}/{mesh}"),
        "texture": format!("{folder}/{texture}"),
        "tint": [r, g, b, 1.0],
        "pbr": {"metallic": 0.0, "roughness": 0.95, "emissive": [0.0, 0.0, 0.0]},
    });
    let manifest_name = format!("material-{generation}.json");
    std::fs::write(
        dir.join(&manifest_name),
        serde_json::to_vec_pretty(&manifest).map_err(|error| Error(error.to_string()))?,
    )
    .map_err(|error| Error(error.to_string()))?;
    let path = format!("{folder}/{manifest_name}");
    let mut store = axiom_assets::AssetStore::default();
    let loaded = store.load(root, Path::new(&path))?;
    let material = axiom_assets::MaterialSettings::from_manifest(&store.get(loaded)?.material);
    // Previous generations, unless another object still uses them.
    for file in old {
        let used = candidate.scene.nodes.iter().any(|node| {
            node.id != id
                && node
                    .asset
                    .as_deref()
                    .is_some_and(|asset| root.join(asset) == file)
        });
        if !used {
            let _ = std::fs::remove_file(file);
        }
    }
    if let Some(node) = candidate.scene.nodes.iter_mut().find(|node| node.id == id) {
        if let Some(previous) = node.asset.replace(path.clone()) {
            if previous != path
                && !candidate
                    .scene
                    .nodes
                    .iter()
                    .any(|other| other.asset.as_deref() == Some(previous.as_str()))
            {
                candidate.visual.materials.remove(&previous);
            }
        }
    }
    candidate.empty_nodes.remove(&id);
    candidate.meshes.empty_filters.remove(&id);
    candidate.visual.materials.insert(path, material);
    Ok(())
}
