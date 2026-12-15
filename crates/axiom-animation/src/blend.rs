//! Two-clip override blending in local space, independent of playback clocks.
use crate::{interpolate, sample, Player};
use axiom_core::{Error, Result};
use axiom_scene::Scene;
use std::collections::BTreeMap;

/// Sample two validated clips at independent times and interpolate their local
/// transforms. A missing track uses the authored local transform on that side.
/// Neither player nor the base scene is mutated. All track targets must exist,
/// even at weights zero and one. The final composed pose is validated.
pub fn blend_pose(
    scene: &Scene,
    a: &Player,
    time_a: f32,
    b: &Player,
    time_b: f32,
    weight: f32,
) -> Result<Scene> {
    if !(0.0..=1.0).contains(&weight)
        || !(0.0..=a.clip().duration).contains(&time_a)
        || !(0.0..=b.clip().duration).contains(&time_b)
    {
        return Err(Error("invalid blend weight or sample time".into()));
    }
    let mut tracks = BTreeMap::new();
    for track in &a.clip().tracks {
        scene.world_matrix(track.node)?;
        tracks.entry(track.node).or_insert((None, None)).0 = Some(track);
    }
    for track in &b.clip().tracks {
        scene.world_matrix(track.node)?;
        tracks.entry(track.node).or_insert((None, None)).1 = Some(track);
    }
    let mut document = scene.document().clone();
    for node in &mut document.nodes {
        if let Some((a, b)) = tracks.get(&node.id) {
            let from = a.map_or(node.transform, |track| sample(track, time_a));
            let to = b.map_or(node.transform, |track| sample(track, time_b));
            node.transform = interpolate(from, to, weight);
        }
    }
    Scene::new(document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, Interpolation, Keyframe, Track};
    use axiom_scene::{Document, Node, Transform};

    fn fixture() -> (Scene, Player) {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/animation.json")).unwrap();
        let clip =
            Clip::from_json(include_bytes!("../../../testdata/animations/demo.json")).unwrap();
        let player = Player::new(clip, &scene).unwrap();
        (scene, player)
    }

    fn constant(scene: &Scene, node: u32, transform: Transform) -> Player {
        Player::new(
            Clip {
                version: 1,
                name: "Constant".into(),
                duration: 1.0,
                tracks: vec![Track {
                    node,
                    interpolation: Interpolation::Step,
                    keys: vec![Keyframe {
                        time: 0.0,
                        transform,
                    }],
                }],
            },
            scene,
        )
        .unwrap()
    }

    #[test]
    fn endpoints_match_samples_and_midpoint_preserves_hierarchy() {
        let (scene, player) = fixture();
        let base = scene.document().clone();
        for (weight, time) in [(0.0, 0.0), (1.0, 1.0)] {
            let pose = blend_pose(&scene, &player, 0.0, &player, 1.0, weight).unwrap();
            assert_eq!(
                pose.document(),
                player.sample_at(&scene, time).unwrap().document()
            );
        }
        let pose = blend_pose(&scene, &player, 0.0, &player, 1.0, 0.5).unwrap();
        let child = pose.world_matrix(2).unwrap().w_axis;
        let expected = 3.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!((child.x - expected).abs() < 1e-5);
        assert!((child.z + expected).abs() < 1e-5);
        assert_eq!(child.y, 1.0);
        assert_eq!(
            pose.document().nodes[2].transform.translation,
            [-3.0, 2.0, 0.0]
        );
        assert_eq!(pose.document().nodes[3].transform.scale, [0.75; 3]);
        assert_eq!(scene.document(), &base);
        assert_eq!(player.time(), 0.0);
        assert!(!player.playing());
    }

    #[test]
    fn disjoint_tracks_blend_against_authored_transforms() {
        let (scene, _) = fixture();
        let a = constant(
            &scene,
            3,
            Transform {
                translation: [-3.0, 5.0, 0.0],
                ..Default::default()
            },
        );
        let b = constant(
            &scene,
            4,
            Transform {
                translation: [0.0, 1.0, 0.0],
                scale: [3.0; 3],
                ..Default::default()
            },
        );
        let pose = blend_pose(&scene, &a, 0.0, &b, 0.0, 0.5).unwrap();
        assert_eq!(
            pose.document().nodes[2].transform.translation,
            [-3.0, 3.0, 0.0]
        );
        assert_eq!(pose.document().nodes[3].transform.scale, [2.0; 3]);
        assert_eq!(pose.document().nodes[1], scene.document().nodes[1]);
    }

    #[test]
    fn rotation_uses_shortest_arc_across_wrap() {
        let (scene, _) = fixture();
        let a = constant(
            &scene,
            1,
            Transform {
                rotation: [0.0, 170.0f32.to_radians(), 0.0],
                ..Default::default()
            },
        );
        let b = constant(
            &scene,
            1,
            Transform {
                rotation: [0.0, (-170.0f32).to_radians(), 0.0],
                ..Default::default()
            },
        );
        let pose = blend_pose(&scene, &a, 0.0, &b, 0.0, 0.5).unwrap();
        let axis = pose.world_matrix(1).unwrap().x_axis;
        assert!((axis.x + 1.0).abs() < 1e-5);
        assert!(axis.z.abs() < 1e-5);
    }

    #[test]
    fn rejects_invalid_weights_times_targets_and_composed_pose() {
        let (scene, player) = fixture();
        for weight in [f32::NAN, -0.1, 1.1] {
            assert!(blend_pose(&scene, &player, 0.0, &player, 0.0, weight).is_err());
        }
        assert!(blend_pose(&scene, &player, 5.0, &player, 0.0, 0.5).is_err());
        assert!(blend_pose(&scene, &player, 0.0, &player, f32::NAN, 0.5).is_err());
        assert!(blend_pose(&Scene::default(), &player, 0.0, &player, 0.0, 0.0).is_err());
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                Node {
                    id: 1,
                    name: "Parent".into(),
                    parent: None,
                    asset: None,
                    transform: Transform::default(),
                },
                Node {
                    id: 2,
                    name: "Child".into(),
                    parent: Some(1),
                    asset: None,
                    transform: Transform::default(),
                },
            ],
        })
        .unwrap();
        let scale = Transform {
            scale: [100.0; 3],
            ..Default::default()
        };
        let a = constant(&scene, 1, scale);
        let b = constant(&scene, 2, scale);
        assert!(blend_pose(&scene, &a, 0.0, &b, 0.0, 0.5).is_err());
        assert!(blend_pose(&scene, &a, 0.0, &b, 0.0, 0.0).is_ok());
        assert!(blend_pose(&scene, &a, 0.0, &b, 0.0, 1.0).is_ok());
    }
}
