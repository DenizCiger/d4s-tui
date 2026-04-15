use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAccount {
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookshelfItem {
    pub code: String,
    pub title: String,
    pub ebook_url: String,
}

impl Credentials {
    pub fn saved_account(&self) -> SavedAccount {
        SavedAccount {
            username: self.username.clone(),
        }
    }
}
