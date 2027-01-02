//! Compiled shaders kept on the disk. In a program of its own: the folders
//! are those of the whole program.
#![cfg(feature = "gpu")]
use axiom_render::gpu::{keep_shaders, shader_counts, GpuContext};
use axiom_render::gpu3d::{prepare_shaders, Renderer3d};
use std::path::{Path, PathBuf};

fn shader(text: &str, make: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    let parts: [&[u8]; 2] = [text.as_bytes(), b"vs_main"];
    wgpu::hal::shader_store::of::<()>(&parts, || Ok(make())).unwrap()
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(folder).into_iter().flatten();
    all.map(|file| file.unwrap().path()).collect()
}

#[test]
fn a_shader_is_compiled_once_and_kept() {
    let root = std::env::temp_dir().join(format!("axiom-shaders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (shipped, kept) = (root.join("game"), root.join("user"));
    // Nobody asked to keep anything.
    assert_eq!(shader("one", || vec![1]), [1]);
    assert_eq!(shader("one", || vec![2]), [2]);
    keep_shaders(Vec::new(), Some(shipped.clone()));
    assert_eq!(shader("one", || vec![3; 100]), [3; 100]);
    assert_eq!(files(&shipped).len(), 1);
    // The game finds what was made at its build, and adds its own elsewhere.
    keep_shaders(vec![shipped.clone()], Some(kept.clone()));
    let (found, made) = shader_counts();
    assert_eq!(shader("one", || unreachable!()), [3; 100]);
    assert_eq!(shader("two", || vec![4]), [4]);
    assert_eq!(shader("two", || unreachable!()), [4]);
    assert_eq!(shader_counts(), (found + 2, made + 1));
    assert_eq!((files(&shipped).len(), files(&kept).len()), (1, 1));
    // One that was cut off or changed is made anew.
    let file = files(&kept).remove(0);
    let whole = std::fs::read(&file).unwrap();
    let nonsense = b"nonsense, long enough";
    for broken in [&whole[..whole.len() - 1], &whole[..10], b"", nonsense] {
        std::fs::write(&file, broken).unwrap();
        assert_eq!(shader("two", || vec![5]), [5]);
        assert_eq!(shader("two", || unreachable!()), [5]);
    }
    // A folder that cannot be made costs nothing but the time.
    std::fs::write(root.join("file"), "").unwrap();
    keep_shaders(Vec::new(), Some(root.join("file")));
    assert_eq!(shader("three", || vec![6]), [6]);

    // Direct3D: a second renderer compiles nothing. Others keep their own.
    keep_shaders(Vec::new(), None);
    let Ok(context) = pollster::block_on(GpuContext::headless()) else {
        eprintln!("no GPU adapter; skipped");
        return;
    };
    let all = root.join("all");
    let count = pollster::block_on(prepare_shaders(&all, &[])).unwrap();
    let before = shader_counts();
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
    renderer.prepare(&[]);
    let after = shader_counts();
    if context.backend() == wgpu::Backends::DX12 {
        assert!(count > 20, "{count}");
        assert!(after.0 >= before.0 + files(&all).len());
    } else {
        assert_eq!((count, files(&all).len()), (0, 0));
    }
    assert_eq!(after.1, before.1, "all were there");
    std::fs::remove_dir_all(&root).unwrap();
}
