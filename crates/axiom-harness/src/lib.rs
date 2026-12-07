//! Model-independent agent control plane. The engine does not depend on this crate.
#![forbid(unsafe_code)]

mod policy;
mod session;

#[cfg(feature = "http")]
pub mod http;

pub use policy::{Check, Config};
pub use session::{Context, Decision, Event, Model, Observation, Report, Session, Status};
