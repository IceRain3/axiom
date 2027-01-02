//! Screen-space UI (UI Documents, video overlays) drawn after
//! post-processing, before any host overlay.
use super::building::{Building, Module, Recipe};
use super::effects::EffectRenderer;
use crate::effects::{ScreenBatch, ScreenLayer, ScreenRun, ScreenVertex};
use std::sync::Arc;

pub(super) struct ScreenRenderer {
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<(wgpu::TextureFormat, Building)>,
    vertices: Option<(wgpu::Buffer, usize)>,
    /// The layers of the last frame, in their order.
    kept: Vec<Kept>,
}

/// A layer and the buffer it is in.
struct Kept {
    layer: Arc<ScreenLayer>,
    buffer: wgpu::Buffer,
}

/// What of a frame's interface went to the card.
#[derive(Default)]
pub(super) struct ScreenWork {
    pub draws: usize,
    pub bytes: usize,
}

fn vertex_buffer(device: &wgpu::Device, bytes: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Axiom screen vertices"),
        size: bytes.next_power_of_two().max(4096) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The parts of `now` that are not the same in `before`, in bytes.
fn changes(before: &[u8], now: &[u8]) -> Vec<std::ops::Range<usize>> {
    const PIECE: usize = 4096;
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, piece) in now.chunks(PIECE).enumerate() {
        let from = at * PIECE;
        let range = from..from + piece.len();
        if before.get(range.clone()) == Some(piece) {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => out.push(range),
        }
    }
    out
}

impl Kept {
    /// Take over another layer; returns how many bytes that took.
    fn follow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer: &Arc<ScreenLayer>,
    ) -> usize {
        if self.layer.id == layer.id {
            return 0;
        }
        const VERTEX: usize = std::mem::size_of::<ScreenVertex>();
        let place = |from: u32, own: &[ScreenVertex]| {
            let from = from as usize * VERTEX;
            from..from + std::mem::size_of_val(own)
        };
        let mut bytes = 0;
        let mut write = |buffer: &wgpu::Buffer, at: usize, data: &[u8]| {
            bytes += data.len();
            queue.write_buffer(buffer, at as u64, data);
        };
        if self.layer.base.id != layer.base.id {
            let now: &[u8] = bytemuck::cast_slice(&layer.base.vertices);
            let ranges = if self.buffer.size() < now.len() as u64 {
                self.buffer = vertex_buffer(device, now.len());
                std::iter::once(0..now.len()).collect()
            } else {
                // Where there were patches the card has something else.
                let patches = self.layer.patches.iter();
                for (from, (_, own)) in patches {
                    let range = place(*from, own);
                    let range = range.start.min(now.len())..range.end.min(now.len());
                    if !range.is_empty() {
                        write(&self.buffer, range.start, &now[range]);
                    }
                }
                changes(bytemuck::cast_slice(&self.layer.base.vertices), now)
            };
            // Many small writes cost more than a large one.
            let ranges = match ranges[..] {
                [ref first, .., ref last] if ranges.len() > 32 => {
                    std::iter::once(first.start..last.end).collect()
                }
                _ => ranges,
            };
            for range in ranges.into_iter().filter(|range| !range.is_empty()) {
                write(&self.buffer, range.start, &now[range]);
            }
            self.layer = Arc::new(ScreenLayer {
                patches: Default::default(),
                ..(**layer).clone()
            });
        }
        for (from, (number, own)) in &layer.patches {
            let known = self.layer.patches.get(from);
            if known.is_none_or(|(known, _)| known != number) {
                write(
                    &self.buffer,
                    place(*from, own).start,
                    bytemuck::cast_slice(own),
                );
            }
        }
        self.layer = layer.clone();
        bytes
    }
}

