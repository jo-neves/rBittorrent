//! Everything the app does with torrents that isn't interface. No UI code belongs here.

mod downloads;
mod draft;
mod history;
mod labels;
mod log;
mod priority;
pub mod report;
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
pub use report::{BadEnding, Report, Reporter};
pub use settings::{Settings, Theme};
