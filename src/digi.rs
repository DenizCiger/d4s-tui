use crate::models::{BookshelfItem, Credentials};
use crate::storage::config_dir;
use async_trait::async_trait;
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::browser_protocol::page::PrintToPdfParams;
use chromiumoxide::error::CdpError;
use futures::StreamExt;
use lopdf::{Document, Object, ObjectId, dictionary};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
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
static DOWNLOAD_NONCE: AtomicU64 = AtomicU64::new(0);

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
    #[error("Download failed: {0}")]
    DownloadFailed(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookDownloadProgress {
    pub completed: usize,
    pub total: usize,
    pub kind: DownloadProgressKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProgressKind {
    Pages,
    Items,
}

/// What happened to one book of a "download all" run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchBookOutcome {
    Downloaded(PathBuf),
    /// The book's PDF already existed in the output folder.
    Skipped(PathBuf),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchBookResult {
    pub title: String,
    pub outcome: BatchBookOutcome,
}

/// Longest time a single book of a "download all" run may take.
const BATCH_BOOK_TIMEOUT: Duration = Duration::from_secs(600);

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

#[derive(Debug, Deserialize)]
struct BookPageSnapshot {
    href: String,
    has_load_page: bool,
    has_archive_script: bool,
    first_page_url: String,
    page_count: usize,
    width_hint: String,
    height_hint: String,
    page_labels: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ArchiveSnapshot {
    folders: Vec<ArchiveFolderSnapshot>,
    entries: Vec<ArchiveEntrySnapshot>,
}

#[derive(Debug, Deserialize)]
struct ArchiveFolderSnapshot {
    id: Option<i64>,
    title: String,
}

#[derive(Debug, Deserialize)]
struct ArchiveEntrySnapshot {
    url: String,
    title: String,
    folder_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ArchiveItem {
    Document {
        title: String,
        url: String,
    },
    BookRef {
        title: String,
        url: String,
    },
    Folder {
        title: String,
        items: Vec<ArchiveItem>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArchiveProgress {
    completed: usize,
    total: usize,
}

#[derive(Debug, Deserialize)]
struct RenderSizeSnapshot {
    width: f64,
    height: f64,
}

struct AuthenticatedBrowser {
    browser: Browser,
    handler_task: tokio::task::JoinHandle<()>,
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

pub async fn download_selected_book<F>(
    credentials: &Credentials,
    book: &BookshelfItem,
    output_dir: &Path,
    on_progress: F,
) -> Result<PathBuf, DigiError>
where
    F: Fn(BookDownloadProgress) + Send + Sync,
{
    BrowserDigiClient
        .download_book(credentials, book, output_dir, on_progress)
        .await
}

/// Downloads every book in `books` with a single login. A failing book does not stop
/// the run; only a failed login or browser launch returns an error.
/// `on_book_started(index, total, book)` is called before each book.
pub async fn download_books<S, F>(
    credentials: &Credentials,
    books: &[BookshelfItem],
    output_dir: &Path,
    on_book_started: S,
    on_progress: F,
) -> Result<Vec<BatchBookResult>, DigiError>
where
    S: Fn(usize, usize, &BookshelfItem) + Send + Sync,
    F: Fn(BookDownloadProgress) + Send + Sync,
{
    BrowserDigiClient
        .download_books(credentials, books, output_dir, on_book_started, on_progress)
        .await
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
        let session = AuthenticatedBrowser::open(credentials).await?;

        let result = async {
            let books_page = session
                .browser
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

        session.shutdown().await;
        result
    }

    async fn download_book<F>(
        &self,
        credentials: &Credentials,
        book: &BookshelfItem,
        output_dir: &Path,
        on_progress: F,
    ) -> Result<PathBuf, DigiError>
    where
        F: Fn(BookDownloadProgress) + Send + Sync,
    {
        let session = AuthenticatedBrowser::open(credentials).await?;
        let result = self
            .download_book_with_session(&session.browser, book, output_dir, on_progress)
            .await;
        session.shutdown().await;
        result
    }

    async fn download_books<S, F>(
        &self,
        credentials: &Credentials,
        books: &[BookshelfItem],
        output_dir: &Path,
        on_book_started: S,
        on_progress: F,
    ) -> Result<Vec<BatchBookResult>, DigiError>
    where
        S: Fn(usize, usize, &BookshelfItem) + Send + Sync,
        F: Fn(BookDownloadProgress) + Send + Sync,
    {
        let session = AuthenticatedBrowser::open(credentials).await?;
        let mut results = Vec::with_capacity(books.len());

        for (index, book) in books.iter().enumerate() {
            on_book_started(index, books.len(), book);

            let existing = output_dir.join(sanitized_book_filename(&book.title, &book.code));
            let outcome = if existing.is_file() {
                write_debug_log(&format!("Skipping existing {}", existing.display()));
                BatchBookOutcome::Skipped(existing)
            } else {
                let download = self.download_book_with_session(
                    &session.browser,
                    book,
                    output_dir,
                    &on_progress,
                );
                match timeout(BATCH_BOOK_TIMEOUT, download).await {
                    Ok(Ok(path)) => BatchBookOutcome::Downloaded(path),
                    Ok(Err(error)) => BatchBookOutcome::Failed(error.to_string()),
                    Err(_) => BatchBookOutcome::Failed("Timed out".to_owned()),
                }
            };

            results.push(BatchBookResult {
                title: book.title.clone(),
                outcome,
            });
        }

        session.shutdown().await;
        Ok(results)
    }

    async fn download_book_with_session<F>(
        &self,
        browser: &Browser,
        book: &BookshelfItem,
        output_dir: &Path,
        on_progress: F,
    ) -> Result<PathBuf, DigiError>
    where
        F: Fn(BookDownloadProgress) + Send + Sync,
    {
        std::fs::create_dir_all(output_dir).map_err(|error| {
            DigiError::DownloadFailed(format!(
                "Could not create download directory {}: {error}",
                output_dir.display()
            ))
        })?;

        let book_page = browser
            .new_page("about:blank")
            .await
            .map_err(Self::automation_error)?;
        let ebook_url_with_page = format!("{}?page=1", book.ebook_url);
        book_page
            .goto(ebook_url_with_page.as_str())
            .await
            .map_err(Self::automation_error)?;

        // Wait for page content to render (similar to puppeteer's networkidle2)
        let started = Instant::now();
        let landing: BookPageSnapshot = loop {
            let snapshot: BookPageSnapshot = book_page
                .evaluate(
                    r#"() => ({
                        href: window.location.href,
                        has_load_page: document.querySelector('#loadPage') !== null,
                        has_archive_script: Array.from(document.querySelectorAll('script')).some((script) => script.src.includes('/ce.js')),
                        first_page_url: document.querySelector('#pg1 > object')?.data ?? '',
                        page_count: document.querySelectorAll('#thumbnailPanel a.thumbnail').length,
                        width_hint: document.querySelector('#pg1 > object')?.width ?? '',
                        height_hint: document.querySelector('#pg1 > object')?.height ?? '',
                        page_labels: Array.from(document.querySelectorAll('#thumbnailPanel a.thumbnail')).map(el => el.querySelector('.thumbnailPage')?.textContent?.trim() ?? ''),
                    })"#,
                )
                .await
                .map_err(Self::automation_error)?
                .into_value()
                .map_err(|error| DigiError::DownloadFailed(error.to_string()))?;

            let ebook_ready = !snapshot.first_page_url.trim().is_empty()
                && snapshot.page_count > 0
                && snapshot.page_labels.len() == snapshot.page_count;
            if ebook_ready || snapshot.has_archive_script {
                break snapshot;
            }

            if started.elapsed() > Duration::from_secs(30) {
                break snapshot;
            }

            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let _ = book_page.close().await;

        ensure_supported_book_page(&landing)?;
        if landing.has_archive_script && !landing.has_load_page {
            return self
                .download_archive_with_session(
                    browser,
                    book,
                    &landing.href,
                    output_dir,
                    on_progress,
                )
                .await;
        }

        self.download_digi_book_pdf(
            browser,
            &book.title,
            &book.code,
            &landing,
            output_dir,
            |completed, total| {
                on_progress(BookDownloadProgress {
                    completed,
                    total,
                    kind: DownloadProgressKind::Pages,
                });
            },
        )
        .await
    }

    async fn download_digi_book_pdf<F>(
        &self,
        browser: &Browser,
        title: &str,
        code: &str,
        landing: &BookPageSnapshot,
        output_dir: &Path,
        on_page_progress: F,
    ) -> Result<PathBuf, DigiError>
    where
        F: Fn(usize, usize) + Send + Sync,
    {
        if landing.first_page_url.trim().is_empty() {
            return Err(DigiError::DownloadFailed(
                "Could not determine the first rendered page URL.".to_owned(),
            ));
        }
        if landing.page_count == 0 {
            return Err(DigiError::DownloadFailed(
                "Could not determine how many pages this book contains.".to_owned(),
            ));
        }

        let temp_dir = download_temp_dir(output_dir, title);
        std::fs::create_dir_all(&temp_dir).map_err(|error| {
            DigiError::DownloadFailed(format!(
                "Could not create temporary download directory {}: {error}",
                temp_dir.display()
            ))
        })?;

        let final_path = output_dir.join(sanitized_book_filename(title, code));
        let base_url = base_url_for_render_page(&landing.href);
        let width_hint = parse_dimension_hint(&landing.width_hint);
        let height_hint = parse_dimension_hint(&landing.height_hint);

        let download_result = async {
            let mut page_paths = Vec::with_capacity(landing.page_count);

            for page_number in 1..=landing.page_count {
                let page_url = derive_page_url(&base_url, &landing.first_page_url, page_number)?;
                let page = browser
                    .new_page("about:blank")
                    .await
                    .map_err(Self::automation_error)?;
                page.goto(page_url.as_str())
                    .await
                    .map_err(Self::automation_error)?;

                let render_size = extract_render_size(&page, width_hint, height_hint).await?;
                let pdf_path = temp_dir.join(format!("{page_number}.pdf"));
                page.save_pdf(build_pdf_params(render_size), &pdf_path)
                    .await
                    .map_err(Self::automation_error)?;
                let _ = page.close().await;
                page_paths.push(pdf_path);

                on_page_progress(page_number, landing.page_count);
            }

            merge_pdf_files(&page_paths, &landing.page_labels, &final_path)?;
            Ok(final_path)
        }
        .await;

        let _ = std::fs::remove_dir_all(&temp_dir);
        download_result
    }

    async fn download_archive_with_session<F>(
        &self,
        browser: &Browser,
        book: &BookshelfItem,
        archive_url: &str,
        output_dir: &Path,
        on_progress: F,
    ) -> Result<PathBuf, DigiError>
    where
        F: Fn(BookDownloadProgress) + Send + Sync,
    {
        let archive_dir = output_dir.join(sanitized_path_segment(&book.title, &book.code));
        std::fs::create_dir_all(&archive_dir).map_err(|error| {
            DigiError::DownloadFailed(format!(
                "Could not create archive download directory {}: {error}",
                archive_dir.display()
            ))
        })?;

        let items = scrape_archive_items(browser, archive_url).await?;
        let mut progress = ArchiveProgress {
            completed: 0,
            total: count_archive_download_items(&items),
        };
        on_progress(BookDownloadProgress {
            completed: 0,
            total: progress.total,
            kind: DownloadProgressKind::Items,
        });

        for item in &items {
            self.download_archive_item(
                browser,
                item,
                &archive_dir,
                archive_url,
                &mut progress,
                &on_progress,
            )
            .await?;
        }

        Ok(archive_dir)
    }

    async fn download_archive_item<F>(
        &self,
        browser: &Browser,
        item: &ArchiveItem,
        output_dir: &Path,
        archive_url: &str,
        progress: &mut ArchiveProgress,
        on_progress: &F,
    ) -> Result<(), DigiError>
    where
        F: Fn(BookDownloadProgress) + Send + Sync,
    {
        match item {
            ArchiveItem::Document { title, url } => {
                download_document_with_cookies(browser, archive_url, url, &output_dir.join(title))
                    .await?;
                progress.completed += 1;
                on_progress(BookDownloadProgress {
                    completed: progress.completed,
                    total: progress.total,
                    kind: DownloadProgressKind::Items,
                });
            }
            ArchiveItem::BookRef { title, url } => {
                self.download_nested_book_ref(
                    browser,
                    title,
                    url,
                    output_dir,
                    progress,
                    on_progress,
                )
                .await?;
            }
            ArchiveItem::Folder { title, items } => {
                let folder_dir = output_dir.join(title);
                std::fs::create_dir_all(&folder_dir).map_err(|error| {
                    DigiError::DownloadFailed(format!(
                        "Could not create archive folder {}: {error}",
                        folder_dir.display()
                    ))
                })?;
                for child in items {
                    Box::pin(self.download_archive_item(
                        browser,
                        child,
                        &folder_dir,
                        archive_url,
                        progress,
                        on_progress,
                    ))
                    .await?;
                }
            }
        }
        Ok(())
    }

    async fn download_nested_book_ref<F>(
        &self,
        browser: &Browser,
        title: &str,
        url: &str,
        output_dir: &Path,
        progress: &mut ArchiveProgress,
        on_progress: &F,
    ) -> Result<(), DigiError>
    where
        F: Fn(BookDownloadProgress) + Send + Sync,
    {
        let page = browser
            .new_page("about:blank")
            .await
            .map_err(Self::automation_error)?;
        page.goto(url).await.map_err(Self::automation_error)?;
        let landing = wait_for_book_page_snapshot(&page).await?;
        let _ = page.close().await;

        ensure_supported_book_page(&landing)?;
        if landing.has_archive_script && !landing.has_load_page {
            let items = scrape_archive_items(browser, &landing.href).await?;
            for item in &items {
                Box::pin(self.download_archive_item(
                    browser,
                    item,
                    output_dir,
                    &landing.href,
                    progress,
                    on_progress,
                ))
                .await?;
            }
        } else {
            self.download_digi_book_pdf(
                browser,
                title,
                title,
                &landing,
                output_dir,
                |_page, _total| {},
            )
            .await?;
            progress.completed += 1;
            on_progress(BookDownloadProgress {
                completed: progress.completed,
                total: progress.total,
                kind: DownloadProgressKind::Items,
            });
        }
        Ok(())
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

impl AuthenticatedBrowser {
    async fn open(credentials: &Credentials) -> Result<Self, DigiError> {
        let (mut browser, mut handler) = BrowserDigiClient::launch_browser().await?;
        let handler_task = tokio::spawn(async move { while handler.next().await.is_some() {} });

        let login_result = async {
            let page = browser
                .new_page(LOGIN_URL)
                .await
                .map_err(BrowserDigiClient::automation_error)?;

            BrowserDigiClient::fill_login_form(&page, credentials).await?;
            write_debug_log("Submitted login form, waiting for login result");
            BrowserDigiClient::await_login_result(&page).await?;
            write_debug_log("Login succeeded.");

            Ok::<(), DigiError>(())
        }
        .await;

        if let Err(error) = login_result {
            let _ = timeout(Duration::from_secs(3), browser.close()).await;
            handler_task.abort();
            return Err(error);
        }

        Ok(Self {
            browser,
            handler_task,
        })
    }

    async fn shutdown(mut self) {
        if timeout(Duration::from_secs(3), self.browser.close())
            .await
            .is_err()
        {
            write_debug_log("Timed out while closing browser; continuing shutdown");
        }
        self.handler_task.abort();
    }
}

/// Executable names of Chromium-based browsers, looked up on `PATH` like `which`.
const BROWSER_NAMES: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "chrome",
    "brave",
    "brave-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
    "msedge",
    "vivaldi",
    "opera",
];

/// Returns the first executable named `name` in a `PATH` directory, like `which`.
fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let file_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(&file_name))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub fn browser_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(path) = std::env::var_os("D4S_BROWSER") {
        let path = PathBuf::from(path);
        if path.exists() {
            candidates.push(path);
        } else if let Some(found) = path.to_str().and_then(find_in_path) {
            candidates.push(found);
        }
    }

    for name in BROWSER_NAMES {
        if let Some(path) = find_in_path(name)
            && !candidates.contains(&path)
        {
            candidates.push(path);
        }
    }

    if cfg!(target_os = "macos") {
        candidates.extend(
            [
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
                "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            ]
            .into_iter()
            .map(PathBuf::from)
            .filter(|path| path.exists()),
        );
    }

    if cfg!(windows) {
        // Install roots come from the environment so other drives and per-user
        // installs (%LOCALAPPDATA%) are found too.
        let roots = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from);
        for root in roots {
            for relative in [
                r"Google\Chrome\Application\chrome.exe",
                r"Chromium\Application\chrome.exe",
                r"Microsoft\Edge\Application\msedge.exe",
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
            ] {
                let path = root.join(relative);
                if path.is_file() && !candidates.contains(&path) {
                    candidates.push(path);
                }
            }
        }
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

fn ensure_supported_book_page(snapshot: &BookPageSnapshot) -> Result<(), DigiError> {
    if snapshot.href.contains("scook.at") {
        return Err(DigiError::DownloadFailed(
            "This book redirects to Scook and is not supported in the TUI downloader yet."
                .to_owned(),
        ));
    }
    if snapshot.href.contains("bibox2.westermann.de") {
        return Err(DigiError::DownloadFailed(
            "This book redirects to BiBox and is not supported in the TUI downloader yet."
                .to_owned(),
        ));
    }
    if snapshot.href.contains("portal.oebv.at") {
        return Err(DigiError::DownloadFailed(
            "This book redirects to OeBV and is not supported in the TUI downloader yet."
                .to_owned(),
        ));
    }
    if !snapshot.has_load_page && !snapshot.has_archive_script {
        return Err(DigiError::DownloadFailed(
            "This Digi4School book format is not supported in the TUI downloader yet.".to_owned(),
        ));
    }
    Ok(())
}

async fn wait_for_book_page_snapshot(
    page: &chromiumoxide::Page,
) -> Result<BookPageSnapshot, DigiError> {
    let started = Instant::now();
    loop {
        let snapshot: BookPageSnapshot = page
            .evaluate(
                r#"() => ({
                    href: window.location.href,
                    has_load_page: document.querySelector('#loadPage') !== null,
                    has_archive_script: Array.from(document.querySelectorAll('script')).some((script) => script.src.includes('/ce.js')),
                    first_page_url: document.querySelector('#pg1 > object')?.data ?? '',
                    page_count: document.querySelectorAll('#thumbnailPanel a.thumbnail').length,
                    width_hint: document.querySelector('#pg1 > object')?.width ?? '',
                    height_hint: document.querySelector('#pg1 > object')?.height ?? '',
                    page_labels: Array.from(document.querySelectorAll('#thumbnailPanel a.thumbnail')).map(el => el.querySelector('.thumbnailPage')?.textContent?.trim() ?? ''),
                })"#,
            )
            .await
            .map_err(BrowserDigiClient::automation_error)?
            .into_value()
            .map_err(|error| DigiError::DownloadFailed(error.to_string()))?;

        let ebook_ready = !snapshot.first_page_url.trim().is_empty()
            && snapshot.page_count > 0
            && snapshot.page_labels.len() == snapshot.page_count;
        if ebook_ready || snapshot.has_archive_script {
            return Ok(snapshot);
        }

        if started.elapsed() > Duration::from_secs(30) {
            return Ok(snapshot);
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn scrape_archive_items(
    browser: &Browser,
    archive_url: &str,
) -> Result<Vec<ArchiveItem>, DigiError> {
    let page = browser
        .new_page("about:blank")
        .await
        .map_err(BrowserDigiClient::automation_error)?;
    page.goto(archive_url)
        .await
        .map_err(BrowserDigiClient::automation_error)?;

    let started = Instant::now();
    let snapshot: ArchiveSnapshot = loop {
        let snapshot: ArchiveSnapshot = page
            .evaluate(
                r#"() => {
                    const parseId = (value) => {
                        const parsed = Number.parseInt(value ?? '', 10);
                        return Number.isFinite(parsed) ? parsed : null;
                    };
                    const clean = (value) => (value ?? '').replace(/\s+/g, ' ').trim();
                    const titleFor = (a) => clean(
                        a.querySelector('h1')?.innerText ||
                        a.querySelector('h2')?.innerText ||
                        a.querySelector('.title')?.innerText ||
                        a.querySelector('.name')?.innerText ||
                        a.getAttribute('title') ||
                        a.getAttribute('aria-label') ||
                        a.innerText ||
                        a.textContent
                    );
                    return {
                        folders: Array.from(document.querySelectorAll('#content > a.directory')).map((a) => ({
                            id: parseId(a.id),
                            title: titleFor(a),
                        })),
                        entries: Array.from(document.querySelectorAll('#content > a:not(.directory)')).map((a) => {
                            const folderClass = Array.from(a.classList).find((name) => name !== 'sub' && Number.isFinite(Number.parseInt(name, 10)));
                            return {
                                url: a.href,
                                title: titleFor(a),
                                folder_id: a.classList.contains('sub') ? parseId(folderClass) : null,
                            };
                        }),
                    };
                }"#,
            )
            .await
            .map_err(BrowserDigiClient::automation_error)?
            .into_value()
            .map_err(|error| DigiError::DownloadFailed(error.to_string()))?;
        if !snapshot.folders.is_empty()
            || !snapshot.entries.is_empty()
            || started.elapsed() > Duration::from_secs(30)
        {
            break snapshot;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let _ = page.close().await;

    build_archive_items(snapshot)
}

fn build_archive_items(snapshot: ArchiveSnapshot) -> Result<Vec<ArchiveItem>, DigiError> {
    let mut folders = BTreeMap::<i64, (String, Vec<ArchiveItem>)>::new();
    for folder in snapshot.folders {
        let Some(folder_id) = folder.id else {
            return Err(DigiError::DownloadFailed(
                "Could not determine the id of a folder in this archive.".to_owned(),
            ));
        };
        let title = sanitized_path_segment(&folder.title, &format!("folder-{folder_id}"));
        folders.insert(folder_id, (title, Vec::new()));
    }

    let mut root_items = Vec::new();
    for entry in snapshot.entries {
        if entry.title.trim().is_empty() {
            return Err(DigiError::DownloadFailed(format!(
                "Could not find the title of an archive item with URL {}.",
                entry.url
            )));
        }
        let item = if is_archive_book_ref_url(&entry.url) {
            ArchiveItem::BookRef {
                title: sanitized_path_segment(&entry.title, "book"),
                url: entry.url,
            }
        } else {
            ArchiveItem::Document {
                title: sanitized_path_segment(&entry.title, "document"),
                url: entry.url,
            }
        };

        if let Some(folder_id) = entry.folder_id {
            let Some((_, items)) = folders.get_mut(&folder_id) else {
                return Err(DigiError::DownloadFailed(format!(
                    "Could not match folder id {folder_id} in this archive."
                )));
            };
            items.push(item);
        } else {
            root_items.push(item);
        }
    }

    root_items.extend(
        folders
            .into_values()
            .map(|(title, items)| ArchiveItem::Folder { title, items }),
    );
    Ok(root_items)
}

fn is_archive_book_ref_url(url: &str) -> bool {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    without_query.ends_with(".html")
        || without_query
            .rsplit_once("/ebook/")
            .is_some_and(|(_, code)| {
                !code.is_empty()
                    && code
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            })
}

fn count_archive_download_items(items: &[ArchiveItem]) -> usize {
    items
        .iter()
        .map(|item| match item {
            ArchiveItem::Document { .. } | ArchiveItem::BookRef { .. } => 1,
            ArchiveItem::Folder { items, .. } => count_archive_download_items(items),
        })
        .sum()
}

async fn download_document_with_cookies(
    browser: &Browser,
    archive_url: &str,
    document_url: &str,
    destination: &Path,
) -> Result<(), DigiError> {
    let page = browser
        .new_page("about:blank")
        .await
        .map_err(BrowserDigiClient::automation_error)?;
    page.goto(archive_url)
        .await
        .map_err(BrowserDigiClient::automation_error)?;
    let cookies = page
        .get_cookies()
        .await
        .map_err(BrowserDigiClient::automation_error)?;
    let _ = page.close().await;

    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            DigiError::DownloadFailed(format!(
                "Could not create download directory {}: {error}",
                parent.display()
            ))
        })?;
    }

    let cookie_header = cookies
        .iter()
        .map(|cookie| format!("{}={}", cookie.name, cookie.value))
        .collect::<Vec<_>>()
        .join("; ");
    let response = reqwest::Client::new()
        .get(document_url)
        .header(reqwest::header::COOKIE, cookie_header)
        .send()
        .await
        .map_err(|error| {
            DigiError::DownloadFailed(format!("Could not download {document_url}: {error}"))
        })?;
    if !response.status().is_success() {
        return Err(DigiError::DownloadFailed(format!(
            "Could not download {document_url}: HTTP {}",
            response.status()
        )));
    }
    let bytes = response.bytes().await.map_err(|error| {
        DigiError::DownloadFailed(format!("Could not read {document_url}: {error}"))
    })?;
    let mut file = File::create(destination).map_err(|error| {
        DigiError::DownloadFailed(format!(
            "Could not create {}: {error}",
            destination.display()
        ))
    })?;
    file.write_all(&bytes).map_err(|error| {
        DigiError::DownloadFailed(format!(
            "Could not write {}: {error}",
            destination.display()
        ))
    })?;
    Ok(())
}

fn base_url_for_render_page(book_url: &str) -> String {
    let without_query = book_url.split(['?', '#']).next().unwrap_or(book_url);
    let end = without_query
        .rfind('/')
        .map(|index| index + 1)
        .unwrap_or(without_query.len());
    without_query[..end].to_owned()
}

fn derive_page_url(
    base_url: &str,
    first_page_url: &str,
    page_number: usize,
) -> Result<String, DigiError> {
    let relative = first_page_url
        .strip_prefix(base_url)
        .unwrap_or(first_page_url);
    let page_number = page_number.to_string();
    let replacements = [
        ("/1/", format!("/{page_number}/")),
        ("1/", format!("{page_number}/")),
        ("/1.", format!("/{page_number}.")),
        ("1.", format!("{page_number}.")),
    ];

    for (needle, replacement) in replacements {
        if let Some(stripped) = relative.strip_prefix(needle) {
            return Ok(format!("{base_url}{replacement}{stripped}"));
        }
        if relative.contains(needle) {
            return Ok(format!(
                "{base_url}{}",
                relative.replacen(needle, &replacement, 1)
            ));
        }
    }

    Err(DigiError::DownloadFailed(format!(
        "Could not derive page {page_number} URL from {first_page_url}."
    )))
}

fn parse_dimension_hint(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.ends_with('%') {
        return None;
    }
    let numeric = trimmed.trim_end_matches("px").trim();
    numeric.parse::<f64>().ok().filter(|value| *value > 0.0)
}

async fn extract_render_size(
    page: &chromiumoxide::Page,
    width_hint: Option<f64>,
    height_hint: Option<f64>,
) -> Result<RenderSizeSnapshot, DigiError> {
    let width_hint = width_hint.unwrap_or(0.0);
    let height_hint = height_hint.unwrap_or(0.0);
    let snapshot: RenderSizeSnapshot = page
        .evaluate_function(format!(
            r#"() => {{
                const widthHint = {width_hint};
                const heightHint = {height_hint};
                const root = document.documentElement;
                const svg = root instanceof SVGSVGElement ? root : document.querySelector('svg');
                const image = document.querySelector('body > img');

                const numeric = (value) => {{
                    const parsed = Number(value);
                    return Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
                }};

                if (svg instanceof SVGSVGElement) {{
                    const viewBox = svg.viewBox?.baseVal;
                    const bbox = typeof svg.getBBox === 'function' ? svg.getBBox() : null;
                    return {{
                        width: numeric(widthHint) || numeric(svg.getAttribute('width')) || numeric(viewBox?.width) || numeric(bbox?.width) || window.innerWidth,
                        height: numeric(heightHint) || numeric(svg.getAttribute('height')) || numeric(viewBox?.height) || numeric(bbox?.height) || window.innerHeight,
                    }};
                }}

                return {{
                    width: numeric(widthHint) || numeric(image?.naturalWidth) || numeric(image?.width) || window.innerWidth,
                    height: numeric(heightHint) || numeric(image?.naturalHeight) || numeric(image?.height) || window.innerHeight,
                }};
            }}"#
        ))
        .await
        .map_err(BrowserDigiClient::automation_error)?
        .into_value()
        .map_err(|error| DigiError::DownloadFailed(error.to_string()))?;

    if snapshot.width <= 0.0 || snapshot.height <= 0.0 {
        return Err(DigiError::DownloadFailed(
            "Could not determine the rendered page size for PDF export.".to_owned(),
        ));
    }

    Ok(snapshot)
}

fn build_pdf_params(render_size: RenderSizeSnapshot) -> PrintToPdfParams {
    let paper_width = (render_size.width / 96.0).max(0.1);
    let paper_height = (render_size.height / 96.0).max(0.1);

    PrintToPdfParams::builder()
        .print_background(true)
        .paper_width(paper_width)
        .paper_height(paper_height)
        .margin_top(0.0)
        .margin_bottom(0.0)
        .margin_left(0.0)
        .margin_right(0.0)
        .build()
}

fn download_temp_dir(output_dir: &Path, title: &str) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let nonce = DOWNLOAD_NONCE.fetch_add(1, Ordering::Relaxed);
    output_dir.join(format!(
        ".d4s-download-{}-{}-{timestamp}-{nonce}",
        sanitize_filename::sanitize(title),
        std::process::id()
    ))
}

fn sanitized_book_filename(title: &str, code: &str) -> String {
    let base = sanitized_path_segment(title, &format!("book-{code}"));
    format!("{base}.pdf")
}

fn sanitized_path_segment(value: &str, fallback: &str) -> String {
    let sanitized = sanitize_filename::sanitize(value);
    if sanitized.trim().is_empty() {
        fallback.to_owned()
    } else {
        sanitized.into_owned()
    }
}

fn merge_pdf_files(
    page_paths: &[PathBuf],
    page_labels: &[String],
    output_path: &Path,
) -> Result<(), DigiError> {
    if page_paths.is_empty() {
        return Err(DigiError::DownloadFailed(
            "No rendered pages were available to merge.".to_owned(),
        ));
    }

    let mut documents_pages = BTreeMap::new();
    let mut documents_objects = BTreeMap::new();
    let mut document = Document::with_version("1.5");
    let mut max_id = 1;

    for page_path in page_paths {
        let mut page_document = Document::load(page_path).map_err(|error| {
            DigiError::DownloadFailed(format!("Could not load {}: {error}", page_path.display()))
        })?;
        page_document.renumber_objects_with(max_id);
        max_id = page_document.max_id + 1;

        for object_id in page_document.get_pages().into_values() {
            let object = page_document
                .get_object(object_id)
                .map_err(|error| DigiError::DownloadFailed(error.to_string()))?
                .to_owned();
            documents_pages.insert(object_id, object);
        }

        documents_objects.extend(page_document.objects);
    }

    let mut catalog_object: Option<(ObjectId, Object)> = None;
    let mut pages_object: Option<(ObjectId, Object)> = None;

    for (object_id, object) in documents_objects {
        match object.type_name().unwrap_or(b"") {
            b"Catalog" => {
                catalog_object = Some((
                    catalog_object.map(|(id, _)| id).unwrap_or(object_id),
                    object,
                ));
            }
            b"Pages" => {
                if let Ok(dictionary) = object.as_dict() {
                    let mut dictionary = dictionary.clone();
                    if let Some((_, ref existing_object)) = pages_object {
                        if let Ok(existing_dictionary) = existing_object.as_dict() {
                            dictionary.extend(existing_dictionary);
                        }
                    }
                    pages_object = Some((
                        pages_object.map(|(id, _)| id).unwrap_or(object_id),
                        Object::Dictionary(dictionary),
                    ));
                }
            }
            b"Page" | b"Outlines" | b"Outline" => {}
            _ => {
                document.objects.insert(object_id, object);
            }
        }
    }

    let Some((page_id, page_object)) = pages_object else {
        return Err(DigiError::DownloadFailed(
            "Could not build a merged PDF because no Pages object was found.".to_owned(),
        ));
    };
    let Some((catalog_id, catalog_object)) = catalog_object else {
        return Err(DigiError::DownloadFailed(
            "Could not build a merged PDF because no Catalog object was found.".to_owned(),
        ));
    };

    for (object_id, object) in &documents_pages {
        if let Ok(dictionary) = object.as_dict() {
            let mut dictionary = dictionary.clone();
            dictionary.set("Parent", page_id);
            document
                .objects
                .insert(*object_id, Object::Dictionary(dictionary));
        }
    }

    if let Ok(dictionary) = page_object.as_dict() {
        let mut dictionary = dictionary.clone();
        dictionary.set("Count", documents_pages.len() as u32);
        dictionary.set(
            "Kids",
            documents_pages
                .keys()
                .copied()
                .map(Object::Reference)
                .collect::<Vec<_>>(),
        );
        document
            .objects
            .insert(page_id, Object::Dictionary(dictionary));
    }

    if let Ok(dictionary) = catalog_object.as_dict() {
        let mut dictionary = dictionary.clone();
        dictionary.set("Pages", page_id);
        dictionary.remove(b"Outlines");

        // Build PageLabels number tree so PDF readers show the book's page labels
        // (e.g. "UI", "UII", "1", "2" instead of physical indices 1, 2, 3, 4)
        if !page_labels.is_empty() {
            let nums: Vec<Object> = page_labels
                .iter()
                .enumerate()
                .flat_map(|(i, label)| {
                    let label_dict = lopdf::dictionary! {
                        "P" => Object::string_literal(label.as_str()),
                    };
                    [Object::Integer(i as i64), Object::Dictionary(label_dict)]
                })
                .collect();
            let page_labels_dict = lopdf::dictionary! {
                "Nums" => Object::Array(nums),
            };
            dictionary.set("PageLabels", Object::Dictionary(page_labels_dict));
        }

        document
            .objects
            .insert(catalog_id, Object::Dictionary(dictionary));
    }

    document.trailer.set("Root", catalog_id);
    document.max_id = document.objects.len() as u32;
    document.renumber_objects();
    document.adjust_zero_pages();
    document.save(output_path).map_err(|error| {
        DigiError::DownloadFailed(format!(
            "Could not save merged PDF {}: {error}",
            output_path.display()
        ))
    })?;

    Ok(())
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
    use lopdf::{Stream, dictionary};
    use tempfile::tempdir;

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
        let executable = Path::new("browsers").join("chrome");
        let first = launch_profile_dir(&executable);
        let second = launch_profile_dir(&executable);

        assert_ne!(first, second);
        assert!(
            first
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains("chrome"))
        );
    }

    #[test]
    fn derive_page_url_replaces_first_page_number() {
        let page_url = derive_page_url(
            "https://digi4school.at/ebook/42/",
            "https://digi4school.at/ebook/42/1/1.svg",
            7,
        )
        .unwrap();

        assert_eq!(page_url, "https://digi4school.at/ebook/42/7/1.svg");
    }

    #[test]
    fn sanitized_book_filename_falls_back_when_title_is_empty() {
        assert_eq!(sanitized_book_filename(":::?", "42"), "book-42.pdf");
    }

    #[test]
    fn archive_path_helpers_keep_plain_ebook_and_archive_layouts() {
        assert_eq!(
            sanitized_book_filename("Rust Reader", "42"),
            "Rust Reader.pdf"
        );
        assert_eq!(
            sanitized_path_segment("Best Shots: Audio?", "42"),
            "Best Shots Audio"
        );
    }

    #[test]
    fn archive_snapshot_builds_root_documents_folders_and_book_refs() {
        let items = build_archive_items(ArchiveSnapshot {
            folders: vec![ArchiveFolderSnapshot {
                id: Some(7),
                title: "Audiofiles".to_owned(),
            }],
            entries: vec![
                ArchiveEntrySnapshot {
                    url: "https://digi4school.at/files/intro.mp3".to_owned(),
                    title: "Intro.mp3".to_owned(),
                    folder_id: None,
                },
                ArchiveEntrySnapshot {
                    url: "https://digi4school.at/ebook/abc123".to_owned(),
                    title: "E-Book".to_owned(),
                    folder_id: None,
                },
                ArchiveEntrySnapshot {
                    url: "https://digi4school.at/files/unit1.mp3".to_owned(),
                    title: "Unit 1.mp3".to_owned(),
                    folder_id: Some(7),
                },
            ],
        })
        .unwrap();

        assert_eq!(
            items,
            vec![
                ArchiveItem::Document {
                    title: "Intro.mp3".to_owned(),
                    url: "https://digi4school.at/files/intro.mp3".to_owned(),
                },
                ArchiveItem::BookRef {
                    title: "E-Book".to_owned(),
                    url: "https://digi4school.at/ebook/abc123".to_owned(),
                },
                ArchiveItem::Folder {
                    title: "Audiofiles".to_owned(),
                    items: vec![ArchiveItem::Document {
                        title: "Unit 1.mp3".to_owned(),
                        url: "https://digi4school.at/files/unit1.mp3".to_owned(),
                    }],
                },
            ]
        );
        assert_eq!(count_archive_download_items(&items), 3);
    }

    #[test]
    fn archive_snapshot_falls_back_for_blank_folder_titles() {
        let items = build_archive_items(ArchiveSnapshot {
            folders: vec![ArchiveFolderSnapshot {
                id: Some(7),
                title: String::new(),
            }],
            entries: vec![ArchiveEntrySnapshot {
                url: "https://digi4school.at/files/unit1.mp3".to_owned(),
                title: "Unit 1.mp3".to_owned(),
                folder_id: Some(7),
            }],
        })
        .unwrap();

        assert_eq!(
            items,
            vec![ArchiveItem::Folder {
                title: "folder-7".to_owned(),
                items: vec![ArchiveItem::Document {
                    title: "Unit 1.mp3".to_owned(),
                    url: "https://digi4school.at/files/unit1.mp3".to_owned(),
                }],
            }]
        );
    }

    #[test]
    fn archive_snapshot_reports_missing_item_titles_and_bad_folder_ids() {
        let missing_title = build_archive_items(ArchiveSnapshot {
            folders: vec![],
            entries: vec![ArchiveEntrySnapshot {
                url: "https://digi4school.at/files/no-title.mp3".to_owned(),
                title: String::new(),
                folder_id: None,
            }],
        })
        .unwrap_err();
        assert!(missing_title.to_string().contains("title"));

        let missing_folder_id = build_archive_items(ArchiveSnapshot {
            folders: vec![ArchiveFolderSnapshot {
                id: None,
                title: "Audiofiles".to_owned(),
            }],
            entries: vec![],
        })
        .unwrap_err();
        assert!(missing_folder_id.to_string().contains("id of a folder"));

        let bad_folder = build_archive_items(ArchiveSnapshot {
            folders: vec![],
            entries: vec![ArchiveEntrySnapshot {
                url: "https://digi4school.at/files/unit1.mp3".to_owned(),
                title: "Unit 1.mp3".to_owned(),
                folder_id: Some(12),
            }],
        })
        .unwrap_err();
        assert!(bad_folder.to_string().contains("folder id 12"));
    }

    #[test]
    fn unsupported_redirect_pages_return_clear_errors() {
        let error = ensure_supported_book_page(&BookPageSnapshot {
            href: "https://portal.oebv.at/book".to_owned(),
            has_load_page: false,
            has_archive_script: false,
            first_page_url: String::new(),
            page_count: 0,
            width_hint: String::new(),
            height_hint: String::new(),
            page_labels: vec![],
        })
        .unwrap_err();

        assert!(error.to_string().contains("OeBV"));
    }

    #[test]
    fn merge_pdf_files_writes_page_labels() {
        let temp = tempdir().unwrap();
        let output_path = temp.path().join("labeled.pdf");
        let p1 = temp.path().join("1.pdf");
        let p2 = temp.path().join("2.pdf");
        let p3 = temp.path().join("3.pdf");

        write_fake_pdf(&p1, "UI");
        write_fake_pdf(&p2, "UII");
        write_fake_pdf(&p3, "1");

        let labels = vec!["UI".to_owned(), "UII".to_owned(), "1".to_owned()];
        merge_pdf_files(&[p1, p2, p3], &labels, &output_path).unwrap();

        let doc = Document::load(&output_path).unwrap();
        let catalog_id = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let catalog = doc.get_object(catalog_id).unwrap().as_dict().unwrap();

        let pl = catalog
            .get(b"PageLabels")
            .expect("PageLabels missing from catalog");
        println!("PageLabels object: {:?}", pl);

        // Resolve if it's a reference
        let pl_dict = match pl {
            Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap().clone(),
            Object::Dictionary(d) => d.clone(),
            _ => panic!("PageLabels is neither dict nor reference: {:?}", pl),
        };

        let nums = pl_dict
            .get(b"Nums")
            .expect("Nums missing")
            .as_array()
            .unwrap();
        println!("Nums array length: {}", nums.len());
        assert_eq!(nums.len(), 6, "expected 3 label entries (6 elements)");

        // Check first label is "UI"
        let first_label_dict = nums[1].as_dict().unwrap();
        let p_val = first_label_dict.get(b"P").unwrap();
        println!("First label P value: {:?}", p_val);
        if let Object::String(bytes, _) = p_val {
            assert_eq!(std::str::from_utf8(bytes).unwrap(), "UI");
        } else {
            panic!("P is not a string: {:?}", p_val);
        }
    }

    #[test]
    fn merge_pdf_files_creates_final_pdf_and_cleanup_target() {
        let temp = tempdir().unwrap();
        let output_path = temp.path().join("merged.pdf");
        let first_path = temp.path().join("1.pdf");
        let second_path = temp.path().join("2.pdf");

        write_fake_pdf(&first_path, "Page 1");
        write_fake_pdf(&second_path, "Page 2");

        merge_pdf_files(
            &[first_path.clone(), second_path.clone()],
            &[],
            &output_path,
        )
        .unwrap();

        assert!(output_path.exists());
        assert_eq!(Document::load(&output_path).unwrap().get_pages().len(), 2);
        assert!(first_path.exists());
        assert!(second_path.exists());
    }

    fn write_fake_pdf(path: &Path, text: &str) {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Courier",
        });
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! {
                "F1" => font_id,
            },
        });
        let content = lopdf::content::Content {
            operations: vec![
                lopdf::content::Operation::new("BT", vec![]),
                lopdf::content::Operation::new("Tf", vec!["F1".into(), 24.into()]),
                lopdf::content::Operation::new("Td", vec![72.into(), 720.into()]),
                lopdf::content::Operation::new("Tj", vec![lopdf::Object::string_literal(text)]),
                lopdf::content::Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        doc.save(path).unwrap();
    }
}
