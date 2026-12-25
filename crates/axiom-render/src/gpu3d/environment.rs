//! Upload the baked diffuse and roughness-prefiltered studio cubemaps once.
use crate::environment::{baked, DIFFUSE_SIZE, SPECULAR_LEVELS, SPECULAR_SIZE};

pub(super) struct EnvironmentMaps {
    pub(super) specular: wgpu::TextureView,
    pub(super) diffuse: wgpu::TextureView,
    pub(super) sampler: wgpu::Sampler,
}

impl EnvironmentMaps {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let specular = cube(
            device,
            queue,
            SPECULAR_SIZE,
            &baked()[..SPECULAR_LEVELS as usize],
        );
        let diffuse = cube(
            device,
            queue,
            DIFFUSE_SIZE,
            &baked()[SPECULAR_LEVELS as usize..],
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Axiom environment sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            specular,
            diffuse,
            sampler,
        }
    }
}

fn cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    side: u32,
    levels: &[Vec<u8>],
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Axiom baked environment"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 6,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, pixels) in levels.iter().enumerate() {
        let level = level as u32;
        let size = (side >> level).max(1);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}
