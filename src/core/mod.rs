//! Everything the app does with torrents that isn't interface. No UI code belongs here.

pub mod crash;
mod downloads;
mod draft;
mod history;
mod labels;
mod log;
mod priority;
mod settings;
mod sorting;
mod store;
#[cfg(test)]
pub mod tests;

pub use downloads::{AddOptions, Downloads, News, Torrent};
pub use draft::{Draft, is_magnet_link};
pub use history::{SPEED_SECONDS, Speeds};
pub use labels::{Label, LabelKind, Labels};
pub use priority::Priority;
pub use settings::{Settings, Theme};
