//! Humanoid bone detection (Unity's Avatar, automatic): finds hips, spine
//! chain, neck, head, arms, legs and fingers of a skeleton from bone names
//! (Mixamo, Blender/Rigify, Unreal, 3ds Max Biped, VRM, Unity) and the
//! hierarchy. Hips are where the legs meet and the spine is the chain from
//! the hips to where the arms meet, so naming only has to tell limbs apart.
use std::collections::BTreeMap;

/// A skeleton as the detector sees it: names and parents (parents first).
pub struct Bones<'a> {
    pub names: Vec<&'a str>,
    pub parents: Vec<Option<usize>>,
}

/// Bone of each humanoid slot ("hips", "head", "L.upper_arm", "R.index1"…)
/// and the spine chain from just above the hips to the chest.
#[derive(Debug, Clone, PartialEq)]
pub struct Humanoid {
    pub slots: BTreeMap<String, usize>,
    pub spine: Vec<usize>,
}

/// Required slots: a humanoid has two arms and two legs.
pub(crate) const REQUIRED: [&str; 8] = [
    "L.upper_arm",
    "R.upper_arm",
    "L.lower_arm",
    "R.lower_arm",
    "L.upper_leg",
    "R.upper_leg",
    "L.lower_leg",
    "R.lower_leg",
];

/// Slot a bone name stands for, if any: "hips", "neck", "head", "spine"
/// (chain candidate), or a sided "L.<part>" / "R.<part>".
pub fn classify(raw: &str) -> Option<String> {
    let mut name = raw.to_lowercase();
    if let Some(position) = name.rfind(':') {
        name = name[position + 1..].to_owned();
    }
    for prefix in [
        "def-",
        "def_",
        "org-",
        "mch-",
        "j_bip_c_",
        "j_bip_",
        "bip001",
        "bip01",
        "b_",
        "bone_",
        "mixamorig",
    ] {
        if let Some(rest) = name.strip_prefix(prefix) {
            name = rest.to_owned();
        }
    }
    let mut side = None;
    if name.contains("left") {
        side = Some('L');
        name = name.replacen("left", " ", 1);
    } else if name.contains("right") {
        side = Some('R');
        name = name.replacen("right", " ", 1);
    }
    let tokens: Vec<&str> = name
        .split([' ', '_', '.', '-'])
        .filter(|token| !token.is_empty())
        .collect();
    let mut core = String::new();
    for token in tokens {
        match token {
            "l" if side.is_none() => side = Some('L'),
            "r" if side.is_none() => side = Some('R'),
            _ => core.push_str(token),
        }
    }
    let core: String = core.chars().filter(char::is_ascii_alphanumeric).collect();
    let center = match core.as_str() {
        "hips" | "hip" | "pelvis" => Some("hips"),
        "neck" | "neck01" | "neck1" => Some("neck"),
        "head" => Some("head"),
        _ => None,
    };
    if let Some(center) = center {
        return side.is_none().then(|| center.to_owned());
    }
    if side.is_none() && (core.starts_with("spine") || core == "chest" || core == "upperchest") {
        return Some("spine".into());
    }
    let side = side?;
    let part = match core.as_str() {
        "shoulder" | "clavicle" | "collar" | "collarbone" => Some("shoulder"),
        "upperarm" | "arm" | "uparm" => Some("upper_arm"),
        "forearm" | "lowerarm" | "elbow" => Some("lower_arm"),
        "hand" | "wrist" => Some("hand"),
        "upleg" | "upperleg" | "thigh" => Some("upper_leg"),
        "leg" | "lowerleg" | "calf" | "shin" | "knee" => Some("lower_leg"),
        "foot" | "ankle" => Some("foot"),
        "toebase" | "toe" | "toes" | "ball" | "toe0" => Some("toes"),
        _ => None,
    };
    if let Some(part) = part {
        return Some(format!("{side}.{part}"));
    }
    // Fingers: thumb/index/middle/ring/pinky with a segment number.
    let finger_core = core
        .strip_prefix("hand")
        .or_else(|| core.strip_prefix('f'))
        .filter(|rest| {
            ["thumb", "index", "middle", "ring", "pinky", "little"]
                .iter()
                .any(|finger| rest.starts_with(finger))
        })
        .unwrap_or(&core);
    for (finger, slot) in [
        ("thumb", "thumb"),
        ("index", "index"),
        ("middle", "middle"),
        ("ring", "ring"),
        ("pinky", "little"),
        ("little", "little"),
    ] {
        if let Some(number) = finger_core.strip_prefix(finger) {
            let number: u32 = number.parse().ok()?;
            if (1..=4).contains(&number) {
                return Some(format!("{side}.{slot}{number}"));
            }
        }
    }
    None
}