impl ScreenRenderer {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom screen layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom screen uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom screen group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            uniform,
            group,
            layout,
            pipelines: Vec::new(),
            vertices: None,
            kept: Vec::new(),
        }
    }

    pub(super) fn pipeline(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        textures: &wgpu::BindGroupLayout,
    ) -> &Building {
        if let Some(index) = self.pipelines.iter().position(|(f, _)| *f == format) {
            return &self.pipelines[index].1;
        }
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Axiom screen pipeline layout"),
            bind_group_layouts: &[&self.layout, textures, textures],
            push_constant_ranges: &[],
        });
        let pipeline = Building::begun(Recipe {
            beside: None,
targets: 1,
            samples: 1,
            label: "Axiom screen pipeline",
            module: Module::new(
                device,
                "Axiom screen shader",
                include_str!("../screen.wgsl"),
            ),
            layout,
            vertex: "vs_screen",
            buffers: vec![(
                std::mem::size_of::<ScreenVertex>() as u64,
                wgpu::VertexStepMode::Vertex,
                wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2].to_vec(),
            )],
            cull: None,
            depth: None,
            fragment: Some((
                "fs_screen",
                Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            )),
        });
        self.pipelines.push((format, pipeline));
        &self.pipelines.last().expect("screen pipeline").1
    }

    /// Draw the batches into `target` within `viewport`; returns the draw
    /// calls.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        viewport: [u32; 4],
        (layers, batches): (&[Arc<ScreenLayer>], &[ScreenBatch]),
        textures: &EffectRenderer,
    ) -> ScreenWork {
        let mut work = ScreenWork::default();
        self.kept.truncate(layers.len());
        for (at, layer) in layers.iter().enumerate() {
            if at == self.kept.len() {
                let empty = ScreenLayer::new(&[]).expect("nothing is fine");
                self.kept.push(Kept {
                    layer: Arc::new(empty),
                    buffer: vertex_buffer(device, std::mem::size_of_val(&layer.base.vertices[..])),
                });
            }
            work.bytes += self.kept[at].follow(device, queue, layer);
        }
        let vertices: Vec<ScreenVertex> = batches
            .iter()
            .flat_map(|batch| batch.vertices.iter().copied())
            .collect();
        if vertices.is_empty() && layers.iter().all(|layer| layer.len() == 0) {
            return work;
        }
        let [x, y, width, height] = viewport;
        let params = [
            width.max(1) as f32,
            height.max(1) as f32,
            if format.is_srgb() { 1.0 } else { 0.0 },
            0.0,
        ];
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&params));
        let bytes: &[u8] = bytemuck::cast_slice(&vertices);
        let fits = (self.vertices.as_ref()).is_some_and(|(_, size)| *size >= bytes.len());
        if !fits {
            let buffer = vertex_buffer(device, bytes.len());
            let size = buffer.size() as usize;
            self.vertices = Some((buffer, size));
        }
        let (buffer, _) = self.vertices.as_ref().expect("screen vertex buffer");
        if !bytes.is_empty() {
            queue.write_buffer(buffer, 0, bytes);
            work.bytes += bytes.len();
        }
        let loose = batches.iter().map(ScreenRun::from);
        let loose: Vec<_> = loose.collect();
        let kept = (self.kept.iter()).map(|kept| (kept.buffer.clone(), &kept.layer.base.runs[..]));
        let mut all: Vec<_> = kept.collect();
        all.push((buffer.clone(), &loose[..]));
        // The pipelines are part of this too.
        let all: Vec<(wgpu::Buffer, Vec<_>)> = (all.into_iter())
            .map(|(buffer, runs)| (buffer, runs.to_vec()))
            .collect();
        let group = self.group.clone();
        let pipeline = self
            .pipeline(device, format, textures.texture_layout())
            .clone();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom screen UI"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        for (buffer, runs) in &all {
            pass.set_vertex_buffer(0, buffer.slice(..));
            let mut first = 0u32;
            for &run in runs {
                let ScreenRun {
                    texture,
                    mask,
                    clip,
                    count,
                } = run;
                let clip = clip.unwrap_or([0, 0, width, height]);
                let left = clip[0].min(width);
                let top = clip[1].min(height);
                let right = clip[0].saturating_add(clip[2]).min(width);
                let bottom = clip[1].saturating_add(clip[3]).min(height);
                if count > 0 && right > left && bottom > top {
                    pass.set_scissor_rect(x + left, y + top, right - left, bottom - top);
                    pass.set_bind_group(1, textures.texture_bind(texture), &[]);
                    pass.set_bind_group(2, textures.texture_bind(mask), &[]);
                    pass.draw(first..first + count, 0..1);
                    work.draws += 1;
                }
                first += count;
            }
        }
        work
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_is_written() {
        let before = vec![7u8; 20_000];
        assert!(changes(&before, &before).is_empty());
        let mut now = before.clone();
        (now[5000], now[8500], now[19_999]) = (1, 1, 1);
        assert_eq!(changes(&before, &now), [4096..12_288, 16_384..20_000]);
        // Shorter and longer ones.
        assert!(changes(&before, &now[..4096]).is_empty());
        now.push(7);
        assert_eq!(changes(&before, &now)[1], 16_384..20_001);
        assert_eq!(changes(&[], &now).first(), Some(&(0..20_001)));
    }
}
