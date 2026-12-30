//! Upload the diffuse and roughness-prefiltered cubemaps of the studio, or of
//! what is around a scene, when that changes.
use crate::environment::{
    baked, reflection_table, EnvironmentSettings, EnvironmentSource, Surroundings, DIFFUSE_SIZE,
    SPECULAR_LEVELS, SPECULAR_SIZE, TABLE_SIZE,
};
use std::sync::mpsc::{sync_channel, Receiver};

type Baked = (Surroundings, Vec<Vec<u8>>);

pub(super) struct EnvironmentMaps {
    pub(super) specular: wgpu::TextureView,
    pub(super) diffuse: wgpu::TextureView,
    pub(super) sampler: wgpu::Sampler,
    /// [`reflection_table`].
    pub(super) table: wgpu::TextureView,
    /// What they are of; None: the studio.
    shown: Option<Surroundings>,
    /// Worked out next to the frames.
    baking: Option<Receiver<Baked>>,
}

impl EnvironmentMaps {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let [specular, diffuse] = maps(device, queue, baked(), wgpu::TextureFormat::Rgba8Unorm);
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
            table: table(device, queue),
            shown: None,
            baking: None,
        }
    }

    /// Maps of what is around, before a frame; true: there are others now.
    /// The first time it is waited for; a sky that changes later is worked
    /// out on the side while the former one is seen.
    pub(super) fn follow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        settings: EnvironmentSettings,
        around: &Surroundings,
    ) -> bool {
        if !settings.enabled {
            return false;
        }
        if settings.source == EnvironmentSource::Studio {
            self.baking = None;
            let changed = self.shown.take().is_some();
            if changed {
                let format = wgpu::TextureFormat::Rgba8Unorm;
                [self.specular, self.diffuse] = maps(device, queue, baked(), format);
            }
            return changed;
        }
        let ready = match &self.baking {
            Some(baking) => match baking.try_recv() {
                Ok(ready) => Some(ready),
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            },
            None if self.shown.as_ref() == Some(around) => return false,
            None if self.shown.is_none() => Some((around.clone(), around.bake())),
            None => None,
        };
        self.baking = None;
        let Some((shown, levels)) = ready else {
            let (send, baking) = sync_channel(1);
            let around = around.clone();
            rayon::spawn(move || {
                let levels = around.bake();
                let _ = send.send((around, levels));
            });
            self.baking = Some(baking);
            return false;
        };
        let format = wgpu::TextureFormat::Rgba16Float;
        [self.specular, self.diffuse] = maps(device, queue, &levels, format);
        self.shown = Some(shown);
        true
    }
}

fn table(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: TABLE_SIZE,
        height: TABLE_SIZE,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Axiom reflection table"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        reflection_table(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(TABLE_SIZE * 8),
            rows_per_image: Some(TABLE_SIZE),
        },
        size,
    );
    texture.create_view(&Default::default())
}

/// The specular levels and the diffuse one.
fn maps(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    levels: &[Vec<u8>],
    format: wgpu::TextureFormat,
) -> [wgpu::TextureView; 2] {
    let (specular, diffuse) = levels.split_at(SPECULAR_LEVELS as usize);
    [
        cube(device, queue, SPECULAR_SIZE, specular, format),
        cube(device, queue, DIFFUSE_SIZE, diffuse, format),
    ]
}

fn cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    side: u32,
    levels: &[Vec<u8>],
    format: wgpu::TextureFormat,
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
        format,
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
                bytes_per_row: Some(size * format.block_copy_size(None).unwrap_or(4)),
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
