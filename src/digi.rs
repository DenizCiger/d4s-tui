use crate::models::{BookshelfItem, Credentials};
use crate::storage::config_dir;
use async_trait::async_trait;
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::error::CdpError;
use futures::StreamExt;
use serde::Deserialize;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::time::{Instant, sleep, timeout};

const LOGIN_URL: &str = "https://digi4school.at/login";
const BOOKS_URL: &str = "https://digi4school.at/br/xhr/v2/synch";
const HIDDEN_BOOK_CODE: &str = "25s0e8amk54x";
const HIDDEN_BOOK_URL: &str = "https://digi4school.at/ebook/25s0e8amk54x";
static BROWSER_PROFILE_NONCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum DigiError {
    #[error("No Chrome or Chromium installation was found. Install one and try again.")]
    BrowserNotFound,
    #[error("Failed to launch browser: {0}")]
    BrowserLaunch(String),
    #[error("Failed to automate Digi4School: {0}")]
    BrowserAutomation(String),
    #[error("Login failed: {0}")]
    LoginFailed(String),
    #[error("Failed to read bookshelf: {0}")]
    BookshelfFailed(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[async_trait]
pub trait DigiClient: Send + Sync {
    async fn login_and_fetch_bookshelf(
        &self,
        credentials: &Credentials,
    ) -> Result<Vec<BookshelfItem>, DigiError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct BrowserDigiClient;

#[derive(Debug, Deserialize)]
struct BooksResponse {
    #[serde(default)]
    books: Vec<RawBook>,
}

#[derive(Debug, Deserialize)]
struct RawBook {
    #[serde(deserialize_with = "deserialize_book_code")]
    code: String,
    title: String,
}

#[derive(Debug, Deserialize)]
struct LoginStateSnapshot {
    pathname: String,
    alert: String,
}

#[derive(Debug, Deserialize)]
struct LoginDebugSnapshot {
    href: String,
    title: String,
    body_text: String,
    app_root_html: String,
    ion_inputs: usize,
    primary_buttons: usize,
    hydrated: bool,
}

#[async_trait]
impl DigiClient for BrowserDigiClient {
    async fn login_and_fetch_bookshelf(
        &self,
        credentials: &Credentials,
    ) -> Result<Vec<BookshelfItem>, DigiError> {
        self.drive_login_and_fetch(credentials).await
    }
}

pub async fn fetch_bookshelf(credentials: &Credentials) -> Result<Vec<BookshelfItem>, DigiError> {
    fetch_bookshelf_with(&BrowserDigiClient, credentials).await
}

pub async fn fetch_bookshelf_with<T: DigiClient + ?Sized>(
    client: &T,
    credentials: &Credentials,
) -> Result<Vec<BookshelfItem>, DigiError> {
    client
        .login_and_fetch_bookshelf(credentials)
        .await
        .map(normalize_bookshelf_items)
}

fn normalize_bookshelf_items(items: Vec<BookshelfItem>) -> Vec<BookshelfItem> {
    items
        .into_iter()
        .filter(|item| !is_hidden_bookshelf_entry(item))
        .collect()
}

fn is_hidden_bookshelf_entry(item: &BookshelfItem) -> bool {
    item.code == HIDDEN_BOOK_CODE || item.ebook_url == HIDDEN_BOOK_URL
}

impl BrowserDigiClient {
    async fn launch_browser() -> Result<(Browser, chromiumoxide::Handler), DigiError> {
        let candidates = browser_candidates();
        if candidates.is_empty() {
            return Err(DigiError::BrowserNotFound);
        }

        let mut last_error = None;
        for executable in candidates {
            let profile_dir = launch_profile_dir(&executable);
            std::fs::create_dir_all(&profile_dir).map_err(|error| {
                DigiError::BrowserLaunch(format!(
                    "Failed to prepare browser profile at {}: {error}",
                    profile_dir.display()
                ))
            })?;
            write_debug_log(&format!(
                "Attempting browser launch with {} using profile {}",
                executable.display(),
                profile_dir.display()
            ));
            let config = BrowserConfig::builder()
                .chrome_executable(&executable)
                .new_headless_mode()
                .user_data_dir(&profile_dir)
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .launch_timeout(Duration::from_secs(20))
                .request_timeout(Duration::from_secs(20))
                .build()
                .map_err(|_| DigiError::BrowserNotFound)?;

            match Browser::launch(config).await {
                Ok(browser) => return Ok(browser),
                Err(error) => {
                    let message = error.to_string();
                    write_debug_log(&format!(
                        "Browser launch failed for {}: {}",
                        executable.display(),
                        message
                    ));
                    last_error = Some(message);
                }
            }
        }

        Err(DigiError::BrowserLaunch(last_error.unwrap_or_else(|| {
            "Unknown browser launch failure".to_owned()
        })))
    }

    async fn drive_login_and_fetch(
        &self,
        credentials: &Credentials,
    ) -> Result<Vec<BookshelfItem>, DigiError> {
        let (mut browser, mut handler) = Self::launch_browser().await?;
        let handler_task = tokio::spawn(async move { while handler.next().await.is_some() {} });

        let result = async {
            let page = browser
                .new_page(LOGIN_URL)
                .await
                .map_err(Self::automation_error)?;

            Self::fill_login_form(&page, credentials).await?;
            write_debug_log("Submitted login form, waiting for login result");
            Self::await_login_result(&page).await?;
            write_debug_log("Login succeeded, opening bookshelf endpoint");

            let books_page = browser
                .new_page(BOOKS_URL)
                .await
                .map_err(Self::automation_error)?;

            let body_text: String = books_page
                .evaluate(
                    "() => document.body && document.body.innerText ? document.body.innerText : ''",
                )
                .await
                .map_err(Self::automation_error)?
                .into_value()
                .map_err(|error| DigiError::BookshelfFailed(error.to_string()))?;

            write_debug_log(&format!(
                "Fetched bookshelf payload with {} bytes",
                body_text.len()
            ));
            let data: BooksResponse = serde_json::from_str(&body_text)?;
            Ok(data
                .books
                .into_iter()
                .map(|book| BookshelfItem {
                    code: book.code.clone(),
                    title: book.title,
                    ebook_url: format!("https://digi4school.at/ebook/{}", book.code),
                })
                .collect())
        }
        .await;

        if timeout(Duration::from_secs(3), browser.close())
            .await
            .is_err()
        {
            write_debug_log("Timed out while closing browser; continuing shutdown");
        }
        handler_task.abort();
        result
    }

    async fn fill_login_form(
        page: &chromiumoxide::Page,
        credentials: &Credentials,
    ) -> Result<(), DigiError> {
        write_debug_log("Opening Digi4School login page");
        Self::wait_for_login_form(page).await?;

        let username_selector = Self::find_first_selector(page, &["#ion-input-0", "ion-input"])
            .await?
            .ok_or_else(|| {
                DigiError::BrowserAutomation(
                    "Could not find Digi4School username field.".to_owned(),
                )
            })?;
        let password_selector = Self::find_first_selector(
            page,
            &[
                "#ion-input-1",
                "ion-input[type='password']",
                "ion-input.password",
            ],
        )
        .await?
        .or_else(|| Some("ion-input:nth-of-type(2)".to_owned()))
        .ok_or_else(|| {
            DigiError::BrowserAutomation("Could not find Digi4School password field.".to_owned())
        })?;
        let submit_selector = Self::find_first_selector(
            page,
            &["ion-button[color='primary']", "button[type='submit']"],
        )
        .await?
        .ok_or_else(|| {
            DigiError::BrowserAutomation("Could not find Digi4School login button.".to_owned())
        })?;

        write_debug_log(&format!(
            "Using selectors username={username_selector} password={password_selector} submit={submit_selector}"
        ));

        page.find_element(&username_selector)
            .await
            .map_err(Self::automation_error)?
            .click()
            .await
            .map_err(Self::automation_error)?
            .type_str(&credentials.username)
            .await
            .map_err(Self::automation_error)?;

        page.find_element(&password_selector)
            .await
            .map_err(Self::automation_error)?
            .click()
            .await
            .map_err(Self::automation_error)?
            .type_str(&credentials.password)
            .await
            .map_err(Self::automation_error)?;

        page.find_element(&submit_selector)
            .await
            .map_err(Self::automation_error)?
            .click()
            .await
            .map_err(Self::automation_error)?;

        Ok(())
    }

    async fn wait_for_login_form(page: &chromiumoxide::Page) -> Result<(), DigiError> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            let snapshot: LoginDebugSnapshot = page
                .evaluate(
                    r#"() => {
                        return {
                            href: window.location.href,
                            title: document.title,
                            body_text: (document.body?.innerText ?? '').slice(0, 500),
                            app_root_html: (document.querySelector('app-root')?.innerHTML ?? '').slice(0, 500),
                            ion_inputs: document.querySelectorAll('ion-input').length,
                            primary_buttons: document.querySelectorAll('ion-button[color="primary"], button[type="submit"]').length,
                            hydrated: document.documentElement.classList.contains('hydrated'),
                        };
                    }"#,
                )
                .await
                .map_err(Self::automation_error)?
                .into_value()
                .map_err(|error| DigiError::BrowserAutomation(error.to_string()))?;
            if snapshot.ion_inputs >= 2 && snapshot.primary_buttons >= 1 {
                write_debug_log(&format!(
                    "Login form ready: hydrated={} href={} title={}",
                    snapshot.hydrated, snapshot.href, snapshot.title
                ));
                return Ok(());
            }
            if started.elapsed().as_secs() % 2 == 0 {
                write_debug_log(&format!(
                    "Waiting for login form: hydrated={} ion_inputs={} buttons={} href={} body={:?} app_root={:?}",
                    snapshot.hydrated,
                    snapshot.ion_inputs,
                    snapshot.primary_buttons,
                    snapshot.href,
                    snapshot.body_text,
                    snapshot.app_root_html
                ));
            }
            sleep(Duration::from_millis(200)).await;
        }

        if let Ok(debug_snapshot) = page
            .evaluate(
                r#"() => ({
                    href: window.location.href,
                    title: document.title,
                    body_text: (document.body?.innerText ?? '').slice(0, 1000),
                    app_root_html: (document.querySelector('app-root')?.innerHTML ?? '').slice(0, 1000),
                    ion_inputs: document.querySelectorAll('ion-input').length,
                    primary_buttons: document.querySelectorAll('ion-button[color="primary"], button[type="submit"]').length,
                    hydrated: document.documentElement.classList.contains('hydrated'),
                })"#,
            )
            .await
        {
            if let Ok(snapshot) = debug_snapshot.into_value::<LoginDebugSnapshot>() {
                write_debug_log(&format!(
                    "Timeout snapshot: hydrated={} ion_inputs={} buttons={} href={} title={} body={:?} app_root={:?}",
                    snapshot.hydrated,
                    snapshot.ion_inputs,
                    snapshot.primary_buttons,
                    snapshot.href,
                    snapshot.title,
                    snapshot.body_text,
                    snapshot.app_root_html
                ));
            }
        }

        Err(DigiError::BrowserAutomation(
            "Timed out waiting for the Digi4School login form to hydrate.".to_owned(),
        ))
    }

    async fn find_first_selector(
        page: &chromiumoxide::Page,
        selectors: &[&str],
    ) -> Result<Option<String>, DigiError> {
        for selector in selectors {
            if page.find_element(*selector).await.is_ok() {
                return Ok(Some((*selector).to_owned()));
            }
        }
        Ok(None)
    }

    async fn await_login_result(page: &chromiumoxide::Page) -> Result<(), DigiError> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            let state: LoginStateSnapshot = page
                .evaluate(
                    "() => ({
                        pathname: window.location.pathname,
                        alert: document.querySelector('ion-alert')?.textContent ?? '',
                    })",
                )
                .await
                .map_err(Self::automation_error)?
                .into_value()
                .map_err(|error| DigiError::BrowserAutomation(error.to_string()))?;

            if !state.alert.trim().is_empty() {
                return Err(DigiError::LoginFailed(
                    state.alert.split_whitespace().collect::<Vec<_>>().join(" "),
                ));
            }

            if state.pathname != "/login" {
                return Ok(());
            }

            sleep(Duration::from_millis(250)).await;
        }

        Err(DigiError::LoginFailed(
            "Timed out waiting for Digi4School login to complete.".to_owned(),
        ))
    }

    fn automation_error(error: CdpError) -> DigiError {
        write_debug_log(&format!("Automation error: {error}"));
        DigiError::BrowserAutomation(error.to_string())
    }
}

