//! What Docker runs and keeps, through the user's own docker command, and so on whatever engine that talks to.
//!
//! What shows is read from what docker says to programs, never out of the words it has for people.

mod act;
mod container;
mod engine;
mod kept;
mod log;
mod paint;
mod project;
mod stream;
#[cfg(test)]
mod tests;

pub use act::{Act, Of, remove, take_down};
pub use container::{Container, Mount, Part, Place, Port, Source, State, containers};
pub use engine::{Endpoint, Events, Result, Starter, Trouble};
pub use kept::{Image, Kept, Volume, clear_cache, delete_images, delete_volumes, is_unnamed, kept, volumes_of};
pub use log::{Line, Log, MOST};
pub use paint::{Color, Ink};
pub use project::{Grouped, Project, grouped, line_of, up_in};
