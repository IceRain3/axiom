//! Explicit host-side glTF skin import with preserved vertex/joint indices.
use crate::{
    skin::{Influence, SkinDefinition, SkinPlayer, MAX_JOINTS},
    Clip, Interpolation, Keyframe, Track, MAX_KEYS, MAX_TRACKS,
};
use axiom_assets::{
    gltf_import::{native_transform, GltfSource},
    Asset,
};
use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, MAX_NODES};
use glam::{EulerRot, Mat4, Quat};
use gltf::animation::util::ReadOutputs;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub struct ImportedSkin {
    pub asset: Asset,
    pub rig: Scene,
    pub clip: Clip,
    pub definition: SkinDefinition,
    mesh_inverse: Mat4,
    inverse_binds: Vec<Mat4>,
}

impl ImportedSkin {
    pub fn player(&self) -> Result<SkinPlayer> {
        SkinPlayer::with_inverse_binds(
            &self.asset.mesh,
            &self.rig,
            self.clip.clone(),
            self.definition.clone(),
            self.mesh_inverse,
            &self.inverse_binds,
        )
    }
}

fn id(index: usize) -> Result<u32> {
    u32::try_from(index)
        .ok()
        .and_then(|index| index.checked_add(1))
        .ok_or_else(|| Error("glTF node index exceeds native ID space".into()))
}

fn visit(
    node: gltf::Node<'_>,
    parent: Option<u32>,
    depth: usize,
    seen: &mut BTreeSet<u32>,
    doc: &mut Document,
) -> Result<()> {
    let node_id = id(node.index())?;
    if depth > 32 || doc.nodes.len() >= MAX_NODES || !seen.insert(node_id) {
        return Err(Error("invalid or oversized glTF rig hierarchy".into()));
    }
    doc.nodes.push(Node {
        id: node_id,
        parent,
        name: node
            .name()
            .filter(|name| !name.trim().is_empty())
            .map_or_else(
                || format!("Node {node_id}"),
                |name| name.chars().take(128).collect(),
            ),
        transform: native_transform(&node)?,
        asset: None,
    });
    for child in node.children() {
        visit(child, Some(node_id), depth + 1, seen, doc)?;
    }
    Ok(())
}

struct Channels {
    track: Track,
    properties: [bool; 3],
}

