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
    /// The file it is from.
    name: Option<String>,
}

/// WGSL whose functions do not discard but remember it and return: see
/// `axiom_dropped` in `mesh.wgsl`. Lines stay where they are.
fn gathered(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len() + 256);
    // What the function around returns, and where its head begins.
    let (mut returns, mut head) = (None::<String>, None::<usize>);
    let (mut at, mut kept) = (0, 0);
    while at < bytes.len() {
        let rest = &source[at..];
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            // They may hold others.
            let mut depth = 0;
            loop {
                let rest = &source[at..];
                if rest.starts_with("/*") {
                    (depth, at) = (depth + 1, at + 2);
                } else if rest.starts_with("*/") {
                    (depth, at) = (depth - 1, at + 2);
                } else {
                    match rest.chars().next() {
                        Some(next) => at += next.len_utf8(),
                        None => break,
                    }
                }
                if depth == 0 {
                    break;
                }
            }
        } else if rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
            let word = &rest[..end.unwrap_or(rest.len())];
            if word == "fn" {
                head = Some(at);
            } else if word == "discard" {
                let back = returns.as_ref().map(|kind| format!(" {kind}()"));
                out.push_str(&source[kept..at]);
                let back = back.unwrap_or_default();
                out.push_str(&format!("{{ axiom_dropped = true; return{back}; }}"));
                // The semicolon is of no use to a block.
                let after = &rest[word.len()..];
                let blank = after.len() - after.trim_start().len();
                kept = at + word.len();
                if after.trim_start().starts_with(';') {
                    out.push_str(&after[..blank]);
                    kept += blank + 1;
                }
                at = kept;
                continue;
            }
            at += word.len();
        } else {
            if let (Some(from), true) = (head, rest.starts_with('{')) {
                let head_text = &source[from..at];
                returns = head_text
                    .rfind("->")
                    .map(|arrow| head_text[arrow + 2..].trim().to_owned());
                head = None;
            }
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&source[kept..]);
    out
}

fn validate(module: &naga::Module, source: &str) -> Result<()> {
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(module)
    .map(|_| ())
    .map_err(|error| Error(error.emit_to_string(source)))
}

impl CustomShader {
    pub fn new(extension: &str) -> Result<Self> {
        if extension.trim().is_empty() || extension.len() > MAX_SHADER_BYTES {
            return Err(Error("invalid custom shader size".into()));
        }
        let source = format!("{BUILTIN}\n{}\n{WRAPPERS}", gathered(extension));
        let module = naga::front::wgsl::parse_str(&source).map_err(|error| {
            // Told of what was written, not of what was made of it.
            let written = format!("{BUILTIN}\n{extension}\n{WRAPPERS}");
            match naga::front::wgsl::parse_str(&written) {
                Err(error) => Error(error.emit_to_string(&written)),
                Ok(_) => Error(error.emit_to_string(&source)),
            }
        })?;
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
        validate(&module, &source)?;
        Ok(Self { source, name: None })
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

    /// The name of its file, for errors the graphics card finds later.
    pub fn named(mut self, name: &str) -> Self {
        self.name = Some(name.to_owned());
        self
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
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
            let shader = CustomShader::load(&resource_path(root, path)?);
            let told = |error: Error| Error(format!("{path}: {}", error.0));
            Ok(Some(shader.map_err(told)?.named(path)))
        }
    }
}

