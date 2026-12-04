use chrono::{DateTime, Utc};

#[derive(Clone, Debug)]
pub struct Note {
    pub id: i64,
    /// `None` for untitled notes.
    pub title: Option<String>,
    /// Markdown.
    pub detail: String,
    pub updated_at: DateTime<Utc>,
    /// Sorted by name.
    pub tags: Vec<Tag>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub id: i64,
    pub name: String,
}

/// Characters allowed in tag names: letters, digits and `-`, so no spaces or `_`.
pub fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-'
}
