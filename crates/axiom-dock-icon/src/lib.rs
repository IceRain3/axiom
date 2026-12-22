//! The Dock icon of a running macOS application. macOS windows have no
//! icon of their own, and an executable outside an `.app` bundle gets a
//! generic one in the Dock, so it is set while the application runs.
//!
//! AppKit declares this one setter unsafe; it is the only unsafe code here,
//! kept apart so that the editor itself still forbids unsafe code.

/// Show a PNG as the application's Dock icon. Returns whether it was set:
/// false off the main thread, for an unreadable image, and on every other
/// system (nothing happens there).
#[cfg(target_os = "macos")]
pub fn set(png: &[u8]) -> bool {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    let data = NSData::with_bytes(png);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return false;
    };
    // SAFETY: called on the main thread (`main`) with a valid image; the
    // only stated condition, that the image may not be None, holds.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&image)) };
    true
}

/// Show a PNG as the application's Dock icon (macOS only).
#[cfg(not(target_os = "macos"))]
pub fn set(_png: &[u8]) -> bool {
    false
}
