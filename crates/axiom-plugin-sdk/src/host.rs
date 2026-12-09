//! Calls from a plugin into the engine. Every call is checked against the
//! capabilities in `axiom-plugin.json`: `observe:<pattern>` allows read
//! commands, `call:<pattern>` allows read and write commands and `data`
//! allows the plugin's own persistent block. Engine access works in write
//! commands and lifecycle hooks; read commands and UI panels get
//! `host_unavailable`.
use crate::{PluginError, PluginResult};
use serde_json::Value;

/// Invoke an engine command, e.g. `host::call("world.spawn", json!({...}))`.
/// Errors carry stable codes: `capability_denied`, `unknown_command`,
/// `command_failed`, `host_unavailable`.
pub fn call(command: &str, input: serde_json::Value) -> PluginResult {
    let input = serde_json::to_vec(&input).map_err(|e| PluginError::invalid(e.to_string()))?;
    envelope(sys::call(command.as_bytes(), &input))
}

/// The plugin's persistent data block (schema from the manifest, value).
pub mod data {
    use super::*;

    pub fn get() -> PluginResult<Option<(u32, Value)>> {
        let value = envelope(sys::data_get())?;
        if value.is_null() {
            return Ok(None);
        }
        let schema = value
            .get("schema")
            .and_then(Value::as_u64)
            .ok_or_else(|| PluginError::new("invalid_data", "data block without schema"))?;
        let value = value.get("value").cloned().unwrap_or(Value::Null);
        Ok(Some((schema as u32, value)))
    }

    pub fn set(value: &Value) -> PluginResult<()> {
        let bytes = serde_json::to_vec(value).map_err(|e| PluginError::invalid(e.to_string()))?;
        envelope(sys::data_set(&bytes)).map(|_| ())
    }
}

/// Log lines are visible through the `wasm.logs` command.
pub mod log {
    pub fn error(message: &str) {
        super::sys::log(0, message);
    }

    pub fn warn(message: &str) {
        super::sys::log(1, message);
    }

    pub fn info(message: &str) {
        super::sys::log(2, message);
    }

    pub fn debug(message: &str) {
        super::sys::log(3, message);
    }
}

fn envelope(bytes: Vec<u8>) -> PluginResult {
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| PluginError::new("host_protocol", e.to_string()))?;
    if let Some(ok) = value.get("ok") {
        return Ok(ok.clone());
    }
    let error = value.get("error").cloned().unwrap_or(Value::Null);
    Err(serde_json::from_value(error)
        .unwrap_or_else(|_| PluginError::new("host_protocol", "malformed host response")))
}

#[cfg(target_arch = "wasm32")]
mod sys {
    #[link(wasm_import_module = "axiom")]
    extern "C" {
        #[link_name = "call"]
        fn host_call(np: i32, nl: i32, ip: i32, il: i32) -> i32;
        #[link_name = "result"]
        fn host_result(ptr: i32) -> i32;
        #[link_name = "log"]
        fn host_log(level: i32, ptr: i32, len: i32);
        #[link_name = "data_get"]
        fn host_data_get() -> i32;
        #[link_name = "data_set"]
        fn host_data_set(ptr: i32, len: i32) -> i32;
    }

    fn pending(len: i32) -> Vec<u8> {
        let mut buffer = vec![0u8; len.max(0) as usize];
        // SAFETY: the host copies exactly `len` pending bytes into the buffer.
        unsafe { host_result(buffer.as_mut_ptr() as i32) };
        buffer
    }

    pub fn call(name: &[u8], input: &[u8]) -> Vec<u8> {
        // SAFETY: pointers and lengths describe live guest slices.
        let len = unsafe {
            host_call(
                name.as_ptr() as i32,
                name.len() as i32,
                input.as_ptr() as i32,
                input.len() as i32,
            )
        };
        pending(len)
    }

    pub fn log(level: i32, message: &str) {
        // SAFETY: pointer and length describe a live guest string.
        unsafe { host_log(level, message.as_ptr() as i32, message.len() as i32) }
    }

