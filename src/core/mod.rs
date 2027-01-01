//! Everything the app does with torrents that isn't interface. No UI code belongs here.

mod downloads;
mod store;
#[cfg(test)]
mod tests;

pub use downloads::Downloads;
