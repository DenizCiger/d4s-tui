use crate::models::{BookshelfItem, Credentials, SavedAccount};
use crate::storage::{BootstrapData, build_bootstrap_data, save_credentials};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerEvent {
    BootstrapLoaded(BootstrapData),
    LoginFinished(Result<Credentials, String>),
    BookshelfLoaded(Result<Vec<BookshelfItem>, String>),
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BookshelfState {
    pub items: Vec<BookshelfItem>,
    pub selected: usize,
    pub search_open: bool,
    pub search_input: TextInputState,
    pub loading: bool,
    pub error: String,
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
                self.bookshelf.loading = true;
                self.bookshelf.error.clear();
                self.bookshelf.items.clear();
                self.bookshelf.selected = 0;
                self.bookshelf.search_open = false;
                self.bookshelf.search_input = TextInputState::default();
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
        if self.bookshelf.search_open {
            if is_global_quit_key(key) {
                return vec![AppCommand::Quit];
            }
            return self.handle_bookshelf_search_key(key);
        }

        if is_bookshelf_quit_key(key) {
            return vec![AppCommand::Quit];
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

    pub fn perform_logout(&mut self) {
        self.active_credentials = None;
        self.screen = Screen::Login;
        self.bookshelf = BookshelfState::default();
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

    #[test]
    fn bootstrap_autologs_when_complete_saved_credentials_exist() {
        let mut state = AppState::new();
        let commands = state.handle_worker_event(WorkerEvent::BootstrapLoaded(BootstrapData {
            saved_account: Some(SavedAccount {
                username: "reader".to_owned(),
            }),
            saved_password: Some("secret".to_owned()),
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
    }

    #[test]
    fn bootstrap_leaves_username_blank_when_only_account_exists() {
        let mut state = AppState::new();
        let commands = state.handle_worker_event(WorkerEvent::BootstrapLoaded(BootstrapData {
            saved_account: Some(SavedAccount {
                username: "reader".to_owned(),
            }),
            saved_password: None,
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
        state.handle_worker_event(WorkerEvent::LoginFinished(Ok(Credentials {
            username: "reader".to_owned(),
            password: "secret".to_owned(),
        })));

        assert_eq!(state.screen, Screen::Bookshelf);
        assert!(state.bookshelf.loading);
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
    fn logout_preserves_saved_account() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.saved_account = Some(SavedAccount {
            username: "reader".to_owned(),
        });
        state.saved_password = Some("secret".to_owned());
        state.bookshelf.items = vec![BookshelfItem {
            code: "1".to_owned(),
            title: "Book".to_owned(),
            ebook_url: "https://digi4school.at/ebook/1".to_owned(),
        }];

        state.perform_logout();

        assert_eq!(state.screen, Screen::Login);
        assert!(state.login.username.value.is_empty());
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
}
