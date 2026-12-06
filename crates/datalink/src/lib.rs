//! Internal decoded events and beta JSON output projection.
//!
//! [`DecodedEvent`] retains its existing protocol representation for library
//! users. CLI JSONL/Redis uses the flatter `wire` projection when enabled.

pub mod event;
/// Airframes.io normalisation and aircraft summaries, without I/O.
pub mod normalize;
#[cfg(feature = "receiver")]
pub mod receiver;
/// Embedded ground-station records and public lookup helpers (no CLI required).
pub mod stations;
pub mod wire;

pub use acars;
pub use event::*;
