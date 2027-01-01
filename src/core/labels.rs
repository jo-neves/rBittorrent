//! Categories and tags, which the user sorts torrents with.

/// Categories and tags work the same, except that a torrent has at most one category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LabelKind {
    Category,
    Tag,
}

impl LabelKind {
    /// What messages call it.
    pub fn noun(self) -> &'static str {
        match self {
            Self::Category => "category",
            Self::Tag => "tag",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub id: i64,
    pub name: String,
}

/// All categories and tags, each sorted by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Labels {
    pub categories: Vec<Label>,
    pub tags: Vec<Label>,
}

impl Labels {
    /// Returns all categories or all tags.
    pub fn of(&self, kind: LabelKind) -> &[Label] {
        match kind {
            LabelKind::Category => &self.categories,
            LabelKind::Tag => &self.tags,
        }
    }

    /// Finds a label's name. It is missing for a moment after the label was deleted.
    pub fn name(&self, kind: LabelKind, id: i64) -> Option<&str> {
        self.of(kind)
            .iter()
            .find(|label| label.id == id)
            .map(|label| label.name.as_str())
    }
}
