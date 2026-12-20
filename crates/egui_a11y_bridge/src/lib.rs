//! # egui_a11y_bridge
//!
//! egui builds an [AccessKit](https://accesskit.dev) tree of every widget (role, name, value, state, bounds),
//! but eframe's web backend does not hand it to the browser yet. This crate keeps the latest tree and lets
//! tests and AI agents **find widgets by role and name and press them**, instead of guessing pixel coordinates
//! on the canvas.
//!
//! - [`Bridge`]: an egui plugin. Works on any backend (native tests too).
//! - [`Snapshot`] / [`Query`]: the tree as plain data, and how to pick a node.
//! - [`Command`]: click, focus, type, key, scroll into view. Sent as AccessKit action requests and
//!   egui input events, so egui runs its normal code paths (`clicked()` becomes true).
//! - `web::expose` (wasm32 only): publishes the bridge as `window.__egui_a11y` (any name you choose).
//!
//! Turn it on only when needed (e.g. behind a `?a11y=1` URL flag): building the tree costs a little every frame.

mod bridge;
mod command;
mod snapshot;
#[cfg(target_arch = "wasm32")]
pub mod web;

pub use bridge::{Bridge, MAX_PENDING_STEPS};
pub use command::{Command, MAX_TEXT_CHARS, Step, action_of, plan};
pub use snapshot::{FindError, NodeInfo, Query, Snapshot};
