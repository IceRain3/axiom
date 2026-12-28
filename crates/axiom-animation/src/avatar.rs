//! What a model's skeleton is (Unity's Avatar): whether it is a humanoid,
//! how its bones stand when nothing moves them, and which bone is which part
//! of a body. A file beside the model (`avatar.aavatar`), made by its import
//! and corrected by hand where the names of the bones say too little.
use crate::humanoid::{self, Bones, Humanoid};
use crate::model::{bone_key, ModelSkin, RestBone, MAX_RIG_NODES};
use axiom_core::{Error, Result};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The name of the file in the folder of a model.
pub const AVATAR_FILE: &str = "avatar.aavatar";
const MAX_FILE: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarKind {
    /// Clips of other humanoids are carried over to its bones.
    Humanoid,
    /// Clips play as they are, with every shift of every bone.
    Generic,
    /// No skeleton to speak of: like `Generic`.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Avatar {
    pub version: u32,
    pub kind: AvatarKind,
    /// The bones in the pose the mesh was made in, parents first.
    pub skeleton: Vec<RestBone>,
    /// Parts of the body by name ([`Avatar::PARTS`]) and the paths of their
    /// bones.
    #[serde(default)]
    pub parts: BTreeMap<String, String>,
}

impl Avatar {
    /// Parts of one side, `L.` or `R.` before them.
    const SIDED: [&'static str; 23] = [
        "shoulder",
        "upper_arm",
        "lower_arm",
        "hand",
        "upper_leg",
        "lower_leg",
        "foot",
        "toes",
        "thumb1",
        "thumb2",
        "thumb3",
        "index1",
        "index2",
        "index3",
        "middle1",
        "middle2",
        "middle3",
        "ring1",
        "ring2",
        "ring3",
        "little1",
        "little2",
        "little3",
    ];

    /// Every part a bone can be, in the order of a list for people. The
    /// spine is what lies between the hips and the arms.
    pub fn parts() -> impl Iterator<Item = String> {
        let middle = ["hips", "neck", "head"].map(str::to_owned);
        let sides = ["L", "R"].into_iter();
        let sided = sides.flat_map(|side| Self::SIDED.map(|part| format!("{side}.{part}")));
        middle.into_iter().chain(sided)
    }

    /// Whether a humanoid cannot do without a part.
    pub fn required(part: &str) -> bool {
        part == "hips" || humanoid::REQUIRED.contains(&part)
    }

    /// The avatar of a skeleton: a humanoid when its arms and legs are found
    /// by the names of the bones.
    pub fn of(skeleton: Vec<RestBone>) -> Self {
        let mut avatar = Self {
            version: 1,
            kind: AvatarKind::Generic,
            skeleton,
            parts: BTreeMap::new(),
        };
        if avatar.detect() {
            avatar.kind = AvatarKind::Humanoid;
        }
        avatar
    }