fn browser_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(path) = std::env::var_os("D4S_BROWSER") {
        let path = PathBuf::from(path);
        if path.exists() {
            candidates.push(path);
        }
    }

    if cfg!(windows) {
        candidates.extend(
            [
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
                r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe",
            ]
            .into_iter()
            .map(PathBuf::from)
            .filter(|path| path.exists()),
        );
    }

    candidates
}

fn launch_profile_dir(executable: &Path) -> PathBuf {
    let browser_name = executable
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("browser");
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let nonce = BROWSER_PROFILE_NONCE.fetch_add(1, Ordering::Relaxed);

    std::env::temp_dir().join(format!(
        "d4s-browser-profile-{browser_name}-{}-{timestamp}-{nonce}",
        std::process::id()
    ))
}

fn deserialize_book_code<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum BookCode {
        String(String),
        Number(u64),
    }

    match BookCode::deserialize(deserializer)? {
        BookCode::String(value) => Ok(value),
        BookCode::Number(value) => Ok(value.to_string()),
    }
}

fn write_debug_log(message: &str) {
    let Ok(dir) = config_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("digi-debug.log");
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = writeln!(file, "{message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeClient {
        books: Vec<BookshelfItem>,
    }

    #[async_trait]
    impl DigiClient for FakeClient {
        async fn login_and_fetch_bookshelf(
            &self,
            _credentials: &Credentials,
        ) -> Result<Vec<BookshelfItem>, DigiError> {
            Ok(self.books.clone())
        }
    }

    #[tokio::test]
    async fn service_trait_allows_fake_client() {
        let books = vec![BookshelfItem {
            code: "42".to_owned(),
            title: "Rust Reader".to_owned(),
            ebook_url: "https://digi4school.at/ebook/42".to_owned(),
        }];
        let result = fetch_bookshelf_with(
            &FakeClient {
                books: books.clone(),
            },
            &Credentials {
                username: "reader".to_owned(),
                password: "secret".to_owned(),
            },
        )
        .await
        .unwrap();
        assert_eq!(result, books);
    }

    #[tokio::test]
    async fn fetch_bookshelf_filters_hidden_entry() {
        let result = fetch_bookshelf_with(
            &FakeClient {
                books: vec![
                    BookshelfItem {
                        code: HIDDEN_BOOK_CODE.to_owned(),
                        title: "Hidden".to_owned(),
                        ebook_url: HIDDEN_BOOK_URL.to_owned(),
                    },
                    BookshelfItem {
                        code: "42".to_owned(),
                        title: "Rust Reader".to_owned(),
                        ebook_url: "https://digi4school.at/ebook/42".to_owned(),
                    },
                ],
            },
            &Credentials {
                username: "reader".to_owned(),
                password: "secret".to_owned(),
            },
        )
        .await
        .unwrap();

        assert_eq!(
            result,
            vec![BookshelfItem {
                code: "42".to_owned(),
                title: "Rust Reader".to_owned(),
                ebook_url: "https://digi4school.at/ebook/42".to_owned(),
            }]
        );
    }

    #[test]
    fn launch_profile_dir_is_unique_per_attempt() {
        let first = launch_profile_dir(Path::new(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ));
        let second = launch_profile_dir(Path::new(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ));

        assert_ne!(first, second);
        assert!(
            first
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains("chrome"))
        );
    }
}