    pub fn data_get() -> Vec<u8> {
        // SAFETY: no arguments; the response is read through `pending`.
        pending(unsafe { host_data_get() })
    }

    pub fn data_set(value: &[u8]) -> Vec<u8> {
        // SAFETY: pointer and length describe a live guest slice.
        pending(unsafe { host_data_set(value.as_ptr() as i32, value.len() as i32) })
    }
}

/// Native builds have no engine. A test can install a mock handler.
#[cfg(not(target_arch = "wasm32"))]
mod sys {
    use super::mock;
    use serde_json::{json, Value};

    fn unavailable() -> Vec<u8> {
        serde_json::to_vec(&json!({"error": {"code": "host_unavailable", "message": "no engine outside wasm32; install host::mock for tests"}})).unwrap_or_default()
    }

    pub fn call(name: &[u8], input: &[u8]) -> Vec<u8> {
        let name = String::from_utf8_lossy(name).into_owned();
        let input: Value = serde_json::from_slice(input).unwrap_or(Value::Null);
        mock::dispatch(&name, input).unwrap_or_else(unavailable)
    }

    pub fn log(level: i32, message: &str) {
        mock::log(level, message);
    }

    pub fn data_get() -> Vec<u8> {
        mock::dispatch("@data_get", Value::Null).unwrap_or_else(unavailable)
    }

    pub fn data_set(value: &[u8]) -> Vec<u8> {
        let value: Value = serde_json::from_slice(value).unwrap_or(Value::Null);
        mock::dispatch("@data_set", value).unwrap_or_else(unavailable)
    }
}

/// Native-only stand-in for the engine, for unit tests of plugin logic.
#[cfg(not(target_arch = "wasm32"))]
pub mod mock {
    use crate::PluginResult;
    use serde_json::{json, Value};
    use std::cell::RefCell;

    type Handler = Box<dyn Fn(&str, Value) -> PluginResult>;

    thread_local! {
        static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
        static LOGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    /// Handle engine calls in this thread. `@data_get` and `@data_set`
    /// receive plugin data requests.
    pub fn install(handler: impl Fn(&str, Value) -> PluginResult + 'static) {
        HANDLER.with(|slot| *slot.borrow_mut() = Some(Box::new(handler)));
    }

    pub fn clear() {
        HANDLER.with(|slot| *slot.borrow_mut() = None);
        LOGS.with(|logs| logs.borrow_mut().clear());
    }

    pub fn logs() -> Vec<String> {
        LOGS.with(|logs| logs.borrow().clone())
    }

    pub(super) fn log(level: i32, message: &str) {
        LOGS.with(|logs| logs.borrow_mut().push(format!("{level}:{message}")));
    }

    pub(super) fn dispatch(name: &str, input: Value) -> Option<Vec<u8>> {
        HANDLER.with(|slot| {
            let slot = slot.borrow();
            let handler = slot.as_ref()?;
            let value = match handler(name, input) {
                Ok(value) => json!({"ok": value}),
                Err(error) => json!({"error": error}),
            };
            serde_json::to_vec(&value).ok()
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_host_is_unavailable_until_mocked() {
        mock::clear();
        assert_eq!(
            call("core.ping", json!({})).unwrap_err().code,
            "host_unavailable"
        );
        mock::install(|name, input| match name {
            "core.ping" => Ok(json!({"status": "ok", "echo": input})),
            "@data_get" => Ok(json!({"schema": 2, "value": [1]})),
            _ => Err(PluginError::new("capability_denied", name)),
        });
        assert_eq!(call("core.ping", json!(1)).unwrap()["echo"], 1);
        assert_eq!(
            call("world.spawn", json!({})).unwrap_err().code,
            "capability_denied"
        );
        assert_eq!(data::get().unwrap(), Some((2, json!([1]))));
        log::info("hello");
        assert_eq!(mock::logs(), ["2:hello"]);
        mock::clear();
    }
}
