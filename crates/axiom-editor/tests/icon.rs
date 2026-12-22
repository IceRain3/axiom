//! The Windows executable carries the logo: Explorer, shortcuts and the
//! taskbar take it from there.
#![cfg(all(target_os = "windows", feature = "desktop"))]

#[test]
fn the_executable_has_the_logo() {
    let executable = std::fs::read(env!("CARGO_BIN_EXE_axiom-editor")).unwrap();
    // The largest image of the icon is stored as it is.
    let image: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon-256.png"));
    assert!(executable.windows(image.len()).any(|bytes| bytes == image));
}
