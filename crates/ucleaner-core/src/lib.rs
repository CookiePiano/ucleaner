//! Finds and removes files that Ubuntu no longer needs.
//!
//! Every path that can ever be removed is written down in this crate. The scan
//! and the cleaning share the same rules. The cleaning applies them again, so
//! files that came after the scan go too.

pub mod admin;
mod clean;
mod crash;
mod item;
mod journal;
mod places;
pub mod program;
mod recent;
mod scan;
mod snap;
mod sweep;
mod trash;

pub use clean::{Cleaned, clean};
pub use item::{Item, Retention};
pub use places::Places;
pub use scan::{ProgramCache, Scan, scan};
