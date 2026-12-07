//! Optional asynchronous GPU timestamp readback. One outstanding sample;
//! frames continue without waiting when the readback has not completed.
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

const IDLE: u8 = 0;
const PENDING: u8 = 1;
const MAPPED: u8 = 2;
const FAILED: u8 = 3;

pub(super) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    state: Arc<AtomicU8>,
    period_ns: f64,
    latest_ms: Option<f64>,
}

impl GpuTimer {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let period_ns = f64::from(queue.get_timestamp_period());
        if period_ns <= 0.0 || !period_ns.is_finite() {
            return None;
        }
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("Axiom opaque pass timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let resolved = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom timestamp resolve"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom timestamp readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Some(Self {
            queries,
            resolved,
            readback,
            state: Arc::new(AtomicU8::new(IDLE)),
            period_ns,
            latest_ms: None,
        })
    }

    pub(super) fn ready(&self) -> bool {
        self.state.load(Ordering::Acquire) == IDLE
    }

    pub(super) fn writes(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        }
    }

    pub(super) fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.resolve_query_set(&self.queries, 0..2, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.readback, 0, 16);
    }

    pub(super) fn map(&mut self) {
        self.state.store(PENDING, Ordering::Release);
        let state = self.state.clone();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                state.store(
                    if result.is_ok() { MAPPED } else { FAILED },
                    Ordering::Release,
                );
            });
    }

    pub(super) fn poll(&mut self, device: &wgpu::Device) {
        let _ = device.poll(wgpu::Maintain::Poll);
        match self.state.load(Ordering::Acquire) {
            MAPPED => {
                let bytes = self.readback.slice(..).get_mapped_range();
                let start = u64::from_ne_bytes(bytes[0..8].try_into().expect("timestamp size"));
                let end = u64::from_ne_bytes(bytes[8..16].try_into().expect("timestamp size"));
                self.latest_ms = end
                    .checked_sub(start)
                    .map(|ticks| ticks as f64 * self.period_ns / 1e6);
                drop(bytes);
                self.readback.unmap();
                self.state.store(IDLE, Ordering::Release);
            }
            FAILED => self.latest_ms = None,
            _ => {}
        }
    }

    pub(super) fn latest(&self) -> Option<f64> {
        self.latest_ms
    }
}
