//! Validated fragment shading extensions for the native mesh pipeline.
use axiom_assets::surfaces::{resource_path, SurfaceMaterial, SurfaceShader};
use axiom_core::{Error, Result};
use std::io::Read;
use std::path::Path;

pub const MAX_SHADER_BYTES: usize = 64 * 1024;
pub(crate) const BUILTIN: &str = include_str!("mesh.wgsl");
const WRAPPERS: &str = r#"
@fragment
fn fs_custom_main(in: VertexOut) -> @location(0) vec4<f32> {
    return covered(in, custom_shade(in, false));
}

@fragment
fn fs_custom_hdr(in: VertexOut) -> @location(0) vec4<f32> {
    let color = covered(in, custom_shade(in, true));
    return vec4<f32>(clamp(color.rgb, vec3<f32>(0.0), vec3<f32>(65000.0)), color.a);
}
"#;

/// A host-supplied WGSL function plus optional helpers, validated on the CPU.
/// The built-in vertex transform, resource declarations and entry points are
/// retained. Device pipeline validation is still required before activation.
#[derive(Clone)]
pub struct CustomShader {
    source: String,
}

impl CustomShader {
    pub fn new(extension: &str) -> Result<Self> {
        if extension.trim().is_empty() || extension.len() > MAX_SHADER_BYTES {
            return Err(Error("invalid custom shader size".into()));
        }
        let source = format!("{BUILTIN}\n{extension}\n{WRAPPERS}");
        let module = naga::front::wgsl::parse_str(&source)
            .map_err(|error| Error(error.emit_to_string(&source)))?;
        // The fixed ABI has eight camera and six material bindings. Extra
        // resources and entry points are outside this extension contract.
        if module
            .global_variables
            .iter()
            .filter(|(_, variable)| variable.binding.is_some())
            .count()
            != 14
            || module.entry_points.len() != 5
        {
            return Err(Error(
                "custom shader cannot declare additional resource bindings or entry points".into(),
            ));
        }
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(|error| Error(error.emit_to_string(&source)))?;
        Ok(Self { source })
    }

    /// Explicit host file load, never called during a frame.
    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take((MAX_SHADER_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        if bytes.len() > MAX_SHADER_BYTES {
            return Err(Error("custom shader exceeds byte limit".into()));
        }
        let extension = std::str::from_utf8(&bytes).map_err(|error| Error(error.to_string()))?;
        Self::new(extension)
    }

    pub fn source(&self) -> &str {
        &self.source
    }
}

/// Resolve a built-in or explicit host-selected fragment extension.
pub fn surface_shader(root: &Path, material: &SurfaceMaterial) -> Result<Option<CustomShader>> {
    material.validate()?;
    match material.shader {
        SurfaceShader::Standard | SurfaceShader::Legacy => Ok(None),
        SurfaceShader::Unlit => CustomShader::new(
            "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> { return vec4<f32>(textureSample(base_color, base_sampler, in.uv).rgb * in.color.rgb, surface_alpha(in)); }"
        ).map(Some),
        SurfaceShader::Custom => {
            let path = material.custom_shader.as_deref().ok_or_else(|| Error("missing custom shader".into()))?;
            CustomShader::load(&resource_path(root, path)?).map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str =
        "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> { return shade(in, hdr); }";

    #[test]
    fn validates_builtin_compatible_extension_and_demo() {
        let shader = CustomShader::new(VALID).unwrap();
        assert!(shader.source().contains("fn fs_custom_main"));
        assert!(shader.source().contains("fn fs_custom_hdr"));
        CustomShader::new(include_str!("../../../testdata/shaders/toon.wgsl")).unwrap();
    }

    #[test]
    fn rejects_missing_function_type_errors_and_oversize() {
        for source in [
            "",
            "fn not_a_shader() {}",
            "fn custom_shade(in: VertexOut, hdr: bool) -> f32 { return 1.0; }",
            "fn custom_shade(",
        ] {
            assert!(CustomShader::new(source).is_err());
        }
        assert!(CustomShader::new(&" ".repeat(MAX_SHADER_BYTES + 1)).is_err());
    }

    #[test]
    fn rejects_extra_bindings_entry_points_and_vertex_override() {
        for extra in [
            "@group(2) @binding(0) var<uniform> extra: vec4<f32>;",
            "@fragment fn extra() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }",
            "fn vs_main() -> f32 { return 0.0; }",
        ] {
            assert!(CustomShader::new(&format!("{VALID}\n{extra}")).is_err());
        }
    }
}