fn depth(parents: &[Option<usize>], mut bone: usize) -> usize {
    let mut depth = 0;
    while let Some(parent) = parents.get(bone).copied().flatten() {
        bone = parent;
        depth += 1;
        if depth > parents.len() {
            break;
        }
    }
    depth
}

fn ancestors(parents: &[Option<usize>], bone: usize) -> Vec<usize> {
    let mut chain = vec![bone];
    let mut current = bone;
    while let Some(parent) = parents.get(current).copied().flatten() {
        if chain.len() > parents.len() {
            break;
        }
        chain.push(parent);
        current = parent;
    }
    chain
}

fn common_ancestor(parents: &[Option<usize>], a: usize, b: usize) -> Option<usize> {
    let of_a = ancestors(parents, a);
    ancestors(parents, b)
        .into_iter()
        .find(|bone| of_a.contains(bone))
}

/// The bone of each slot a name stands for; the spine is left out.
pub(crate) fn named(bones: &Bones<'_>) -> BTreeMap<String, usize> {
    let mut slots: BTreeMap<String, usize> = BTreeMap::new();
    for (index, name) in bones.names.iter().enumerate() {
        let Some(slot) = classify(name) else {
            continue;
        };
        if slot == "spine" {
            continue;
        }
        // Several candidates: the one closest to the root wins.
        let better = slots
            .get(&slot)
            .is_none_or(|&other| depth(&bones.parents, index) < depth(&bones.parents, other));
        if better {
            slots.insert(slot, index);
        }
    }
    slots
}

/// Detect a humanoid, or None when arms and legs are not all found.
pub fn detect(bones: &Bones<'_>) -> Option<Humanoid> {
    let mut found = detect_all(bones)?;
    // Slots outside their limb's chain (a misnamed bone) are dropped.
    let (parents, hips) = (&bones.parents, found.slots["hips"]);
    found
        .slots
        .retain(|slot, bone| slot == "hips" || ancestors(parents, *bone).contains(&hips));
    Some(found)
}

/// [`detect`] with feet that do not hang on the legs: some rigs have them
/// beside the hips and shift them.
pub(crate) fn detect_all(bones: &Bones<'_>) -> Option<Humanoid> {
    let mut slots = named(bones);
    // Where the legs meet, whatever that bone is called.
    slots.remove("hips");
    from_slots(slots, &bones.parents)
}

/// Whether a part may be apart from the limb it belongs to.
fn loose(slot: &str) -> bool {
    slot.ends_with(".foot") || slot.ends_with(".toes")
}

/// A humanoid of known parts: the hips, if they are not among them, are
/// where the legs meet, and the spine leads from there to where the arms
/// meet.
pub(crate) fn from_slots(
    mut slots: BTreeMap<String, usize>,
    parents: &[Option<usize>],
) -> Option<Humanoid> {
    if REQUIRED.iter().any(|slot| !slots.contains_key(*slot)) {
        return None;
    }
    let hips = match slots.get("hips") {
        Some(hips) => *hips,
        None => common_ancestor(parents, slots["L.upper_leg"], slots["R.upper_leg"])?,
    };
    let chest = common_ancestor(parents, slots["L.upper_arm"], slots["R.upper_arm"])?;
    // The spine runs from above the hips up to the chest.
    let mut spine: Vec<usize> = ancestors(parents, chest)
        .into_iter()
        .take_while(|&bone| bone != hips)
        .collect();
    if !ancestors(parents, chest).contains(&hips) {
        return None;
    }
    spine.reverse();
    slots.insert("hips".into(), hips);
    for side in ['L', 'R'] {
        let shoulder = format!("{side}.shoulder");
        if !slots.contains_key(&shoulder) {
            let arm = slots[&format!("{side}.upper_arm")];
            if let Some(parent) = parents[arm].filter(|parent| *parent != chest) {
                slots.insert(shoulder, parent);
            }
        }
    }
    slots.retain(|slot, bone| {
        slot == "hips" || loose(slot) || ancestors(parents, *bone).contains(&hips)
    });
    Some(Humanoid { slots, spine })
}

