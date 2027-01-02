//! Pipelines that threads build. Compiling a shader takes from milliseconds
//! to seconds, by the graphics API and the driver: no frame waits for one
//! that can be drawn without, and at the start they are built side by side.
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};

thread_local! {
    /// Errors the graphics card tells while this thread builds something.
    static TOLD: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// For `Device::on_uncaptured_error`: what goes wrong while a pipeline is
/// built belongs to its shader, everything else ends the program as ever.
pub(crate) fn uncaptured(error: wgpu::Error) {
    let kept = TOLD.with(|told| {
        let mut told = told.borrow_mut();
        let first = told.as_mut().map(|text| {
            if text.is_empty() {
                *text = error.to_string();
            }
        });
        first.is_some()
    });
    if !kept {
        panic!("wgpu error: {error}");
    }
}

/// Do something and return the first error the graphics card told of it.
fn watched<T>(work: impl FnOnce() -> T) -> std::result::Result<T, String> {
    TOLD.with(|told| *told.borrow_mut() = Some(String::new()));
    let made = work();
    let error = TOLD.with(|told| told.borrow_mut().take());
    match error.filter(|text| !text.is_empty()) {
        Some(error) => Err(error),
        None => Ok(made),
    }
}

/// WGSL, parsed once by whoever needs it first.
#[derive(Clone)]
pub(super) struct Module(Arc<ModuleSlot>);

struct ModuleSlot {
    device: wgpu::Device,
    label: &'static str,
    source: Cow<'static, str>,
    made: OnceLock<wgpu::ShaderModule>,
}

impl Module {
    pub fn new(
        device: &wgpu::Device,
        label: &'static str,
        source: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self(Arc::new(ModuleSlot {
            device: device.clone(),
            label,
            source: source.into(),
            made: OnceLock::new(),
        }))
    }

    fn get(&self) -> &wgpu::ShaderModule {
        let slot = &self.0;
        slot.made.get_or_init(|| {
            slot.device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(slot.label),
                    source: wgpu::ShaderSource::Wgsl(slot.source.clone()),
                })
        })
    }
}

/// A vertex buffer: bytes of an element, what it steps by, its attributes.
pub(super) type BufferLayout = (u64, wgpu::VertexStepMode, Vec<wgpu::VertexAttribute>);

/// All that a pipeline is built from.
#[derive(Clone)]
pub(super) struct Recipe {
    pub label: &'static str,
    pub module: Module,
    pub layout: wgpu::PipelineLayout,
    pub vertex: &'static str,
    pub buffers: Vec<BufferLayout>,
    pub cull: Option<wgpu::Face>,
    pub depth: Option<wgpu::DepthStencilState>,
    /// Its target, none when it only decides about the depth.
    pub fragment: Option<(&'static str, Option<wgpu::ColorTargetState>)>,
    /// Of each pixel of its target.
    pub samples: u32,
    /// How many such targets the shader writes.
    pub targets: usize,
    /// Another one after them, of its own format.
    pub beside: Option<wgpu::TextureFormat>,
}

impl Recipe {
    fn build(&self) -> wgpu::RenderPipeline {
        let module = self.module.get();
        let buffers: Vec<_> = self
            .buffers
            .iter()
            .map(
                |(array_stride, step_mode, attributes)| wgpu::VertexBufferLayout {
                    array_stride: *array_stride,
                    step_mode: *step_mode,
                    attributes,
                },
            )
            .collect();
        let targets = self.fragment.as_ref().map(|(_, target)| {
            let all = target
                .iter()
                .flat_map(|own| vec![own.clone(); self.targets]);
            let beside = self.beside.map(wgpu::ColorTargetState::from);
            all.chain(beside).map(Some).collect::<Vec<_>>()
        });
        let device = &self.module.0.device;
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.label),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(self.vertex),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: self.cull,
                ..Default::default()
            },
            depth_stencil: self.depth.clone(),
            multisample: wgpu::MultisampleState {
                count: self.samples,
                ..Default::default()
            },
            fragment: self
                .fragment
                .as_ref()
                .zip(targets.as_ref())
                .map(|((entry, _), targets)| wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
            multiview: None,
            cache: None,
        })
    }
}

