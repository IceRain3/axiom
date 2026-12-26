//! Smaller copies of pictures for surfaces far away or seen at a flat angle,
//! made by the graphics card, and how materials are sampled.
use wgpu::util::{TextureBlitter, TextureBlitterBuilder};

/// How finely the pictures of materials are sampled, 0…3.
pub const TEXTURE_QUALITY: u32 = 2;

/// How many sizes a picture has, down to one texel.
pub(super) fn levels(width: u32, height: u32) -> u32 {
    u32::BITS - width.max(height).leading_zeros()
}

/// The sampler of materials: 0 takes the picture as it is, 1 its smaller
/// copies, 2 and 3 look at it from the angle it is seen at.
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
        anisotropy_clamp: match quality {
            2 if anisotropy => 8,
            3.. if anisotropy => 16,
            _ => 1,
        },
        ..Default::default()
    })
}

/// Makes the smaller copies, for colours and for other numbers.
#[derive(Default)]
pub(super) struct Halver {
    blitters: [Option<TextureBlitter>; 2],
}

impl Halver {
    /// Fill every size of `texture` after the first from the one before it.
    pub fn fill(&mut self, device: &wgpu::Device, texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        let format = texture.format();
        let blitter = self.blitters[usize::from(format.is_srgb())].get_or_insert_with(|| {
            TextureBlitterBuilder::new(device, format)
                .sample_type(wgpu::FilterMode::Linear)
                .build()
        });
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
            blitter.copy(device, &mut encoder, &size(level - 1), &size(level));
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