/// The slot whose bone gives a slot's direction (its child in the limb).
pub fn next_slot(slot: &str) -> Option<String> {
    let (side, part) = slot.split_once('.').unwrap_or(("", slot));
    let next = match part {
        "shoulder" => "upper_arm",
        "upper_arm" => "lower_arm",
        "lower_arm" => "hand",
        "hand" => "middle1",
        "upper_leg" => "lower_leg",
        "lower_leg" => "foot",
        "foot" => "toes",
        "neck" => "head",
        _ => {
            let digits = part.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            let finger = &part[..part.len() - digits.len()];
            let number: u32 = digits.parse().ok()?;
            return Some(format!("{side}.{finger}{}", number + 1));
        }
    };
    Some(if side.is_empty() {
        next.to_owned()
    } else {
        format!("{side}.{next}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_common_rigs_classify() {
        for (name, slot) in [
            ("mixamorig:LeftArm", "L.upper_arm"),
            ("mixamorig1:RightForeArm", "R.lower_arm"),
            ("mixamorig:LeftUpLeg", "L.upper_leg"),
            ("mixamorig:RightLeg", "R.lower_leg"),
            ("mixamorig:LeftHandIndex1", "L.index1"),
            ("mixamorig:Hips", "hips"),
            ("DEF-upper_arm.L", "L.upper_arm"),
            ("DEF-shin.R", "R.lower_leg"),
            ("DEF-f_index.01.L", "L.index1"),
            ("upperarm_l", "L.upper_arm"),
            ("calf_r", "R.lower_leg"),
            ("clavicle_l", "L.shoulder"),
            ("ball_r", "R.toes"),
            ("Bip01 L Thigh", "L.upper_leg"),
            ("J_Bip_R_LowerArm", "R.lower_arm"),
            ("LeftUpperLeg", "L.upper_leg"),
            ("Arm.L", "L.upper_arm"),
            ("neck_01", "neck"),
            ("pinky_02_r", "R.little2"),
        ] {
            assert_eq!(classify(name).as_deref(), Some(slot), "{name}");
        }
        assert_eq!(classify("spine_02").as_deref(), Some("spine"));
        for other in ["Armature", "Alpha_Surface", "DEF-upper_arm.L.001", "Camera"] {
            assert_eq!(classify(other), None, "{other}");
        }
        assert_eq!(next_slot("L.index2").as_deref(), Some("L.index3"));
        assert_eq!(next_slot("R.lower_arm").as_deref(), Some("R.hand"));
    }

    #[test]
    fn hips_and_spine_come_from_the_hierarchy() {
        // A Rigify-like rig: the pelvis is called "spine".
        let names = vec![
            "root",
            "DEF-spine",
            "DEF-spine.001",
            "DEF-spine.002",
            "DEF-upper_arm.L",
            "DEF-forearm.L",
            "DEF-upper_arm.R",
            "DEF-forearm.R",
            "DEF-thigh.L",
            "DEF-shin.L",
            "DEF-thigh.R",
            "DEF-shin.R",
            "DEF-head",
        ];
        let parents = vec![
            None,
            Some(0),
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            Some(3),
            Some(6),
            Some(1),
            Some(8),
            Some(1),
            Some(10),
            Some(3),
        ];
        let humanoid = detect(&Bones { names, parents }).unwrap();
        assert_eq!(humanoid.slots["hips"], 1);
        assert_eq!(humanoid.spine, vec![2, 3]);
        assert_eq!(humanoid.slots["head"], 12);
        assert!(detect(&Bones {
            names: vec!["a", "b"],
            parents: vec![None, Some(0)],
        })
        .is_none());
    }
}
