//! A game that breaks down with a panic ends alone: the editor goes on with
//! the scene as it is.
use axiom_core::{Error, Result};
use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Once;

thread_local! {
    /// Where the last panic of this thread was.
    static PLACE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Do a part of the game's work. A panic in it is an error that says what it
/// was and where; the work is over in the middle, so whatever it had in hands
/// is to be thrown away.
pub fn guarded<T>(work: impl FnOnce() -> T) -> Result<T> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let place = info.location();
            let place = place.map(|at| format!("{}:{}", at.file(), at.line()));
            // Not when the thread is on its way out.
            let _ = PLACE.try_with(|own| *own.borrow_mut() = place);
            before(info);
        }));
    });
    catch_unwind(AssertUnwindSafe(work)).map_err(|panic| {
        let said = panic.downcast_ref::<String>().map(String::as_str);
        let said = said.or(panic.downcast_ref::<&str>().copied());
        let place = PLACE.with(|own| own.borrow_mut().take());
        Error(format!(
            "{} ({})",
            said.unwrap_or("?"),
            place.as_deref().unwrap_or("?")
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::guarded;

    #[test]
    fn a_panic_is_an_error_with_its_place() {
        assert_eq!(guarded(|| 5).unwrap(), 5);
        let error = guarded(|| panic!("number {}", 7)).unwrap_err().0;
        assert!(
            error.starts_with("number 7 (") && error.contains("guard.rs:"),
            "{error}"
        );
        let empty: Vec<u32> = Vec::new();
        let error = guarded(|| empty[3]).unwrap_err().0;
        assert!(error.contains("out of bounds"), "{error}");
    }
}
