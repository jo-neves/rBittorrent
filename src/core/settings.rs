//! The user's choices for the whole app.

use super::store::Store;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

const THEME: &str = "theme";
const FOLDER: &str = "folder";

/// How the app looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    /// Follows the operating system's light or dark setting.
    System,
    Light,
    Dark,
    Grey,
}

impl Theme {
    pub const ALL: [Self; 4] = [Self::System, Self::Light, Self::Dark, Self::Grey];

    /// The theme's name in the database. Changing one forgets the user's choice.
    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Grey => "grey",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    /// Where new downloads go, unless the user picks another folder.
    pub folder: PathBuf,
}

impl Settings {
    /// What applies until the user chooses something else.
    pub fn initial() -> Self {
        Self {
            theme: Theme::System,
            folder: dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default(),
        }
    }

    /// Reads the saved settings. Ones that were never saved, or that this version doesn't know,
    /// keep their initial value.
    pub(super) fn load(store: &Store) -> Result<Self> {
        let initial = Self::initial();
        let theme = store.setting(THEME)?;
        Ok(Self {
            theme: Theme::ALL
                .into_iter()
                .find(|known| Some(known.key()) == theme.as_deref())
                .unwrap_or(initial.theme),
            folder: store.setting(FOLDER)?.map_or(initial.folder, PathBuf::from),
        })
    }

    /// Puts what differs from `old` in the app's log, except for the folder's name.
    pub(super) fn log_changes(&self, old: &Self) {
        if self.theme != old.theme {
            tracing::info!("Changed the theme to {}", self.theme.key());
        }
        if self.folder != old.folder {
            tracing::info!("Changed the download folder");
        }
    }

    pub(super) fn save(&self, store: &mut Store) -> Result<()> {
        store.save_settings(&[(THEME, self.theme.key()), (FOLDER, text(&self.folder)?)])
    }
}

/// Returns a folder as text, which is how the database and libtorrent keep it.
pub(super) fn text(folder: &Path) -> Result<&str> {
    folder.to_str().context(
        "We can't use this download folder, because its name isn't valid text. Choose another folder.",
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    #[test]
    fn says_what_is_wrong_with_a_folder_before_what_to_do() {
        let error = text(Path::new(OsStr::from_bytes(b"/\xff"))).unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "We can't use this download folder, because its name isn't valid text. Choose another folder."
        );
    }
}
