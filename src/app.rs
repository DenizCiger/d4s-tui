use crate::models::{BookshelfItem, Credentials, SavedAccount};
use crate::storage::{BootstrapData, build_bootstrap_data, save_credentials, save_download_dir};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Loading,
    Login,
    Bookshelf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppCommand {
    Bootstrap,
    Login(Credentials),
    LoginSaved,
    Logout,
    DownloadSelectedBook {
        credentials: Credentials,
        book: BookshelfItem,
        output_dir: PathBuf,
    },
    DownloadAllBooks {
        credentials: Credentials,
        books: Vec<BookshelfItem>,
        output_dir: PathBuf,
    },
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgressUpdate {
    pub completed: usize,
    pub total: usize,
    pub kind: DownloadProgressKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProgressKind {
    Pages,
    Items,
}

impl Default for DownloadProgressKind {
    fn default() -> Self {
        Self::Pages
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerEvent {
    BootstrapLoaded(BootstrapData),
    LoginFinished(Result<Credentials, String>),
    BookshelfLoaded(Result<Vec<BookshelfItem>, String>),
    DownloadProgress(DownloadProgressUpdate),
    DownloadFinished(Result<PathBuf, String>),
    BatchBookStarted {
        index: usize,
        total: usize,
        title: String,
    },
    BatchDownloadFinished(Result<BatchDownloadSummary, String>),
}

/// Result of a "download all" run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchDownloadSummary {
    pub downloaded: usize,
    pub skipped: usize,
    /// Title and error message of each book that failed.
    pub failed: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginField {
    Username,
    Password,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInputState {
    pub value: String,
    pub cursor: usize,
}

impl From<String> for TextInputState {
    fn from(value: String) -> Self {
        Self {
            cursor: value.len(),
            value,
        }
    }
}

impl TextInputState {
    pub fn handle_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.value.insert(self.cursor, ch);
                self.cursor += 1;
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.value.remove(self.cursor);
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.value.len() {
                    self.value.remove(self.cursor);
                }
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.value.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.value.len(),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginState {
    pub username: TextInputState,
    pub password: TextInputState,
    pub active_field: LoginField,
    pub loading: bool,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadStatusState {
    pub completed: usize,
    pub total: usize,
    pub kind: DownloadProgressKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BookshelfState {
    pub items: Vec<BookshelfItem>,
    pub selected: usize,
    pub search_open: bool,
    pub search_input: TextInputState,
    pub loading: bool,
    pub error: String,
    pub download_dir: String,
    pub download_dir_input: TextInputState,
    pub download_dir_editor_open: bool,
    pub download_in_progress: bool,
    pub active_download_title: String,
    pub download_status: Option<DownloadStatusState>,
    /// 1-based position of the current book and the book count of a "download all" run.
    pub batch_position: Option<(usize, usize)>,
    pub download_message: String,
    pub download_message_is_error: bool,
    pub help_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppState {
    pub screen: Screen,
    pub login: LoginState,
    pub bookshelf: BookshelfState,
    pub saved_account: Option<SavedAccount>,
    pub saved_password: Option<String>,
    pub active_credentials: Option<Credentials>,
    pub app_error: String,
    pub secure_storage_notice: String,
    /// Animation frame counter, advanced by the runtime's timer.
    pub tick: usize,
}

impl Default for LoginState {
    fn default() -> Self {
        Self {
            username: TextInputState::default(),
            password: TextInputState::default(),
            active_field: LoginField::Username,
            loading: false,
            error: String::new(),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            screen: Screen::Loading,
            login: LoginState::default(),
            bookshelf: BookshelfState::default(),
            saved_account: None,
            saved_password: None,
            active_credentials: None,
            app_error: String::new(),
            secure_storage_notice: String::new(),
            tick: 0,
        }
    }
}

impl AppState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initial_commands(&mut self) -> Vec<AppCommand> {
        vec![AppCommand::Bootstrap]
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match self.screen {
            Screen::Loading => {
                if is_global_quit_key(key) {
                    vec![AppCommand::Quit]
                } else {
                    Vec::new()
                }
            }
            Screen::Login => self.handle_login_key(key),
            Screen::Bookshelf => self.handle_bookshelf_key(key),
        }
    }

    pub fn handle_worker_event(&mut self, event: WorkerEvent) -> Vec<AppCommand> {
        match event {
            WorkerEvent::BootstrapLoaded(payload) => self.handle_bootstrap_loaded(payload),
            WorkerEvent::LoginFinished(result) => self.handle_login_finished(result),
            WorkerEvent::BookshelfLoaded(result) => self.handle_bookshelf_loaded(result),
            WorkerEvent::DownloadProgress(progress) => self.handle_download_progress(progress),
            WorkerEvent::DownloadFinished(result) => self.handle_download_finished(result),
            WorkerEvent::BatchBookStarted {
                index,
                total,
                title,
            } => {
                self.bookshelf.download_in_progress = true;
                self.bookshelf.batch_position = Some((index + 1, total));
                self.bookshelf.active_download_title = title;
                self.bookshelf.download_status = Some(DownloadStatusState::default());
                Vec::new()
            }
            WorkerEvent::BatchDownloadFinished(result) => {
                self.handle_batch_download_finished(result)
            }
        }
    }

    pub fn saved_login_credentials(&self) -> Option<Credentials> {
        Some(Credentials {
            username: self.saved_account.as_ref()?.username.clone(),
            password: self.saved_password.clone()?,
        })
    }

    pub fn selected_book(&self) -> Option<&BookshelfItem> {
        self.filtered_bookshelf_items()
            .get(self.bookshelf.selected)
            .copied()
    }

    pub fn filtered_bookshelf_items(&self) -> Vec<&BookshelfItem> {
        let query = self.bookshelf.search_input.value.trim();
        if query.is_empty() {
            return self.bookshelf.items.iter().collect();
        }

        let query = query.to_ascii_lowercase();
        self.bookshelf
            .items
            .iter()
            .filter(|item| item.title.to_ascii_lowercase().contains(&query))
            .collect()
    }

    pub fn build_bootstrap() -> BootstrapData {
        build_bootstrap_data()
    }

    fn handle_bootstrap_loaded(&mut self, payload: BootstrapData) -> Vec<AppCommand> {
        self.saved_account = payload.saved_account;
        self.saved_password = payload.saved_password;
        self.secure_storage_notice = payload.secure_storage_notice;
        self.bookshelf.download_dir = payload.download_dir.display().to_string();
        self.bookshelf.download_dir_input =
            TextInputState::from(self.bookshelf.download_dir.clone());
        self.hydrate_login_form();

        if let Some(credentials) = self.saved_login_credentials() {
            self.login.loading = true;
            self.login.error.clear();
            self.screen = Screen::Login;
            return vec![AppCommand::Login(credentials)];
        }

        self.screen = Screen::Login;
        Vec::new()
    }

    fn handle_login_finished(&mut self, result: Result<Credentials, String>) -> Vec<AppCommand> {
        self.login.loading = false;
        match result {
            Ok(credentials) => {
                self.login.error.clear();
                self.app_error.clear();
                self.saved_account = Some(credentials.saved_account());
                self.saved_password = Some(credentials.password.clone());
                self.active_credentials = Some(credentials.clone());
                let download_dir = self.bookshelf.download_dir.clone();
                self.bookshelf = BookshelfState {
                    loading: true,
                    download_dir_input: TextInputState::from(download_dir.clone()),
                    download_dir,
                    ..BookshelfState::default()
                };
                self.screen = Screen::Bookshelf;
                if let Err(error) = save_credentials(&credentials) {
                    self.app_error =
                        format!("Login succeeded, but credentials could not be saved: {error}");
                }
            }
            Err(error) => {
                self.screen = Screen::Login;
                self.login.error = error;
                self.bookshelf.loading = false;
            }
        }
        Vec::new()
    }

    fn handle_bookshelf_loaded(
        &mut self,
        result: Result<Vec<BookshelfItem>, String>,
    ) -> Vec<AppCommand> {
        self.bookshelf.loading = false;
        match result {
            Ok(items) => {
                self.bookshelf.items = items;
                self.sync_bookshelf_selection();
                self.bookshelf.error.clear();
            }
            Err(error) => {
                self.bookshelf.items.clear();
                self.bookshelf.selected = 0;
                self.bookshelf.error = error;
            }
        }
        Vec::new()
    }

    fn handle_download_progress(&mut self, progress: DownloadProgressUpdate) -> Vec<AppCommand> {
        self.bookshelf.download_in_progress = true;
        self.bookshelf.download_status = Some(DownloadStatusState {
            completed: progress.completed,
            total: progress.total,
            kind: progress.kind,
        });
        Vec::new()
    }

    fn handle_download_finished(&mut self, result: Result<PathBuf, String>) -> Vec<AppCommand> {
        self.bookshelf.download_in_progress = false;
        self.bookshelf.download_status = None;

        match result {
            Ok(path) => {
                self.bookshelf.download_message = format!("Downloaded book to {}", path.display());
                self.bookshelf.download_message_is_error = false;
            }
            Err(error) => {
                self.bookshelf.download_message = error;
                self.bookshelf.download_message_is_error = true;
            }
        }

        Vec::new()
    }

    fn handle_batch_download_finished(
        &mut self,
        result: Result<BatchDownloadSummary, String>,
    ) -> Vec<AppCommand> {
        self.bookshelf.download_in_progress = false;
        self.bookshelf.download_status = None;
        let total = self
            .bookshelf
            .batch_position
            .take()
            .map_or(0, |(_, total)| total);

        match result {
            Ok(summary) => {
                let mut message = format!(
                    "Downloaded {} of {total} books to {}",
                    summary.downloaded, self.bookshelf.download_dir
                );
                if summary.skipped > 0 {
                    message.push_str(&format!(", {} already present", summary.skipped));
                }
                if !summary.failed.is_empty() {
                    let failed = summary
                        .failed
                        .iter()
                        .map(|(title, error)| format!("{title} ({error})"))
                        .collect::<Vec<_>>()
                        .join("; ");
                    message.push_str(&format!(", {} failed: {failed}", summary.failed.len()));
                }
                self.bookshelf.download_message = message;
                self.bookshelf.download_message_is_error = !summary.failed.is_empty();
            }
            Err(error) => {
                self.bookshelf.download_message = error;
                self.bookshelf.download_message_is_error = true;
            }
        }

        Vec::new()
    }

    fn handle_login_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if self.login.loading {
            if is_global_quit_key(key) {
                return vec![AppCommand::Quit];
            }
            return Vec::new();
        }

        if is_global_quit_key(key) {
            return vec![AppCommand::Quit];
        }

        if is_saved_login_key(key) {
            if let Some(credentials) = self.saved_login_credentials() {
                self.login.loading = true;
                self.login.error.clear();
                return vec![AppCommand::Login(credentials)];
            }
            return Vec::new();
        }

        match key.code {
            KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                self.login.active_field = match self.login.active_field {
                    LoginField::Username => LoginField::Password,
                    LoginField::Password => LoginField::Username,
                };
                Vec::new()
            }
            KeyCode::Enter => {
                if self.login.active_field == LoginField::Username {
                    self.login.active_field = LoginField::Password;
                    Vec::new()
                } else {
                    self.submit_login()
                }
            }
            _ => {
                self.current_login_input_mut().handle_key(key);
                Vec::new()
            }
        }
    }

    fn handle_bookshelf_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if self.bookshelf.download_dir_editor_open {
            if is_global_quit_key(key) {
                return vec![AppCommand::Quit];
            }
            return self.handle_download_dir_editor_key(key);
        }

        if self.bookshelf.search_open {
            if is_global_quit_key(key) {
                return vec![AppCommand::Quit];
            }
            return self.handle_bookshelf_search_key(key);
        }

        if self.bookshelf.help_open {
            if is_global_quit_key(key) {
                return vec![AppCommand::Quit];
            }
            if matches!(
                key.code,
                KeyCode::Char('?' | 'q') | KeyCode::Esc | KeyCode::Enter
            ) {
                self.bookshelf.help_open = false;
            }
            return Vec::new();
        }

        if key.code == KeyCode::Char('?') {
            self.bookshelf.help_open = true;
            return Vec::new();
        }

        if is_bookshelf_quit_key(key) {
            return vec![AppCommand::Quit];
        }

        if self.bookshelf.download_in_progress {
            return Vec::new();
        }

        if is_bookshelf_logout_key(key) {
            self.perform_logout();
            return Vec::new();
        }

        if key.code == KeyCode::Char('/') {
            self.bookshelf.search_open = true;
            self.bookshelf.search_input.cursor = self.bookshelf.search_input.value.len();
            return Vec::new();
        }

        if key.code == KeyCode::Char('o') {
            self.bookshelf.download_dir_editor_open = true;
            self.bookshelf.download_dir_input =
                TextInputState::from(self.bookshelf.download_dir.clone());
            return Vec::new();
        }

        if key.code == KeyCode::Char('d') {
            return self.start_selected_book_download();
        }

        if key.code == KeyCode::Char('a') {
            return self.start_download_all();
        }

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.bookshelf.selected = self.bookshelf.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let max = self.filtered_bookshelf_items().len().saturating_sub(1);
                self.bookshelf.selected = (self.bookshelf.selected + 1).min(max);
            }
            KeyCode::Home => self.bookshelf.selected = 0,
            KeyCode::End => {
                self.bookshelf.selected = self.filtered_bookshelf_items().len().saturating_sub(1);
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_bookshelf_search_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc => {
                self.bookshelf.search_open = false;
                self.bookshelf.search_input = TextInputState::default();
                self.bookshelf.selected = 0;
            }
            KeyCode::Enter => {
                self.bookshelf.search_open = false;
                self.sync_bookshelf_selection();
            }
            _ => {
                let previous_query = self.bookshelf.search_input.value.clone();
                self.bookshelf.search_input.handle_key(key);
                if self.bookshelf.search_input.value != previous_query {
                    self.bookshelf.selected = 0;
                }
            }
        }
        Vec::new()
    }

    fn handle_download_dir_editor_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc => {
                self.bookshelf.download_dir_editor_open = false;
                self.bookshelf.download_dir_input =
                    TextInputState::from(self.bookshelf.download_dir.clone());
            }
            KeyCode::Enter => {
                let candidate = self.bookshelf.download_dir_input.value.trim();
                if candidate.is_empty() {
                    self.bookshelf.download_message = "Download folder is required.".to_owned();
                    self.bookshelf.download_message_is_error = true;
                    return Vec::new();
                }

                match save_download_dir(Path::new(candidate)) {
                    Ok(()) => {
                        self.bookshelf.download_dir = candidate.to_owned();
                        self.bookshelf.download_dir_input =
                            TextInputState::from(self.bookshelf.download_dir.clone());
                        self.bookshelf.download_dir_editor_open = false;
                        self.bookshelf.download_message =
                            format!("Download folder saved: {}", self.bookshelf.download_dir);
                        self.bookshelf.download_message_is_error = false;
                    }
                    Err(error) => {
                        self.bookshelf.download_message =
                            format!("Could not save download folder: {error}");
                        self.bookshelf.download_message_is_error = true;
                    }
                }
            }
            _ => self.bookshelf.download_dir_input.handle_key(key),
        }
        Vec::new()
    }

    fn current_login_input_mut(&mut self) -> &mut TextInputState {
        match self.login.active_field {
            LoginField::Username => &mut self.login.username,
            LoginField::Password => &mut self.login.password,
        }
    }

    fn hydrate_login_form(&mut self) {
        self.login.username = TextInputState::default();
        self.login.password = TextInputState::default();
        self.login.active_field = LoginField::Username;
    }

    fn sync_bookshelf_selection(&mut self) {
        let filtered_len = self.filtered_bookshelf_items().len();
        if filtered_len == 0 {
            self.bookshelf.selected = 0;
        } else {
            self.bookshelf.selected = self.bookshelf.selected.min(filtered_len - 1);
        }
    }

    fn submit_login(&mut self) -> Vec<AppCommand> {
        let credentials = Credentials {
            username: self.login.username.value.trim().to_owned(),
            password: self.login.password.value.clone(),
        };

        if credentials.username.is_empty() || credentials.password.is_empty() {
            self.login.error = "Username and password are required.".to_owned();
            return Vec::new();
        }

        self.login.loading = true;
        self.login.error.clear();
        vec![AppCommand::Login(credentials)]
    }

    fn start_selected_book_download(&mut self) -> Vec<AppCommand> {
        let Some(credentials) = self.active_credentials.clone() else {
            self.bookshelf.download_message = "Log in before downloading books.".to_owned();
            self.bookshelf.download_message_is_error = true;
            return Vec::new();
        };

        let Some(book) = self.selected_book().cloned() else {
            self.bookshelf.download_message = "Select a book before downloading.".to_owned();
            self.bookshelf.download_message_is_error = true;
            return Vec::new();
        };

        let output_dir = self.bookshelf.download_dir.trim();
        if output_dir.is_empty() {
            self.bookshelf.download_message = "Download folder is required.".to_owned();
            self.bookshelf.download_message_is_error = true;
            return Vec::new();
        }

        self.bookshelf.download_in_progress = true;
        self.bookshelf.active_download_title = book.title.clone();
        self.bookshelf.download_status = Some(DownloadStatusState::default());
        self.bookshelf.download_message = format!("Starting download for {}", book.title);
        self.bookshelf.download_message_is_error = false;

        vec![AppCommand::DownloadSelectedBook {
            credentials,
            book,
            output_dir: PathBuf::from(output_dir),
        }]
    }

    /// Downloads every book in the current list (respecting an active search filter).
    fn start_download_all(&mut self) -> Vec<AppCommand> {
        let Some(credentials) = self.active_credentials.clone() else {
            self.bookshelf.download_message = "Log in before downloading books.".to_owned();
            self.bookshelf.download_message_is_error = true;
            return Vec::new();
        };

        let books: Vec<BookshelfItem> = self
            .filtered_bookshelf_items()
            .into_iter()
            .cloned()
            .collect();
        if books.is_empty() {
            self.bookshelf.download_message = "There are no books to download.".to_owned();
            self.bookshelf.download_message_is_error = true;
            return Vec::new();
        }

        let output_dir = self.bookshelf.download_dir.trim();
        if output_dir.is_empty() {
            self.bookshelf.download_message = "Download folder is required.".to_owned();
            self.bookshelf.download_message_is_error = true;
            return Vec::new();
        }

        self.bookshelf.download_in_progress = true;
        self.bookshelf.active_download_title = books[0].title.clone();
        self.bookshelf.batch_position = Some((1, books.len()));
        self.bookshelf.download_status = Some(DownloadStatusState::default());
        self.bookshelf.download_message = format!("Starting download of {} books", books.len());
        self.bookshelf.download_message_is_error = false;

        vec![AppCommand::DownloadAllBooks {
            credentials,
            books,
            output_dir: PathBuf::from(output_dir),
        }]
    }

    pub fn perform_logout(&mut self) {
        let download_dir = self.bookshelf.download_dir.clone();
        self.active_credentials = None;
        self.screen = Screen::Login;
        self.bookshelf = BookshelfState {
            download_dir_input: TextInputState::from(download_dir.clone()),
            download_dir,
            ..BookshelfState::default()
        };
        self.login.loading = false;
        self.login.error.clear();
        self.login.password = TextInputState::default();
        self.login.active_field = LoginField::Username;
        self.hydrate_login_form();
    }
}

fn is_saved_login_key(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::ALT)
}

fn is_bookshelf_logout_key(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('l') && key.modifiers == KeyModifiers::NONE
}

fn is_global_quit_key(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('q') && key.modifiers.contains(KeyModifiers::ALT)
}

fn is_bookshelf_quit_key(key: KeyEvent) -> bool {
    (key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::NONE)
        || is_global_quit_key(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn key_with_modifiers(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn bootstrap_autologs_when_complete_saved_credentials_exist() {
        let mut state = AppState::new();
        let commands = state.handle_worker_event(WorkerEvent::BootstrapLoaded(BootstrapData {
            saved_account: Some(SavedAccount {
                username: "reader".to_owned(),
            }),
            saved_password: Some("secret".to_owned()),
            download_dir: PathBuf::from("Downloads"),
            secure_storage_notice: String::new(),
        }));

        assert_eq!(
            commands,
            vec![AppCommand::Login(Credentials {
                username: "reader".to_owned(),
                password: "secret".to_owned(),
            })]
        );
        assert!(state.login.loading);
        assert_eq!(state.bookshelf.download_dir, "Downloads");
    }

    #[test]
    fn bootstrap_leaves_username_blank_when_only_account_exists() {
        let mut state = AppState::new();
        let commands = state.handle_worker_event(WorkerEvent::BootstrapLoaded(BootstrapData {
            saved_account: Some(SavedAccount {
                username: "reader".to_owned(),
            }),
            saved_password: None,
            download_dir: PathBuf::from("Downloads"),
            secure_storage_notice: String::new(),
        }));

        assert!(commands.is_empty());
        assert_eq!(state.screen, Screen::Login);
        assert!(state.login.username.value.is_empty());
    }

    #[test]
    fn login_success_moves_to_bookshelf_loading() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        state.bookshelf.download_dir = "Downloads".to_owned();
        state.handle_worker_event(WorkerEvent::LoginFinished(Ok(Credentials {
            username: "reader".to_owned(),
            password: "secret".to_owned(),
        })));

        assert_eq!(state.screen, Screen::Bookshelf);
        assert!(state.bookshelf.loading);
        assert_eq!(state.bookshelf.download_dir, "Downloads");
        assert_eq!(
            state.saved_account,
            Some(SavedAccount {
                username: "reader".to_owned()
            })
        );
    }

    #[test]
    fn login_failure_stays_on_login_screen() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        state.handle_worker_event(WorkerEvent::LoginFinished(
            Err("bad credentials".to_owned()),
        ));
        assert_eq!(state.screen, Screen::Login);
        assert_eq!(state.login.error, "bad credentials");
    }

    #[test]
    fn logout_preserves_saved_account_and_download_dir() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.saved_account = Some(SavedAccount {
            username: "reader".to_owned(),
        });
        state.saved_password = Some("secret".to_owned());
        state.bookshelf.download_dir = "Books".to_owned();
        state.bookshelf.items = vec![BookshelfItem {
            code: "1".to_owned(),
            title: "Book".to_owned(),
            ebook_url: "https://digi4school.at/ebook/1".to_owned(),
        }];

        state.perform_logout();

        assert_eq!(state.screen, Screen::Login);
        assert!(state.login.username.value.is_empty());
        assert_eq!(state.bookshelf.download_dir, "Books");
        assert_eq!(state.saved_password.as_deref(), Some("secret"));
    }

    #[test]
    fn submit_requires_both_fields() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        let commands = state.handle_key(key(KeyCode::Enter));
        assert!(commands.is_empty());
        assert_eq!(state.login.active_field, LoginField::Password);

        let commands = state.handle_key(key(KeyCode::Enter));
        assert!(commands.is_empty());
        assert_eq!(state.login.error, "Username and password are required.");
    }

    #[test]
    fn alt_s_uses_saved_login() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        state.saved_account = Some(SavedAccount {
            username: "reader".to_owned(),
        });
        state.saved_password = Some("secret".to_owned());

        let commands = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::ALT));

        assert_eq!(
            commands,
            vec![AppCommand::Login(Credentials {
                username: "reader".to_owned(),
                password: "secret".to_owned()
            })]
        );
    }

    #[test]
    fn bookshelf_selection_moves_with_arrow_keys() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![
            BookshelfItem {
                code: "1".to_owned(),
                title: "A".to_owned(),
                ebook_url: "https://digi4school.at/ebook/1".to_owned(),
            },
            BookshelfItem {
                code: "2".to_owned(),
                title: "B".to_owned(),
                ebook_url: "https://digi4school.at/ebook/2".to_owned(),
            },
        ];
        state.handle_key(key(KeyCode::Down));
        assert_eq!(state.bookshelf.selected, 1);
        state.handle_key(key(KeyCode::Up));
        assert_eq!(state.bookshelf.selected, 0);
    }

    #[test]
    fn bookshelf_search_opens_with_slash() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;

        let commands = state.handle_key(key(KeyCode::Char('/')));

        assert!(commands.is_empty());
        assert!(state.bookshelf.search_open);
        assert!(state.bookshelf.search_input.value.is_empty());
    }

    #[test]
    fn bookshelf_search_typing_does_not_trigger_bookshelf_controls() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![BookshelfItem {
            code: "1".to_owned(),
            title: "Book".to_owned(),
            ebook_url: "https://digi4school.at/ebook/1".to_owned(),
        }];
        state.bookshelf.search_open = true;

        let quit_commands = state.handle_key(key(KeyCode::Char('q')));
        let logout_commands = state.handle_key(key(KeyCode::Char('l')));

        assert!(quit_commands.is_empty());
        assert!(logout_commands.is_empty());
        assert_eq!(state.screen, Screen::Bookshelf);
        assert_eq!(state.bookshelf.search_input.value, "ql");
    }

    #[test]
    fn bookshelf_search_navigation_keys_do_not_move_selection() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![
            BookshelfItem {
                code: "1".to_owned(),
                title: "Alpha".to_owned(),
                ebook_url: "https://digi4school.at/ebook/1".to_owned(),
            },
            BookshelfItem {
                code: "2".to_owned(),
                title: "Beta".to_owned(),
                ebook_url: "https://digi4school.at/ebook/2".to_owned(),
            },
        ];
        state.bookshelf.selected = 1;
        state.bookshelf.search_open = true;
        state.bookshelf.search_input = TextInputState::from("be".to_owned());

        state.handle_key(key(KeyCode::Up));
        state.handle_key(key(KeyCode::Down));
        state.handle_key(key(KeyCode::Home));
        state.handle_key(key(KeyCode::End));

        assert_eq!(state.bookshelf.selected, 1);
        assert_eq!(state.bookshelf.search_input.cursor, 2);
    }

    #[test]
    fn bookshelf_search_enter_closes_and_preserves_filter() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![
            BookshelfItem {
                code: "1".to_owned(),
                title: "Math".to_owned(),
                ebook_url: "https://digi4school.at/ebook/1".to_owned(),
            },
            BookshelfItem {
                code: "2".to_owned(),
                title: "Rust Reader".to_owned(),
                ebook_url: "https://digi4school.at/ebook/2".to_owned(),
            },
        ];
        state.bookshelf.search_open = true;

        state.handle_key(key(KeyCode::Char('r')));
        state.handle_key(key(KeyCode::Enter));

        assert!(!state.bookshelf.search_open);
        assert_eq!(state.bookshelf.search_input.value, "r");
        assert_eq!(state.filtered_bookshelf_items().len(), 1);
        assert_eq!(
            state.selected_book().map(|book| book.title.as_str()),
            Some("Rust Reader")
        );
    }

    #[test]
    fn bookshelf_search_escape_closes_and_clears_filter() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![BookshelfItem {
            code: "1".to_owned(),
            title: "Rust Reader".to_owned(),
            ebook_url: "https://digi4school.at/ebook/1".to_owned(),
        }];
        state.bookshelf.search_open = true;
        state.bookshelf.search_input = TextInputState::from("rust".to_owned());

        state.handle_key(key(KeyCode::Esc));

        assert!(!state.bookshelf.search_open);
        assert!(state.bookshelf.search_input.value.is_empty());
        assert_eq!(state.filtered_bookshelf_items().len(), 1);
    }

    #[test]
    fn bookshelf_search_resets_selection_to_first_filtered_match() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![
            BookshelfItem {
                code: "1".to_owned(),
                title: "Math".to_owned(),
                ebook_url: "https://digi4school.at/ebook/1".to_owned(),
            },
            BookshelfItem {
                code: "2".to_owned(),
                title: "Rust Reader".to_owned(),
                ebook_url: "https://digi4school.at/ebook/2".to_owned(),
            },
        ];
        state.bookshelf.selected = 1;
        state.bookshelf.search_open = true;

        state.handle_key(key(KeyCode::Char('r')));

        assert_eq!(state.bookshelf.selected, 0);
        assert_eq!(state.filtered_bookshelf_items().len(), 1);
        assert_eq!(
            state.selected_book().map(|book| book.title.as_str()),
            Some("Rust Reader")
        );
    }

    #[test]
    fn alt_shortcuts_do_not_edit_input_text() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        state.login.username.value = "abc".to_owned();
        state.login.username.cursor = 3;

        let commands = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::ALT));

        assert_eq!(state.login.username.value, "abc");
        assert!(commands.is_empty());
    }

    #[test]
    fn download_folder_editor_opens_with_current_path() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir = "Books".to_owned();

        let commands = state.handle_key(key(KeyCode::Char('o')));

        assert!(commands.is_empty());
        assert!(state.bookshelf.download_dir_editor_open);
        assert_eq!(state.bookshelf.download_dir_input.value, "Books");
    }

    #[test]
    fn download_folder_editor_escape_cancels_changes() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir = "Books".to_owned();
        state.bookshelf.download_dir_editor_open = true;
        state.bookshelf.download_dir_input = TextInputState::from("Other".to_owned());

        state.handle_key(key(KeyCode::Esc));

        assert!(!state.bookshelf.download_dir_editor_open);
        assert_eq!(state.bookshelf.download_dir, "Books");
    }

    #[test]
    fn download_folder_editor_enter_saves_changes() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir = std::env::temp_dir()
            .join("old-download-dir")
            .display()
            .to_string();
        state.bookshelf.download_dir_editor_open = true;
        state.bookshelf.download_dir_input = TextInputState::from(
            std::env::temp_dir()
                .join("new-download-dir")
                .display()
                .to_string(),
        );

        state.handle_key(key(KeyCode::Enter));

        assert!(!state.bookshelf.download_dir_editor_open);
        assert!(state.bookshelf.download_dir.contains("new-download-dir"));
        assert!(!state.bookshelf.download_message_is_error);
    }

    #[test]
    fn download_command_starts_for_selected_book() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.active_credentials = Some(Credentials {
            username: "reader".to_owned(),
            password: "secret".to_owned(),
        });
        state.bookshelf.download_dir = "Books".to_owned();
        state.bookshelf.items = vec![BookshelfItem {
            code: "42".to_owned(),
            title: "Rust Reader".to_owned(),
            ebook_url: "https://digi4school.at/ebook/42".to_owned(),
        }];

        let commands = state.handle_key(key(KeyCode::Char('d')));

        assert_eq!(
            commands,
            vec![AppCommand::DownloadSelectedBook {
                credentials: Credentials {
                    username: "reader".to_owned(),
                    password: "secret".to_owned(),
                },
                book: BookshelfItem {
                    code: "42".to_owned(),
                    title: "Rust Reader".to_owned(),
                    ebook_url: "https://digi4school.at/ebook/42".to_owned(),
                },
                output_dir: PathBuf::from("Books"),
            }]
        );
        assert!(state.bookshelf.download_in_progress);
    }

    #[test]
    fn download_progress_and_finish_update_state() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_in_progress = true;

        state.handle_worker_event(WorkerEvent::DownloadProgress(DownloadProgressUpdate {
            completed: 7,
            total: 84,
            kind: DownloadProgressKind::Pages,
        }));

        assert_eq!(
            state.bookshelf.download_status,
            Some(DownloadStatusState {
                completed: 7,
                total: 84,
                kind: DownloadProgressKind::Pages,
            })
        );

        state.handle_worker_event(WorkerEvent::DownloadFinished(Ok(PathBuf::from(
            "Books/Rust Reader.pdf",
        ))));

        assert!(!state.bookshelf.download_in_progress);
        assert!(state.bookshelf.download_status.is_none());
        assert!(state.bookshelf.download_message.contains("Rust Reader.pdf"));
    }

    #[test]
    fn item_download_progress_and_folder_finish_update_state() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_in_progress = true;

        state.handle_worker_event(WorkerEvent::DownloadProgress(DownloadProgressUpdate {
            completed: 2,
            total: 5,
            kind: DownloadProgressKind::Items,
        }));

        assert_eq!(
            state.bookshelf.download_status,
            Some(DownloadStatusState {
                completed: 2,
                total: 5,
                kind: DownloadProgressKind::Items,
            })
        );

        state.handle_worker_event(WorkerEvent::DownloadFinished(Ok(PathBuf::from(
            "Books/Best Shots",
        ))));

        assert!(!state.bookshelf.download_in_progress);
        assert!(state.bookshelf.download_status.is_none());
        assert!(state.bookshelf.download_message.contains("Best Shots"));
    }

    #[test]
    fn repeated_download_key_is_ignored_while_busy() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_in_progress = true;
        state.active_credentials = Some(Credentials {
            username: "reader".to_owned(),
            password: "secret".to_owned(),
        });
        state.bookshelf.download_dir = "Books".to_owned();
        state.bookshelf.items = vec![BookshelfItem {
            code: "42".to_owned(),
            title: "Rust Reader".to_owned(),
            ebook_url: "https://digi4school.at/ebook/42".to_owned(),
        }];

        let commands = state.handle_key(key(KeyCode::Char('d')));

        assert!(commands.is_empty());
        assert!(state.bookshelf.download_in_progress);
    }

    #[test]
    fn download_editor_allows_global_quit() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir_editor_open = true;

        let commands = state.handle_key(key_with_modifiers(KeyCode::Char('q'), KeyModifiers::ALT));

        assert_eq!(commands, vec![AppCommand::Quit]);
    }

    fn book(code: &str, title: &str) -> BookshelfItem {
        BookshelfItem {
            code: code.to_owned(),
            title: title.to_owned(),
            ebook_url: format!("https://digi4school.at/ebook/{code}"),
        }
    }

    #[test]
    fn download_all_key_downloads_filtered_books() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.active_credentials = Some(Credentials {
            username: "reader".to_owned(),
            password: "secret".to_owned(),
        });
        state.bookshelf.download_dir = "Books".to_owned();
        state.bookshelf.items = vec![
            book("1", "Rust Reader"),
            book("2", "Math 5"),
            book("3", "Rust Advanced"),
        ];
        state.bookshelf.search_input = TextInputState::from("rust".to_owned());

        let commands = state.handle_key(key(KeyCode::Char('a')));

        assert_eq!(
            commands,
            vec![AppCommand::DownloadAllBooks {
                credentials: Credentials {
                    username: "reader".to_owned(),
                    password: "secret".to_owned(),
                },
                books: vec![book("1", "Rust Reader"), book("3", "Rust Advanced")],
                output_dir: PathBuf::from("Books"),
            }]
        );
        assert!(state.bookshelf.download_in_progress);
        assert_eq!(state.bookshelf.batch_position, Some((1, 2)));
    }

    #[test]
    fn download_all_without_books_reports_error() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.active_credentials = Some(Credentials {
            username: "reader".to_owned(),
            password: "secret".to_owned(),
        });
        state.bookshelf.download_dir = "Books".to_owned();

        let commands = state.handle_key(key(KeyCode::Char('a')));

        assert!(commands.is_empty());
        assert!(!state.bookshelf.download_in_progress);
        assert!(state.bookshelf.download_message_is_error);
    }

    #[test]
    fn batch_events_update_state_and_summarize() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir = "Books".to_owned();

        state.handle_worker_event(WorkerEvent::BatchBookStarted {
            index: 1,
            total: 3,
            title: "Math 5".to_owned(),
        });
        assert!(state.bookshelf.download_in_progress);
        assert_eq!(state.bookshelf.batch_position, Some((2, 3)));
        assert_eq!(state.bookshelf.active_download_title, "Math 5");

        state.handle_worker_event(WorkerEvent::BatchDownloadFinished(Ok(
            BatchDownloadSummary {
                downloaded: 1,
                skipped: 1,
                failed: vec![("Math 5".to_owned(), "Timed out".to_owned())],
            },
        )));

        assert!(!state.bookshelf.download_in_progress);
        assert!(state.bookshelf.batch_position.is_none());
        assert!(state.bookshelf.download_message_is_error);
        let message = &state.bookshelf.download_message;
        assert!(message.contains("Downloaded 1 of 3 books"), "{message}");
        assert!(message.contains("1 already present"), "{message}");
        assert!(message.contains("Math 5 (Timed out)"), "{message}");
    }

    #[test]
    fn question_mark_toggles_help_and_blocks_other_keys() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![book("1", "Rust Reader"), book("2", "Math 5")];

        state.handle_key(key(KeyCode::Char('?')));
        assert!(state.bookshelf.help_open);

        assert!(state.handle_key(key(KeyCode::Char('j'))).is_empty());
        assert_eq!(state.bookshelf.selected, 0);

        assert!(state.handle_key(key(KeyCode::Char('q'))).is_empty());
        assert!(!state.bookshelf.help_open);
    }

    #[test]
    fn help_opens_while_downloading() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_in_progress = true;

        state.handle_key(key(KeyCode::Char('?')));

        assert!(state.bookshelf.help_open);
    }
}