/// Import one selected skinned mesh node and one animation from the default
/// glTF scene. Single primitive, positive uniform local scale, four weights.
/// Channels on one node must share time samples and interpolation.
pub fn load(path: &Path, mesh_node: usize, animation_index: usize) -> Result<ImportedSkin> {
    let source = GltfSource::open(path)?;
    let document = source.document();
    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .ok_or_else(|| Error("glTF has no scene".into()))?;
    let mut rig_doc = Document::default();
    let mut seen = BTreeSet::new();
    for node in scene.nodes() {
        visit(node, None, 1, &mut seen, &mut rig_doc)?;
    }
    let rig = Scene::new(rig_doc)?;
    let mesh_node_id = id(mesh_node)?;
    let mesh_inverse = rig.world_matrix(mesh_node_id)?.inverse();
    let node = document
        .nodes()
        .nth(mesh_node)
        .ok_or_else(|| Error("unknown glTF mesh node".into()))?;
    let skin = node
        .skin()
        .ok_or_else(|| Error("selected node has no skin".into()))?;
    let mesh = node
        .mesh()
        .ok_or_else(|| Error("selected node has no mesh".into()))?;
    if mesh.primitives().len() != 1 || node.weights().is_some() {
        return Err(Error(
            "native skin import requires one non-morph primitive".into(),
        ));
    }
    let primitive = mesh.primitives().next().expect("checked primitive count");
    if primitive.get(&gltf::Semantic::Joints(1)).is_some()
        || primitive.get(&gltf::Semantic::Weights(1)).is_some()
    {
        return Err(Error(
            "more than four joint influences are unsupported".into(),
        ));
    }
    let asset = source.primitive_asset(primitive.clone())?;
    let data = |buffer: gltf::Buffer<'_>| source.buffers().get(buffer.index()).map(Vec::as_slice);
    let reader = primitive.reader(data);
    let joints: Vec<_> = skin
        .joints()
        .map(|node| id(node.index()))
        .collect::<Result<_>>()?;
    if joints.is_empty() || joints.len() > MAX_JOINTS {
        return Err(Error("glTF joint count exceeds native limits".into()));
    }
    if skin
        .inverse_bind_matrices()
        .is_some_and(|accessor| accessor.count() != joints.len())
    {
        return Err(Error("glTF inverse bind count mismatch".into()));
    }
    let inverse_binds: Vec<_> = match skin.reader(data).read_inverse_bind_matrices() {
        Some(matrices) => matrices
            .map(|matrix| Mat4::from_cols_array_2d(&matrix))
            .collect(),
        None if skin.inverse_bind_matrices().is_none() => vec![Mat4::IDENTITY; joints.len()],
        None => return Err(Error("unreadable glTF inverse bind data".into())),
    };
    let joint_indices = reader
        .read_joints(0)
        .ok_or_else(|| Error("missing JOINTS_0".into()))?;
    let weights = reader
        .read_weights(0)
        .ok_or_else(|| Error("missing WEIGHTS_0".into()))?;
    let influences: Vec<_> = joint_indices
        .into_u16()
        .zip(weights.into_f32())
        .map(|(joints, mut weights)| {
            let total: f32 = weights.iter().sum();
            // Quantized normalized attributes can differ slightly from one.
            if (total - 1.0).abs() <= 0.02
                && weights.iter().all(|weight| (0.0..=1.0).contains(weight))
            {
                for weight in &mut weights {
                    *weight /= total;
                }
            }
            Influence { joints, weights }
        })
        .collect();
    let position_count = asset.mesh.vertices.len();
    if primitive
        .get(&gltf::Semantic::Joints(0))
        .is_none_or(|accessor| accessor.count() != position_count)
        || primitive
            .get(&gltf::Semantic::Weights(0))
            .is_none_or(|accessor| accessor.count() != position_count)
    {
        return Err(Error("glTF skin attribute count mismatch".into()));
    }
    let locals: BTreeMap<_, _> = rig
        .document()
        .nodes
        .iter()
        .map(|node| (node.id, node))
        .collect();
    let mut mesh_ancestors = BTreeSet::new();
    let mut next = Some(mesh_node_id);
    while let Some(node) = next {
        mesh_ancestors.insert(node);
        next = locals[&node].parent;
    }
    let animation = document
        .animations()
        .nth(animation_index)
        .ok_or_else(|| Error("unknown glTF animation".into()))?;
    let mut channels: BTreeMap<u32, Channels> = BTreeMap::new();
    let mut key_count = 0;
    let mut duration = 0.01_f32;
    for channel in animation.channels() {
        let node = id(channel.target().node().index())?;
        let local = locals
            .get(&node)
            .ok_or_else(|| Error("animation target is outside selected scene".into()))?
            .transform;
        if mesh_ancestors.contains(&node) {
            return Err(Error(
                "animation of the mesh node or its ancestors is unsupported".into(),
            ));
        }
        let interpolation = match channel.sampler().interpolation() {
            gltf::animation::Interpolation::Linear => Interpolation::Linear,
            gltf::animation::Interpolation::Step => Interpolation::Step,
            _ => return Err(Error("cubic glTF animation is unsupported".into())),
        };
        let count = channel.sampler().input().count();
        if count == 0 || count > MAX_KEYS || channel.sampler().output().count() != count {
            return Err(Error("invalid glTF animation sampler dimensions".into()));
        }
        let reader = channel.reader(data);
        let times: Vec<_> = reader
            .read_inputs()
            .ok_or_else(|| Error("unreadable glTF animation times".into()))?
            .collect();
        if times.len() != count
            || times.iter().any(|time| !(0.0..=600.0).contains(time))
            || times.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(Error("invalid glTF key times".into()));
        }
        duration = duration.max(*times.last().expect("checked key count"));
        if !channels.contains_key(&node) {
            if channels.len() >= MAX_TRACKS || count > MAX_KEYS - key_count {
                return Err(Error(
                    "glTF animation exceeds native track/key budget".into(),
                ));
            }
            key_count += count;
        }
        let entry = channels.entry(node).or_insert_with(|| Channels {
            track: Track {
                node,
                interpolation,
                keys: times
                    .iter()
                    .map(|&time| Keyframe {
                        time,
                        transform: local,
                    })
                    .collect(),
            },
            properties: [false; 3],
        });
        if entry.track.interpolation != interpolation
            || !entry
                .track
                .keys
                .iter()
                .map(|key| key.time)
                .eq(times.iter().copied())
        {
            return Err(Error(
                "glTF channels on one node need matching key times and interpolation".into(),
            ));
        }
        match reader
            .read_outputs()
            .ok_or_else(|| Error("unreadable glTF animation values".into()))?
        {
            ReadOutputs::Translations(values) => {
                if std::mem::replace(&mut entry.properties[0], true) {
                    return Err(Error("duplicate translation channel".into()));
                }
                for (key, translation) in entry.track.keys.iter_mut().zip(values) {
                    key.transform.translation = translation;
                }
            }
            ReadOutputs::Rotations(values) => {
                if std::mem::replace(&mut entry.properties[1], true) {
                    return Err(Error("duplicate rotation channel".into()));
                }
                for (key, value) in entry.track.keys.iter_mut().zip(values.into_f32()) {
                    let rotation = Quat::from_array(value);
                    if !rotation.is_finite() || (rotation.length_squared() - 1.0).abs() > 0.01 {
                        return Err(Error("invalid glTF rotation key".into()));
                    }
                    let (x, y, z) = rotation.normalize().to_euler(EulerRot::XYZ);
                    key.transform.rotation = [x, y, z];
                }
            }
            ReadOutputs::Scales(values) => {
                if std::mem::replace(&mut entry.properties[2], true) {
                    return Err(Error("duplicate scale channel".into()));
                }
                for (key, scale) in entry.track.keys.iter_mut().zip(values) {
                    if scale.iter().any(|value| !(0.001..=1000.0).contains(value))
                        || (scale[0] - scale[1]).abs() > 1e-5
                        || (scale[0] - scale[2]).abs() > 1e-5
                    {
                        return Err(Error("nonuniform animated scale is unsupported".into()));
                    }
                    key.transform.scale = scale[0];
                }
            }
            ReadOutputs::MorphTargetWeights(_) => {
                return Err(Error("morph animation is unsupported".into()))
            }
        }
    }
    let clip = Clip {
        version: 1,
        name: animation
            .name()
            .filter(|name| !name.trim().is_empty())
            .map_or_else(
                || format!("Animation {animation_index}"),
                |name| name.chars().take(128).collect(),
            ),
        duration,
        tracks: channels
            .into_values()
            .map(|channel| channel.track)
            .collect(),
    };
    clip.validate()?;
    let result = ImportedSkin {
        asset,
        rig,
        clip,
        definition: SkinDefinition { joints, influences },
        mesh_inverse,
        inverse_binds,
    };
    result.player()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn imports_joint_weights_inverse_binds_and_rotation() {
        let path = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/gltf/skin.gltf"
        ));
        let imported = load(path, 2, 0).unwrap();
        assert_eq!(imported.definition.joints, [1, 2]);
        assert_eq!(imported.asset.mesh.indices, [0, 1, 2]);
        assert_eq!(imported.definition.influences[0].joints[0], 1);
        let mut player = imported.player().unwrap();
        assert_eq!(player.vertices()[0].position, [2.0, 0.0, 0.0]);
        player.seek(1.0).unwrap();
        assert!(
            (Vec3::from_array(player.vertices()[0].position) - Vec3::new(1.0, 1.0, 0.0)).length()
                < 1e-5
        );
        assert!(load(path, 0, 0).is_err());
        assert!(load(path, 2, 99).is_err());
    }
}
