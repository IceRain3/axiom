//! Smaller copies of pictures for surfaces far away or seen at a flat angle,
//! made by the graphics card, and how materials are sampled.

/// How finely the pictures of materials are sampled, 0…3.
pub const TEXTURE_QUALITY: u32 = 2;

/// How many sizes a picture has, down to one texel.
pub(super) fn levels(width: u32, height: u32) -> u32 {
    u32::BITS - width.max(height).leading_zeros()
}

/// How often a picture is looked at where it is seen at a flat angle.
pub(super) fn looks(quality: u32) -> u16 {
    match quality {
        0 | 1 => 1,
        2 => 8,
        _ => 16,
    }
}

/// The sampler of materials: 0 takes the picture as it is, 1 its smaller
/// copies, 2 and 3 look at it from the angle it is seen at. Without
/// `anisotropy` the shader does that itself (`picture` in mesh.wgsl).
pub(super) fn sampler(device: &wgpu::Device, quality: u32, anisotropy: bool) -> wgpu::Sampler {
    let mips = if quality == 0 {
        wgpu::FilterMode::Nearest
    } else {
        wgpu::FilterMode::Linear
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Axiom material sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: mips,
        lod_max_clamp: if quality == 0 { 0.0 } else { 32.0 },
        anisotropy_clamp: if anisotropy { looks(quality) } else { 1 },
        ..Default::default()
    })
}

/// Makes the smaller copies, for colours and for other numbers.
#[derive(Default)]
pub(super) struct Halver {
    ways: [Option<wgpu::RenderPipeline>; 2],
}

/// Each texel is the mean of all it covers in the picture before, those at
/// its edges by their share. Colours are read as light, so that their mean is
/// one of light.
const HALVE: &str = "
@group(0) @binding(0) var before: texture_2d<f32>;

@vertex
fn corner(@builtin(vertex_index) at: u32) -> @builtin(position) vec4<f32> {
    let place = vec2<f32>(f32((at << 1u) & 2u), f32(at & 2u));
    return vec4<f32>(place * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn mean(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let whole = vec2<i32>(textureDimensions(before));
    let half = max(whole / 2, vec2<i32>(1));
    let scale = vec2<f32>(whole) / vec2<f32>(half);
    let low = floor(at.xy) * scale;
    let high = low + scale;
    let first = vec2<i32>(floor(low + 0.001));
    var sum = vec4<f32>(0.0);
    var all = 0.0;
    // At most three texels become one, and lie in four.
    for (var y = first.y; y < min(first.y + 4, whole.y); y += 1) {
        for (var x = first.x; x < min(first.x + 4, whole.x); x += 1) {
            let own = vec2<f32>(f32(x), f32(y));
            let part = max(min(own + 1.0, high) - max(own, low), vec2<f32>(0.0));
            let share = part.x * part.y;
            sum += textureLoad(before, vec2<i32>(x, y), 0) * share;
            all += share;
        }
    }
    return sum / max(all, 0.0001);
}
";

fn way(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Axiom smaller pictures"),
        source: wgpu::ShaderSource::Wgsl(HALVE.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Axiom smaller pictures"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("corner"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("mean"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        multiview: None,
        cache: None,
    })
}

impl Halver {
    /// Fill every size of `texture` after the first from the one before it.
    pub fn fill(&mut self, device: &wgpu::Device, texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        let format = texture.format();
        let way =
            self.ways[usize::from(format.is_srgb())].get_or_insert_with(|| way(device, format));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Axiom smaller pictures"),
        });
        let size = |level| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        for level in 1..texture.mip_level_count() {
            let before = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Axiom smaller pictures"),
                layout: &way.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&size(level - 1)),
                }],
            });
            let to = size(level);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom smaller pictures"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &to,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(way);
            pass.set_bind_group(0, &before, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::levels;

    #[test]
    fn a_picture_gets_smaller_down_to_one_texel() {
        for (size, wanted) in [((1, 1), 1), ((2, 1), 2), ((256, 256), 9), ((300, 5), 9)] {
            assert_eq!(levels(size.0, size.1), wanted, "{size:?}");
        }
    }
}
