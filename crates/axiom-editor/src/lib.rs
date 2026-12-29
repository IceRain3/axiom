//! AXIOM authoring host: native system plugins (window/UI, scene view,
//! project service, builder) and the host for sandboxed WASM editor tools.
#![forbid(unsafe_code)]

pub mod viewport;

#[cfg(feature = "desktop")]
pub mod audio;
#[cfg(feature = "desktop")]
pub mod authoring;
#[cfg(feature = "desktop")]
pub mod branding;
#[cfg(feature = "desktop")]
pub(crate) mod control;
#[cfg(feature = "desktop")]
pub(crate) mod file_drops;
#[cfg(feature = "desktop")]
pub(crate) mod gizmo;
#[cfg(feature = "desktop")]
pub(crate) mod guard;
#[cfg(feature = "desktop")]
pub mod i18n;
#[cfg(feature = "desktop")]
pub mod interface_objects;
#[cfg(feature = "desktop")]
pub(crate) mod nav_floors;
#[cfg(feature = "desktop")]
pub mod object_catalog;
#[cfg(feature = "desktop")]
pub(crate) mod object_select;
#[cfg(feature = "desktop")]
pub mod plugins;
#[cfg(feature = "desktop")]
pub mod preferences;
#[cfg(feature = "desktop")]
pub mod profiler;
#[cfg(feature = "desktop")]
pub mod project_commands;
#[cfg(feature = "desktop")]
pub mod shell;
#[cfg(feature = "desktop")]
pub mod system_agent;
#[cfg(feature = "desktop")]
pub mod system_builder;
#[cfg(feature = "desktop")]
pub mod system_scene;
#[cfg(feature = "desktop")]
pub mod system_ui;
#[cfg(feature = "desktop")]
pub(crate) mod uploads;
#[cfg(feature = "desktop")]
pub(crate) mod wasm_panels;
#[cfg(feature = "desktop")]
pub(crate) mod wasm_widgets;
