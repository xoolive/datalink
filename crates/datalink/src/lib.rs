//! Internal decoded events and beta JSON output projection.
//!
//! [`DecodedEvent`] retains its existing protocol representation for library
//! users. CLI JSONL/Redis uses the flatter `wire` projection when enabled.

pub mod event;
/// Embedded ground-station records and public lookup helpers (no CLI required).
pub mod stations;
#[cfg(feature = "cli")]
pub mod wire;

pub use acars;
pub use event::*;