    /// The avatar of an imported model: `nodes` as its file has them, and
    /// skins by the node of their mesh. The file may have been saved in the
    /// middle of a clip; what the mesh was hung on its bones with tells how
    /// they stood then.
    pub fn of_model(mut nodes: Vec<RestBone>, skins: &[(usize, &ModelSkin)]) -> Self {
        let local = |bone: &RestBone| {
            Mat4::from_scale_rotation_translation(
                Vec3::from(bone.scale),
                Quat::from_array(bone.rotation).normalize(),
                Vec3::from(bone.translation),
            )
        };
        let mut world: Vec<Mat4> = Vec::with_capacity(nodes.len());
        for bone in &nodes {
            let parent = bone.parent.map_or(Mat4::IDENTITY, |parent| world[parent]);
            world.push(parent * local(bone));
        }
        let index: BTreeMap<&str, usize> = nodes
            .iter()
            .enumerate()
            .map(|(index, bone)| (bone.path.as_str(), index))
            .collect();
        let mut bound: BTreeMap<usize, Mat4> = BTreeMap::new();
        for (mesh, skin) in skins {
            let joints: Vec<(usize, Mat4)> = skin
                .joints
                .iter()
                .zip(&skin.inverse_binds)
                .filter_map(|(path, inverse)| {
                    let bind = Mat4::from_cols_array(inverse).inverse();
                    let bone = *index.get(path.as_str())?;
                    bind.is_finite().then_some((bone, bind))
                })
                .collect();
            // Some files hang the mesh where its node is, others where the
            // model begins: what is closer to the bones.
            let place = |matrix: Mat4| matrix.w_axis.truncate();
            let apart = |from: Mat4| -> f32 {
                let each = joints.iter();
                each.map(|(bone, bind)| place(from * *bind).distance(place(world[*bone])))
                    .sum()
            };
            let from = match world.get(*mesh).copied() {
                Some(at) if at.is_finite() && apart(at) <= apart(Mat4::IDENTITY) => at,
                _ => Mat4::IDENTITY,
            };
            for (bone, bind) in joints {
                bound.entry(bone).or_insert(from * bind);
            }
        }
        for (bone, node) in nodes.iter_mut().enumerate() {
            let parent = node.parent.map_or(Mat4::IDENTITY, |parent| world[parent]);
            let Some(bind) = bound.get(&bone) else {
                world[bone] = parent * local(node);
                continue;
            };
            let (scale, rotation, translation) =
                (parent.inverse() * *bind).to_scale_rotation_translation();
            if scale.is_finite() && rotation.is_finite() && translation.is_finite() {
                node.translation = translation.to_array();
                node.rotation = rotation.normalize().to_array();
                node.scale = scale.to_array();
            }
            world[bone] = parent * local(node);
        }
        Self::of(nodes)
    }

    /// Find the parts anew by the names of the bones. Those that are certain
    /// are there also when it is no humanoid; false then.
    pub fn detect(&mut self) -> bool {
        let bones = self.bones();
        let (slots, whole) = match humanoid::detect_all(&bones) {
            Some(found) => (found.slots, true),
            None => (humanoid::named(&bones), false),
        };
        let known: Vec<String> = Self::parts().collect();
        self.parts = slots
            .into_iter()
            .filter(|(part, _)| known.contains(part))
            .map(|(part, bone)| (part, self.skeleton[bone].path.clone()))
            .collect();
        whole
    }