/// A pipeline that is there, or is being built, or has only been thought of.
/// Used as a pipeline it is waited for.
#[derive(Clone)]
pub(super) struct Building(Arc<Slot>);

struct Slot {
    recipe: Recipe,
    begun: AtomicBool,
    made: OnceLock<std::result::Result<wgpu::RenderPipeline, String>>,
}

impl Building {
    pub fn new(recipe: Recipe) -> Self {
        Self(Arc::new(Slot {
            recipe,
            begun: AtomicBool::new(false),
            made: OnceLock::new(),
        }))
    }

    /// [`Self::new`], with a thread already at it.
    pub fn begun(recipe: Recipe) -> Self {
        let building = Self::new(recipe);
        building.begin();
        building
    }

    /// Have a thread build it, once.
    pub fn begin(&self) {
        if !self.0.begun.swap(true, Ordering::Relaxed) {
            let kiln = kiln();
            hold(&kiln.waiting).push_back(Arc::downgrade(&self.0));
            kiln.more.notify_one();
        }
    }

    /// [`Self::begin`] before all others: something waits for it.
    pub fn hurry(&self) {
        if self.done().is_none() {
            self.0.begun.store(true, Ordering::Relaxed);
            let kiln = kiln();
            // It may be in the line already; whoever comes second finds it.
            hold(&kiln.waiting).push_front(Arc::downgrade(&self.0));
            kiln.more.notify_one();
        }
    }

    /// The pipeline or why there is none, now.
    pub fn wait(&self) -> &std::result::Result<wgpu::RenderPipeline, String> {
        self.0.wait()
    }

    /// The same when it is known.
    pub fn done(&self) -> Option<&std::result::Result<wgpu::RenderPipeline, String>> {
        self.0.made.get()
    }

    /// Whether a thread is at it or will be.
    pub fn pending(&self) -> bool {
        self.0.begun.load(Ordering::Relaxed) && self.0.made.get().is_none()
    }
}

impl Slot {
    fn wait(&self) -> &std::result::Result<wgpu::RenderPipeline, String> {
        self.made.get_or_init(|| watched(|| self.recipe.build()))
    }
}

/// Those of the engine itself have no errors to answer for.
impl Deref for Building {
    type Target = wgpu::RenderPipeline;
    fn deref(&self) -> &wgpu::RenderPipeline {
        match self.wait() {
            Ok(pipeline) => pipeline,
            Err(error) => panic!("wgpu error: {error}"),
        }
    }
}

struct Kiln {
    waiting: Mutex<VecDeque<Weak<Slot>>>,
    more: Condvar,
}

fn hold(waiting: &Mutex<VecDeque<Weak<Slot>>>) -> std::sync::MutexGuard<'_, VecDeque<Weak<Slot>>> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The threads of all renderers. One processor is left to the game.
fn kiln() -> &'static Kiln {
    static KILN: OnceLock<Kiln> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let kiln = KILN.get_or_init(|| Kiln {
        waiting: Mutex::default(),
        more: Condvar::new(),
    });
    STARTED.call_once(|| {
        let processors = std::thread::available_parallelism().map_or(2, usize::from);
        for _ in 0..processors.saturating_sub(1).clamp(1, 6) {
            let started = std::thread::Builder::new()
                .name("axiom-shaders".into())
                .spawn(move || loop {
                    let mut waiting = hold(&kiln.waiting);
                    let next = loop {
                        if let Some(next) = waiting.pop_front() {
                            break next;
                        }
                        waiting = kiln
                            .more
                            .wait(waiting)
                            .unwrap_or_else(PoisonError::into_inner);
                    };
                    drop(waiting);
                    // Nobody may need it any more.
                    if let Some(slot) = next.upgrade() {
                        let work = std::panic::AssertUnwindSafe(|| {
                            slot.wait();
                        });
                        let _ = std::panic::catch_unwind(work);
                    }
                });
            // Whoever needs a pipeline builds it then.
            if let Err(error) = started {
                eprintln!("a thread for shaders did not start: {error}");
            }
        }
    });
    kiln
}
