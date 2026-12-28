//! A project's tests: finding them in its files, running them with what the project uses for that, and reading what
//! became of each.

mod commands;
mod found;
mod places;
mod reports;

pub use commands::{Job, REPORT, jobs};
pub use found::{Test, all, at_line, find, may_be_in};
pub use reports::read;
