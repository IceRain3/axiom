//! Backend-independent, bounded render dependency compilation.
use crate::postprocess::PostSettings;
use axiom_core::{Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PASSES: usize = 64;
pub const MAX_RESOURCES: usize = 128;
pub const MAX_EXTENSIONS: usize = 16;

/// Logical resource versions have exactly one producer or are imported.
/// Separate versions may refer to the same physical texture in the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    pub name: String,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Graph {
    pub imported: Vec<String>,
    pub passes: Vec<Pass>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lifetime {
    pub resource: String,
    pub first: usize,
    pub last: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Compiled {
    pub order: Vec<String>,
    pub lifetimes: Vec<Lifetime>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Graph {
    /// Topological order, with declaration order as the deterministic tie
    /// breaker. Reject ambiguous writers, unknown reads and dependency cycles.
    pub fn compile(&self) -> Result<Compiled> {
        if self.passes.len() > MAX_PASSES || self.imported.len() > MAX_RESOURCES {
            return Err(Error("render graph exceeds limits".into()));
        }
        let mut producers = BTreeMap::new();
        for resource in &self.imported {
            if !valid_name(resource) || producers.insert(resource.as_str(), None).is_some() {
                return Err(Error("invalid or duplicate imported resource".into()));
            }
        }
        let mut names = BTreeSet::new();
        for (index, pass) in self.passes.iter().enumerate() {
            if !valid_name(&pass.name)
                || !names.insert(&pass.name)
                || pass.reads.len() > MAX_RESOURCES
                || pass.writes.len() > MAX_RESOURCES
                || pass.writes.is_empty()
            {
                return Err(Error("invalid render pass".into()));
            }
            for resource in &pass.writes {
                if !valid_name(resource)
                    || producers.insert(resource.as_str(), Some(index)).is_some()
                {
                    return Err(Error(format!("invalid or multiple producers: {resource}")));
                }
            }
        }
        if producers.len() > MAX_RESOURCES {
            return Err(Error("render graph resource limit exceeded".into()));
        }
        let mut dependencies = vec![BTreeSet::new(); self.passes.len()];
        for (index, pass) in self.passes.iter().enumerate() {
            let mut reads = BTreeSet::new();
            for resource in &pass.reads {
                if !reads.insert(resource) {
                    return Err(Error("duplicate render pass read".into()));
                }
                match producers.get(resource.as_str()) {
                    Some(Some(producer)) if *producer != index => {
                        dependencies[index].insert(*producer);
                    }
                    Some(None) => {}
                    _ => {
                        return Err(Error(format!(
                            "unknown or self-dependent resource: {resource}"
                        )))
                    }
                }
            }
        }
        let mut done = vec![false; self.passes.len()];
        let mut order = Vec::with_capacity(self.passes.len());
        let mut lifetimes = BTreeMap::<&str, (usize, usize)>::new();
        for step in 0..self.passes.len() {
            let index = (0..self.passes.len())
                .find(|&index| {
                    !done[index]
                        && dependencies[index]
                            .iter()
                            .all(|&dependency| done[dependency])
                })
                .ok_or_else(|| Error("render graph dependency cycle".into()))?;
            done[index] = true;
            let pass = &self.passes[index];
            order.push(pass.name.clone());
            for resource in pass.reads.iter().chain(&pass.writes) {
                lifetimes
                    .entry(resource.as_str())
                    .and_modify(|range| range.1 = step)
                    .or_insert((step, step));
            }
        }
        Ok(Compiled {
            order,
            lifetimes: lifetimes
                .into_iter()
                .map(|(resource, (first, last))| Lifetime {
                    resource: resource.into(),
                    first,
                    last,
                })
                .collect(),
        })
    }
}

/// Current native renderer's executable pass kinds. Overlay is a host
/// callback boundary, not necessarily a GPU render pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FramePass {
    Shadow,
    Opaque,
    BloomExtract,
    BloomHorizontal,
    BloomVertical,
    Composite,
    Extension(usize),
    Overlay,
}

/// In-place color attachment extension boundaries. SceneColor precedes
/// bloom/composite; SurfaceColor runs after composite and before host UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionStage {
    SceneColor,
    SurfaceColor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtensionSpec {
    pub name: String,
    pub stage: ExtensionStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FrameConfig {
    pub shadows: bool,
    pub hdr: bool,
    pub bloom: bool,
}

impl FrameConfig {
    pub fn new(shadows: bool, post: PostSettings) -> Self {
        Self {
            shadows,
            hdr: post.enabled,
            bloom: post.bloom_active(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FramePlan {
    config: FrameConfig,
    passes: Vec<FramePass>,
    graph: Compiled,
}

impl FramePlan {
    pub fn new(config: FrameConfig) -> Result<Self> {
        Self::with_extensions(config, &[])
    }

    /// Compile color versions and native extension indices at configuration
    /// boundaries. Each stage preserves declaration order.
    pub fn with_extensions(config: FrameConfig, extensions: &[ExtensionSpec]) -> Result<Self> {
        if extensions.len() > MAX_EXTENSIONS {
            return Err(Error("render extension limit reached".into()));
        }
        let mut names = BTreeSet::new();
        for spec in extensions {
            if !valid_name(&spec.name)
                || !spec.name.starts_with("ext_")
                || !names.insert(&spec.name)
            {
                return Err(Error("invalid or duplicate render extension name".into()));
            }
        }
        if config.bloom && !config.hdr {
            return Err(Error("bloom requires HDR".into()));
        }
        let mut graph = Graph {
            imported: vec!["geometry".into(), "camera".into(), "materials".into()],
            passes: Vec::new(),
        };
        let mut kinds = BTreeMap::new();
        let mut add = |kind, name: &str, reads: &[&str], writes: &[&str]| {
            kinds.insert(name.to_string(), kind);
            graph.passes.push(Pass {
                name: name.into(),
                reads: reads.iter().map(|name| (*name).into()).collect(),
                writes: writes.iter().map(|name| (*name).into()).collect(),
            });
        };
        let mut opaque_reads = vec!["geometry", "camera", "materials"];
        if config.shadows {
            add(
                FramePass::Shadow,
                "shadow",
                &["geometry", "camera"],
                &["shadow_depth"],
            );
            opaque_reads.push("shadow_depth");
        }
        let color = if config.hdr {
            "hdr_scene"
        } else {
            "surface_color"
        };
        add(
            FramePass::Opaque,
            "opaque",
            &opaque_reads,
            &[color, "scene_depth"],
        );
        let mut scene_color = color.to_string();
        for (index, spec) in extensions.iter().enumerate() {
            if spec.stage == ExtensionStage::SceneColor {
                let output = format!("extension_color_{index}");
                add(
                    FramePass::Extension(index),
                    &spec.name,
                    &[&scene_color],
                    &[&output],
                );
                scene_color = output;
            }
        }
        if config.bloom {
            add(
                FramePass::BloomExtract,
                "bloom_extract",
                &[&scene_color],
                &["bright"],
            );
            add(
                FramePass::BloomHorizontal,
                "bloom_horizontal",
                &["bright"],
                &["scratch"],
            );
            add(
                FramePass::BloomVertical,
                "bloom_vertical",
                &["scratch"],
                &["blurred"],
            );
        }
        if config.hdr {
            let mut reads = vec![scene_color.as_str()];
            if config.bloom {
                reads.push("blurred");
            }
            add(
                FramePass::Composite,
                "composite",
                &reads,
                &["surface_color"],
            );
        }
        let mut surface_color = if config.hdr {
            "surface_color".to_string()
        } else {
            scene_color
        };
        for (index, spec) in extensions.iter().enumerate() {
            if spec.stage == ExtensionStage::SurfaceColor {
                let output = format!("extension_color_{index}");
                add(
                    FramePass::Extension(index),
                    &spec.name,
                    &[&surface_color],
                    &[&output],
                );
                surface_color = output;
            }
        }
        add(
            FramePass::Overlay,
            "overlay",
            &[&surface_color],
            &["final_color"],
        );
        let compiled = graph.compile()?;
        let passes = compiled.order.iter().map(|name| kinds[name]).collect();
        Ok(Self {
            config,
            passes,
            graph: compiled,
        })
    }

    pub fn config(&self) -> FrameConfig {
        self.config
    }

    pub fn passes(&self) -> &[FramePass] {
        &self.passes
    }

    pub fn graph(&self) -> &Compiled {
        &self.graph
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FramePass::*;

    fn pass(name: &str, reads: &[&str], writes: &[&str]) -> Pass {
        Pass {
            name: name.into(),
            reads: reads.iter().map(|s| (*s).into()).collect(),
            writes: writes.iter().map(|s| (*s).into()).collect(),
        }
    }

    #[test]
    fn resolves_out_of_order_dependencies_and_lifetimes() {
        let graph = Graph {
            imported: vec!["input".into()],
            passes: vec![
                pass("finish", &["intermediate"], &["output"]),
                pass("start", &["input"], &["intermediate"]),
                pass("independent", &[], &["other"]),
            ],
        };
        let compiled = graph.compile().unwrap();
        assert_eq!(compiled.order, ["start", "finish", "independent"]);
        assert_eq!(
            compiled
                .lifetimes
                .iter()
                .find(|r| r.resource == "intermediate")
                .unwrap(),
            &Lifetime {
                resource: "intermediate".into(),
                first: 0,
                last: 1
            }
        );
    }

    #[test]
    fn rejects_missing_self_and_duplicate_writers() {
        for passes in [
            vec![pass("a", &["missing"], &["x"])],
            vec![pass("a", &["x"], &["x"])],
            vec![pass("a", &[], &["x"]), pass("b", &[], &["x"])],
            vec![pass("a", &[], &["input"])],
            vec![pass("a", &["input", "input"], &["x"])],
            vec![pass("a", &[], &["x"]), pass("a", &[], &["y"])],
        ] {
            assert!(Graph {
                imported: vec!["input".into()],
                passes
            }
            .compile()
            .is_err());
        }
    }

    #[test]
    fn rejects_cycles_and_limits() {
        assert!(Graph {
            imported: vec![],
            passes: vec![pass("a", &["y"], &["x"]), pass("b", &["x"], &["y"])]
        }
        .compile()
        .is_err());
        assert!(Graph {
            imported: vec![],
            passes: vec![pass("a", &[], &["x"]); MAX_PASSES + 1]
        }
        .compile()
        .is_err());
    }

    #[test]
    fn frame_variants_match_native_pipeline() {
        for shadows in [false, true] {
            for (hdr, bloom, expected) in [
                (false, false, vec![Opaque, Overlay]),
                (true, false, vec![Opaque, Composite, Overlay]),
                (
                    true,
                    true,
                    vec![
                        Opaque,
                        BloomExtract,
                        BloomHorizontal,
                        BloomVertical,
                        Composite,
                        Overlay,
                    ],
                ),
            ] {
                let plan = FramePlan::new(FrameConfig {
                    shadows,
                    hdr,
                    bloom,
                })
                .unwrap();
                let mut passes = expected;
                if shadows {
                    passes.insert(0, Shadow);
                }
                assert_eq!(plan.passes(), passes);
                assert_eq!(plan.graph().order.len(), passes.len());
            }
        }
        assert!(FramePlan::new(FrameConfig {
            shadows: false,
            hdr: false,
            bloom: true
        })
        .is_err());
    }

    #[test]
    fn extension_color_versions_follow_actual_stage_order() {
        let extensions = [
            ExtensionSpec {
                name: "ext_ui_effect".into(),
                stage: ExtensionStage::SurfaceColor,
            },
            ExtensionSpec {
                name: "ext_scene_a".into(),
                stage: ExtensionStage::SceneColor,
            },
            ExtensionSpec {
                name: "ext_scene_b".into(),
                stage: ExtensionStage::SceneColor,
            },
        ];
        for (hdr, bloom) in [(false, false), (true, false), (true, true)] {
            let config = FrameConfig {
                shadows: true,
                hdr,
                bloom,
            };
            let plan = FramePlan::with_extensions(config, &extensions).unwrap();
            let mut expected = vec![Shadow, Opaque, Extension(1), Extension(2)];
            if bloom {
                expected.extend([BloomExtract, BloomHorizontal, BloomVertical]);
            }
            if hdr {
                expected.push(Composite);
            }
            expected.extend([Extension(0), Overlay]);
            assert_eq!(plan.passes(), expected);
            let final_color = plan
                .graph()
                .lifetimes
                .iter()
                .find(|life| life.resource == "extension_color_0")
                .unwrap();
            assert_eq!(final_color.last, expected.len() - 1);
            assert_eq!(final_color.first, expected.len() - 2);
            assert!(FramePlan::with_extensions(
                config,
                &[extensions[0].clone(), extensions[0].clone()]
            )
            .is_err());
            assert!(FramePlan::with_extensions(
                config,
                &[ExtensionSpec {
                    name: "opaque".into(),
                    stage: ExtensionStage::SceneColor,
                }]
            )
            .is_err());
        }
    }

    #[test]
    fn zero_bloom_strength_disables_bloom_passes() {
        let config = FrameConfig::new(
            true,
            PostSettings {
                enabled: true,
                strength: 0.0,
                ..Default::default()
            },
        );
        assert_eq!(
            FramePlan::new(config).unwrap().passes(),
            [Shadow, Opaque, Composite, Overlay]
        );
    }
}
