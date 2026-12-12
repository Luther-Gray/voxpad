//! voxpad-core — every piece of logic in voxpad that can be tested without
//! booting Bevy. See ROADMAP.md §2.1.
//!
//! Invariants that live here (and are unit-tested here):
//! - 32³ sparse chunks, drop-on-empty, seam-aware dirty marking.
//! - Stroke-based undo with per-cell deltas (no snapshots anywhere).
//! - DDA picking parameterised by a cell reader (pre-stroke visibility).
//! - Deterministic, byte-stable native projects (`.voxpad`).
//! - Deterministic stamp packs (`VXSP` v1), fail-closed validation.

pub mod chunk;
pub mod config;
pub mod grid;
pub mod history;
pub mod io_util;
pub mod light;
pub mod mesh;
pub mod pack;
pub mod palette;
pub mod picking;
pub mod project;
pub mod sculpt;
pub mod select;
pub mod shapes;
pub mod mirror;