    fn bones(&self) -> Bones<'_> {
        let name = |bone: &RestBone| bone.path.rsplit('/').next().unwrap_or("").len();
        Bones {
            names: self
                .skeleton
                .iter()
                .map(|bone| &bone.path[bone.path.len() - name(bone)..])
                .collect(),
            parents: self.skeleton.iter().map(|bone| bone.parent).collect(),
        }
    }

    /// Say which bone a part is; None: the skeleton has none for it.
    pub fn set_part(&mut self, part: &str, bone: Option<&str>) -> Result<()> {
        if !Self::parts().any(|known| known == part) {
            return Err(Error(format!("a body has no part {part}")));
        }
        let Some(bone) = bone else {
            self.parts.remove(part);
            return Ok(());
        };
        if !self.skeleton.iter().any(|known| known.path == bone) {
            return Err(Error(format!("the skeleton has no bone {bone}")));
        }
        // A bone is one part only.
        self.parts.retain(|_, known| known != bone);
        self.parts.insert(part.to_owned(), bone.to_owned());
        Ok(())
    }

    /// Parts a humanoid needs and this one has not.
    pub fn missing(&self) -> Vec<String> {
        let parts = Self::parts().filter(|part| Self::required(part));
        parts
            .filter(|part| !self.parts.contains_key(part))
            .collect()
    }

    /// Take the kind and the parts of an avatar made before for the same
    /// model, as far as their bones are still there.
    pub fn keep(&mut self, before: &Self) {
        // Nobody corrected it.
        if *before == Self::of(before.skeleton.clone()) {
            return;
        }
        self.kind = before.kind;
        let there = |path: &String| self.skeleton.iter().any(|bone| bone.path == *path);
        let parts = before.parts.iter().filter(|(_, path)| there(path));
        self.parts = parts
            .map(|(part, path)| (part.clone(), path.clone()))
            .collect();
    }

    /// The parts as places in another list of the same bones. None when some
    /// that a humanoid needs are not among them.
    pub(crate) fn humanoid(
        &self,
        parents: &[Option<usize>],
        find: impl Fn(&str) -> Option<usize>,
    ) -> Option<Humanoid> {
        if self.kind != AvatarKind::Humanoid {
            return None;
        }
        let parts = self.parts.iter();
        let slots = parts.filter_map(|(part, path)| Some((part.clone(), find(path)?)));
        humanoid::from_slots(slots.collect(), parents)
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(Error("unsupported avatar version".into()));
        }
        if self.skeleton.len() > MAX_RIG_NODES {
            return Err(Error(format!(
                "an avatar has at most {MAX_RIG_NODES} bones, this one has {}",
                self.skeleton.len()
            )));
        }
        crate::model::check_skeleton(&self.skeleton)?;
        for (part, bone) in &self.parts {
            if !Self::parts().any(|known| known == *part) {
                return Err(Error(format!("a body has no part {part}")));
            }
            if !self.skeleton.iter().any(|known| known.path == *bone) {
                return Err(Error(format!("the bone {bone} of {part} is not there")));
            }
        }
        Ok(())
    }

    pub fn load(file: &Path) -> Result<Self> {
        let told = |error: std::io::Error| Error(error.to_string());
        if std::fs::metadata(file).map_err(told)?.len() > MAX_FILE {
            return Err(Error("avatar file exceeds the size limit".into()));
        }
        let bytes = std::fs::read(file).map_err(told)?;
        let avatar: Self =
            serde_json::from_slice(&bytes).map_err(|error| Error(error.to_string()))?;
        avatar.validate()?;
        Ok(avatar)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))
    }

    /// How a bone stands, by its path or, else, its name.
    pub(crate) fn rest(&self, path: &str) -> Option<&RestBone> {
        let mut bones = self.skeleton.iter();
        let exact = bones.find(|bone| bone.path == path);
        exact.or_else(|| {
            let name = |path: &str| bone_key(path.rsplit('/').next().unwrap_or(path));
            let wanted = name(path);
            let mut same = self
                .skeleton
                .iter()
                .filter(|bone| name(&bone.path) == wanted);
            // Two of one name say nothing.
            same.next().filter(|_| same.next().is_none())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BoundClip, Channel, Influence, ModelClip, Pose, Property, Rig, RigNode};
    use std::sync::Arc;

    /// Name, parent, place. The feet hang beside the legs, as in rigs whose
    /// clips shift them.
    const BODY: [(&str, usize, [f32; 3]); 19] = [
        ("Root", 0, [0.0, 0.0, 0.0]),
        ("Hips", 0, [0.0, 0.9, 0.0]),
        ("Spine", 1, [0.0, 0.2, 0.0]),
        ("Chest", 2, [0.0, 0.2, 0.0]),
        ("Neck", 3, [0.0, 0.2, 0.0]),
        ("Head", 4, [0.0, 0.1, 0.0]),
        ("UpperArm.L", 3, [0.2, 0.1, 0.0]),
        ("LowerArm.L", 6, [0.3, 0.0, 0.0]),
        ("Hand.L", 7, [0.25, 0.0, 0.0]),
        ("UpperArm.R", 3, [-0.2, 0.1, 0.0]),
        ("LowerArm.R", 9, [-0.3, 0.0, 0.0]),
        ("Hand.R", 10, [-0.25, 0.0, 0.0]),
        ("UpperLeg.L", 1, [0.1, 0.0, 0.0]),
        ("LowerLeg.L", 12, [0.0, -0.4, 0.05]),
        ("UpperLeg.R", 1, [-0.1, 0.0, 0.0]),
        ("LowerLeg.R", 14, [0.0, -0.4, 0.05]),
        ("Foot.L", 0, [0.1, 0.1, 0.0]),
        ("Foot.R", 0, [-0.1, 0.1, 0.0]),
        ("Prop", 11, [0.0, 0.1, 0.0]),
    ];

    /// The body at another size, with names of one's own.
    fn skeleton(size: f32, name: impl Fn(usize) -> String) -> Vec<RestBone> {
        let mut bones: Vec<RestBone> = Vec::new();
        for (index, (_, parent, place)) in BODY.iter().enumerate() {
            let parent = (index > 0).then_some(*parent);
            let path = match parent {
                Some(parent) => format!("{}/{}", bones[parent].path, name(index)),
                None => name(index),
            };
            bones.push(RestBone {
                path,
                parent,
                translation: place.map(|at| at * size),
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            });
        }
        bones
    }

    fn own(index: usize) -> String {
        BODY[index].0.to_owned()
    }

    /// The bones as they stand in a scene.
    fn rig(bones: &[RestBone]) -> Rig {
        let mut nodes = vec![RigNode {
            name: "Model".into(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }];
        nodes.extend(bones.iter().map(|bone| RigNode {
            name: bone.path.rsplit('/').next().unwrap().to_owned(),
            parent: Some(bone.parent.map_or(0, |parent| parent + 1)),
            translation: Vec3::from(bone.translation),
            rotation: Quat::from_array(bone.rotation),
            scale: Vec3::from(bone.scale),
        }));
        Rig::new(nodes).unwrap()
    }

    fn channel(bones: &[RestBone], bone: usize, property: Property, to: [f32; 4]) -> Channel {
        let rest = &bones[bone];
        let [x, y, z] = rest.translation;
        let from = match property {
            Property::Translation => [x, y, z, 0.0],
            _ => rest.rotation,
        };
        Channel {
            path: rest.path.clone(),
            property,
            interpolation: Default::default(),
            times: vec![0.0, 1.0],
            values: vec![from, to],
        }
    }

    /// A crouch: the hips go down, the left foot steps ahead, the prop is
    /// drawn out of the hand.
    fn crouch(bones: &[RestBone], size: f32) -> ModelClip {
        let shift = |bone: usize, by: [f32; 3]| {
            let at = Vec3::from(bones[bone].translation) + Vec3::from(by) * size;
            channel(bones, bone, Property::Translation, [at.x, at.y, at.z, 0.0])
        };
        let bent = Quat::from_rotation_x(-0.6).to_array();
        ModelClip {
            version: 1,
            name: "Crouch".into(),
            duration: 1.0,
            channels: vec![
                shift(1, [0.0, -0.2, 0.0]),
                shift(16, [0.0, 0.05, 0.3]),
                shift(18, [0.0, 0.2, 0.0]),
                channel(bones, 12, Property::Rotation, bent),
            ],
            skeleton: bones.to_vec(),
            avatar: None,
            ..Default::default()
        }
    }

    fn places(rig: &Rig, clip: &BoundClip, time: f32) -> Vec<Vec3> {
        let mut pose = Pose::new(rig);
        pose.evaluate(rig, Some(clip), time);
        let all = pose.matrices().iter().skip(1);
        all.map(|matrix| matrix.w_axis.truncate()).collect()
    }

    fn near(a: Vec3, b: Vec3, most: f32) {
        assert!(a.distance(b) < most, "{a} is not {b}");
    }

    /// The hips of the clip at 0.90; the prefab was saved in a pose with
    /// them at 0.837.
    #[test]
    fn a_pose_saved_in_the_scene_is_not_the_rest() {
        let bones = skeleton(1.0, own);
        let clip = Arc::new(crouch(&bones, 1.0));
        let mut posed = bones.clone();
        posed[1].translation[1] = 0.837;
        posed[12].rotation = Quat::from_rotation_x(-0.4).to_array();
        let rig = rig(&posed);
        // As before without an avatar, but no longer in silence.
        let blind = BoundClip::bind_valid(clip.clone(), &rig);
        assert!(blind.retargeted());
        let (reason, dropped) = blind.dropped().unwrap();
        assert!(
            reason.contains("0.900") && reason.contains("0.837"),
            "{reason}"
        );
        let shift = |bone: &str| (bone.to_owned(), Property::Translation);
        assert_eq!(dropped, [shift("Foot.L"), shift("Prop")]);
        // With one the clip plays as it is.
        let avatar = Avatar::of(bones.clone());
        assert_eq!(avatar.kind, AvatarKind::Humanoid);
        let bound = BoundClip::bind_avatar(clip, &rig, Some(&avatar));
        assert!(!bound.retargeted() && bound.dropped().is_none());
        let at = places(&rig, &bound, 1.0);
        near(at[1], Vec3::new(0.0, 0.7, 0.0), 1e-4);
        near(at[16], Vec3::new(0.1, 0.15, 0.3), 1e-4);
    }

    /// Other proportions for real: the feet stay on the legs, and as high
    /// above the floor as in the clip for their size.
    #[test]
    fn feet_stay_on_the_legs_and_on_the_floor() {
        let bones = skeleton(1.0, own);
        let clip = Arc::new(crouch(&bones, 1.0));
        for (size, longer) in [(0.8, 0.0), (1.3, 0.0), (1.0, 0.08)] {
            let mut other = skeleton(size, own);
            // Longer shins: the hips go up with them.
            other[1].translation[1] += longer;
            other[13].translation[1] -= longer;
            other[15].translation[1] -= longer;
            let avatar = Avatar::of(other.clone());
            let rig = rig(&other);
            let bound = BoundClip::bind_avatar(clip.clone(), &rig, Some(&avatar));
            assert!(bound.retargeted());
            let prop = ("Prop".to_owned(), Property::Translation);
            assert_eq!(bound.dropped().unwrap().1, [prop]);
            let rest = places(&rig, &bound, 0.0);
            let shin = rest[13].distance(rest[16]);
            for (time, step) in [
                (0.0, Vec3::ZERO),
                (0.5, Vec3::new(0.0, 0.025, 0.15)),
                (1.0, Vec3::new(0.0, 0.05, 0.3)),
            ] {
                let at = places(&rig, &bound, time);
                let ratio = other[1].translation[1] / 0.9;
                near(at[16], Vec3::new(0.1, 0.1, 0.0) * size + step * ratio, 2e-3);
                near(at[17], Vec3::new(-0.1, 0.1, 0.0) * size, 2e-3);
                // No leg is torn or grows.
                assert!((at[13].distance(at[16]) - shin).abs() < 1e-3);
                assert!((at[12].distance(at[13]) - rest[12].distance(rest[13])).abs() < 1e-3);
                // The knees bend to the front.
                assert!(at[13].z > (at[12].z + at[16].z) / 2.0);
            }
        }
    }

    /// Names that say nothing: the parts are given by hand.
    #[test]
    fn a_skeleton_of_other_names_is_mapped_by_hand() {
        let odd = |index: usize| format!("bone_{index:02}");
        let bones = skeleton(1.2, odd);
        let mut avatar = Avatar::of(bones.clone());
        assert_eq!(avatar.kind, AvatarKind::Generic);
        assert_eq!(avatar.missing().len(), 9);
        let clip = Arc::new(crouch(&skeleton(1.0, own), 1.0));
        let rig = rig(&bones);
        avatar.kind = AvatarKind::Humanoid;
        let bound = BoundClip::bind_avatar(clip.clone(), &rig, Some(&avatar));
        assert!(!bound.retargeted() && bound.missing() == 4);
        for (part, bone) in [
            ("hips", 1),
            ("neck", 4),
            ("head", 5),
            ("L.upper_arm", 6),
            ("L.lower_arm", 7),
            ("L.hand", 8),
            ("R.upper_arm", 9),
            ("R.lower_arm", 10),
            ("R.hand", 11),
            ("L.upper_leg", 12),
            ("L.lower_leg", 13),
            ("R.upper_leg", 14),
            ("R.lower_leg", 15),
            ("L.foot", 16),
            ("R.foot", 17),
        ] {
            avatar.set_part(part, Some(&bones[bone].path)).unwrap();
        }
        assert!(avatar.missing().is_empty());
        let bound = BoundClip::bind_avatar(clip, &rig, Some(&avatar));
        assert!(bound.retargeted());
        let at = places(&rig, &bound, 1.0);
        near(at[1], Vec3::new(0.0, 0.7 * 1.2, 0.0), 1e-3);
        near(at[16], Vec3::new(0.12, 0.18, 0.36), 2e-3);
        // What cannot be is refused.
        assert!(avatar.set_part("L.wing", Some(&bones[1].path)).is_err());
        assert!(avatar.set_part("head", Some("nobody")).is_err());
        // Imported again, what was set by hand stays.
        let mut again = Avatar::of(bones);
        again.keep(&avatar);
        assert_eq!(again, avatar);
        avatar.set_part("head", None).unwrap();
        assert!(!avatar.parts.contains_key("head"));
    }

    /// Generic: every shift of every bone, whatever the proportions are.
    #[test]
    fn a_generic_skeleton_plays_clips_as_they_are() {
        let clip = Arc::new(crouch(&skeleton(1.0, own), 1.0));
        let bones = skeleton(0.8, own);
        let rig = rig(&bones);
        for kind in [AvatarKind::Generic, AvatarKind::None] {
            let mut avatar = Avatar::of(bones.clone());
            avatar.kind = kind;
            let bound = BoundClip::bind_avatar(clip.clone(), &rig, Some(&avatar));
            assert!(!bound.retargeted() && bound.dropped().is_none());
            let mut pose = Pose::new(&rig);
            pose.evaluate(&rig, Some(&bound), 1.0);
            let shift = |bone: usize| {
                let local = pose.local(bone + 1).unwrap();
                local.w_axis.truncate()
            };
            near(shift(18), Vec3::new(0.0, 0.3, 0.0), 1e-5);
            near(shift(16), Vec3::new(0.1, 0.15, 0.3), 1e-5);
        }
    }

    /// A file saved in the middle of a clip: the pose the mesh was hung on
    /// its bones in counts.
    #[test]
    fn the_rest_is_the_pose_the_mesh_was_made_in() {
        let bones = skeleton(1.0, own);
        let mut worlds: Vec<Mat4> = Vec::new();
        for bone in &bones {
            let parent = bone.parent.map_or(Mat4::IDENTITY, |parent| worlds[parent]);
            worlds.push(parent * Mat4::from_translation(Vec3::from(bone.translation)));
        }
        let skin = |from: Mat4| ModelSkin {
            version: 1,
            joints: bones[1..18].iter().map(|bone| bone.path.clone()).collect(),
            inverse_binds: worlds[1..18]
                .iter()
                .map(|world| (world.inverse() * from).to_cols_array())
                .collect(),
            influences: vec![Influence {
                joints: [0; 4],
                weights: [1.0, 0.0, 0.0, 0.0],
            }],
        };
        let mut posed = bones.clone();
        posed[1].translation[1] = 0.837;
        posed[12].rotation = Quat::from_rotation_x(-0.7).to_array();
        posed[16].translation = [0.1, 0.3, 0.2];
        // The mesh stands somewhere else, in centimetres.
        posed.push(RestBone {
            path: "Mesh".into(),
            parent: None,
            translation: [0.0, 0.5, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [0.01; 3],
        });
        let mesh = Mat4::from_translation(Vec3::Y * 0.5) * Mat4::from_scale(Vec3::splat(0.01));
        for skin in [skin(mesh), skin(Mat4::IDENTITY)] {
            let avatar = Avatar::of_model(posed.clone(), &[(19, &skin)]);
            assert_eq!(avatar.kind, AvatarKind::Humanoid);
            for (found, bone) in avatar.skeleton.iter().zip(&bones) {
                let place = Vec3::from(found.translation);
                near(place, Vec3::from(bone.translation), 1e-3);
                let turned = Quat::from_array(found.rotation);
                assert!(turned.dot(Quat::from_array(bone.rotation)).abs() > 0.9999);
            }
        }
    }

    #[test]
    fn files_come_back_and_broken_ones_are_refused() {
        let folder = std::env::temp_dir().join(format!("axiom-avatar-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let bones = skeleton(1.0, own);
        let avatar = Avatar::of(bones.clone());
        let file = folder.join(AVATAR_FILE);
        std::fs::write(&file, avatar.to_json().unwrap()).unwrap();
        assert_eq!(Avatar::load(&file).unwrap(), avatar);
        // A clip beside it comes with it.
        let clip = folder.join("anim-0.aanim");
        std::fs::write(&clip, crouch(&bones, 1.0).to_json().unwrap()).unwrap();
        assert_eq!(
            ModelClip::load(&clip).unwrap().avatar.as_deref(),
            Some(&avatar)
        );
        let mut broken = avatar.clone();
        broken.parts.insert("L.wing".into(), bones[0].path.clone());
        assert!(broken.to_json().is_err());
        broken = avatar;
        broken.parts.insert("head".into(), "Nobody".into());
        assert!(broken.validate().unwrap_err().0.contains("Nobody"));
        std::fs::write(&file, "{}").unwrap();
        assert!(ModelClip::load(&clip).unwrap_err().0.contains(AVATAR_FILE));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
