//! The icons in the app.

use gpui_kit::{
    AssetSource, Result, SharedString,
    assets::{Assets, icon_assets},
};
use std::borrow::Cow;

icon_assets!(MoreIcons, [Trash]);

/// The library's default icons, and the few others that we use.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match MoreIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut icons = Assets.list(path)?;
        icons.extend(MoreIcons.list(path)?);
        Ok(icons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{assets::IconNamed, component::IconName};

    #[test]
    fn has_default_and_extra_icons() {
        for path in [
            gpui_kit::assets::IconName::Trash.path(),
            IconName::Plus.path(),
        ] {
            assert!(Icons.load(&path).unwrap().is_some(), "{path}");
        }
    }
}