/// Shaders that discard in many ways; those of Windows had trouble with them.
#[cfg(test)]
pub(crate) const CUTTING: [(&str, &str); 7] = [
    (
        "checker",
        "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let tex = textureLoad(base_color, vec2<i32>(in.uv * 512.0), 0);
    if tex.a < 0.5 { discard; }
    if floor(in.uv.x + 0.0001) == 8.0 {
        let cell = vec2<i32>(in.clip.xy);
        if (cell.x + cell.y) % 2 == 0 { discard; }
    }
    var c = tex.rgb;
    if game_value(3) > 0.5 { c = max(c, vec3<f32>(0.86)); }
    return vec4<f32>(c, 1.0);
}",
    ),
    (
        "loop",
        "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    var c = shade(in, hdr);
    for (var i = 0; i < 6; i += 1) {
        let p = fract(in.uv * f32(i + 2)) - 0.5;
        if dot(p, p) < 0.01 * game_value(1) { discard; }
        if p.x > 0.4 && in.values.x > 0.5 { discard; }
        c = vec4<f32>(c.rgb * (1.0 - 0.05 * length(p)), c.a);
    }
    return c;
}",
    ),
    (
        "helper",
        "fn cut(at: vec2<f32>, side: f32) -> f32 {
    if at.x < side { discard; }
    if at.y < side {
        let t = textureSampleLevel(base_color, base_sampler, at, 0.0);
        if t.a < 0.3 { if t.r > 0.2 { discard; } }
        return t.g;
    }
    return 1.0;
}
fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let k = cut(in.uv, 0.1) * cut(in.uv.yx, 0.2);
    let base = shade(in, hdr);
    if k < 0.01 { discard; }
    return vec4<f32>(base.rgb * k, base.a);
}",
    ),
    (
        "switch",
        "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let tex = textureLoad(base_color, vec2<i32>(in.uv * 64.0), 0);
    var c = tex.rgb;
    switch i32(in.values.x) {
        case 1: { if tex.a < 0.5 { discard; } c = c.bgr; }
        case 2, 3: { if (i32(in.clip.x) & 1) == 0 { discard; } }
        default: { if tex.a < 0.1 { discard; } }
    }
    if in.values.y > 0.0 {
        var i = 0;
        loop {
            if i >= 4 { break; }
            if c.r > f32(i) * 0.3 { if c.g < 0.1 { discard; } }
            i += 1;
        }
    }
    return vec4<f32>(c, tex.a);
}",
    ),
    (
        "early",
        "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let n = surface_normal(in);
    if n.y > 0.9 { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }
    if n.y < -0.9 { discard; }
    let t = textureSample(base_color, base_sampler, in.uv + vec2<f32>(sin(game_time()), 0.0));
    if t.a < 0.5 {
        if game_vector(1).x > 0.0 { return vec4<f32>(1.0); }
        discard;
    }
    return t * in.color;
}",
    ),
    (
        "end",
        "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    if in.uv.x > 0.5 { return shaded(in, hdr); }
    discard;
}",
    ),
    (
        "march",
        "fn march(at: vec3<f32>) -> vec3<f32> {
    var p = at;
    for (var i = 0; i < 64; i += 1) {
        if length(p) > 20.0 { discard; }
        if p.y < 0.2 { return p; }
        p += normalize(at - camera.eye.xyz) * 0.3;
    }
    return p;
}
fn hole_at(p: vec3<f32>) { if p.x > 5.0 { discard; } }
fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let p = march(in.world);
    hole_at(p);
    let t = textureSample(base_color, base_sampler, p.xz);
    if t.a < 0.5 { if p.x > 0.0 { discard; } else if p.z > 1.0 { discard; } }
    return vec4<f32>(t.rgb, 0.5);
}",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shader_discards_once_at_the_end() {
        for (name, source) in CUTTING {
            let shader =
                CustomShader::new(source).unwrap_or_else(|error| panic!("{name}: {error}"));
            let own = &shader.source()[BUILTIN.len()..];
            assert!(!own.contains("discard;"), "{name}");
            let lines = |text: &str| text.lines().count();
            assert_eq!(lines(own), lines(source) + lines(WRAPPERS) + 1, "{name}");
        }
        let text = "// discard;\n/* fn a() -> /* discard; */ f32 */\nfn b(@location(0) c: f32) { discard ; }\nlet discarded = 1;\nfn d() -> array<f32, 2> {\n discard; }";
        let made = "// discard;\n/* fn a() -> /* discard; */ f32 */\nfn b(@location(0) c: f32) { { axiom_dropped = true; return; }  }\nlet discarded = 1;\nfn d() -> array<f32, 2> {\n { axiom_dropped = true; return array<f32, 2>(); } }";
        assert_eq!(gathered(text), made);
        for broken in ["/* /* ы */", "discard", "fn", "{", "ы discard;"] {
            gathered(broken);
        }
        // An error shows what was written.
        let error = CustomShader::new(
            "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> { discard; retur; }",
        );
        let error = error.err().unwrap().0;
        assert!(!error.contains("axiom_dropped"), "{error}");
    }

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
