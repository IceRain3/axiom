//! Guest side of ABI revision 1. Used by the `axiom_plugin!` macro; plugin
//! code should not call these directly.
use crate::{Description, PluginError, PluginResult};
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    /// Response buffer; valid until the next entry call from the host.
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Allocate an exactly-sized buffer the host fills before an entry call.
pub fn alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let buffer = vec![0u8; len as usize].into_boxed_slice();
    Box::into_raw(buffer) as *mut u8 as usize as i32
}

/// Take back ownership of a buffer produced by [`alloc`].
pub fn take_bytes(ptr: i32, len: i32) -> Vec<u8> {
    if ptr == 0 || len <= 0 {
        return Vec::new();
    }
    let slice = std::ptr::slice_from_raw_parts_mut(ptr as usize as *mut u8, len as usize);
    // SAFETY: the host passes back exactly one pointer/length pair returned
    // by `alloc` for this entry call, once; ownership returns to the guest.
    unsafe { Box::from_raw(slice) }.into_vec()
}

pub fn take_call(
    np: i32,
    nl: i32,
    ip: i32,
    il: i32,
) -> (PluginResult<String>, PluginResult<Value>) {
    let name = String::from_utf8(take_bytes(np, nl))
        .map_err(|_| PluginError::invalid("command name is not UTF-8"));
    let input = take_bytes(ip, il);
    let input = if input.is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_slice(&input).map_err(|error| PluginError::invalid(error.to_string()))
    };
    (name, input)
}

fn pack(bytes: Vec<u8>) -> i64 {
    OUT.with(|out| {
        let mut out = out.borrow_mut();
        *out = bytes;
        let ptr = out.as_ptr() as usize as u64;
        ((ptr << 32) | out.len() as u64) as i64
    })
}

pub fn bytes(bytes: Vec<u8>) -> i64 {
    pack(bytes)
}

pub fn describe(description: Description) -> i64 {
    pack(serde_json::to_vec(&description).unwrap_or_default())
}

pub fn envelope(result: PluginResult) -> i64 {
    let value = match result {
        Ok(value) => json!({"ok": value}),
        Err(error) => json!({"error": error}),
    };
    pack(serde_json::to_vec(&value).unwrap_or_default())
}

/// 0 on success, otherwise a packed error envelope.
/// A hook's answer that the plugin does not implement it: the host stops
/// calling it. Hosts before it was added never saw it from their plugins.
pub const HOOK_UNUSED: i64 = -1;

pub(crate) const UNUSED: &str = "hook_unused";

pub fn status(result: PluginResult<()>) -> i64 {
    match result {
        Ok(()) => 0,
        Err(error) if error.code == UNUSED => HOOK_UNUSED,
        Err(error) => envelope(Err(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelopes_are_ok_or_error() {
        let packed = envelope(Ok(json!(5)));
        let len = (packed as u64 & 0xffff_ffff) as usize;
        OUT.with(|out| {
            let out = out.borrow();
            assert_eq!(&out[..len], br#"{"ok":5}"#);
        });
        assert_eq!(status(Ok(())), 0);
        assert_ne!(status(Err(PluginError::invalid("x"))), 0);
        OUT.with(|out| {
            let value: Value = serde_json::from_slice(&out.borrow()).unwrap();
            assert_eq!(value["error"]["code"], "invalid_input");
        });
    }

    #[test]
    fn empty_buffers_are_handled() {
        assert_eq!(alloc(0), 0);
        assert!(take_bytes(0, 0).is_empty());
        let (name, input) = take_call(0, 0, 0, 0);
        assert_eq!(name.unwrap(), "");
        assert_eq!(input.unwrap(), Value::Null);
    }
}
