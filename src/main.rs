use crossterm::event::{self, Event as CrosstermEvent, KeyEvent, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use d4s::app::{
    AppCommand, AppState, BatchDownloadSummary, DownloadProgressKind, DownloadProgressUpdate,
    WorkerEvent,
};
use d4s::digi::{self, BatchBookOutcome};
use d4s::ui;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;

#[derive(Debug)]
enum RuntimeEvent {
    Key(KeyEvent),
    Worker(WorkerEvent),
}

#[tokio::main]
async fn main() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let result = run_app(&mut terminal).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

async fn run_app(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<RuntimeEvent>();
    spawn_input_thread(tx.clone());

    let mut state = AppState::new();
    for command in state.initial_commands() {
        execute_command(tx.clone(), command);
    }

    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        terminal.draw(|frame| ui::render(frame, &state))?;
        tokio::select! {
            Some(event) = rx.recv() => {
                match event {
                    RuntimeEvent::Key(key) => {
                        let commands = state.handle_key(key);
                        if handle_commands(&tx, commands) {
                            break;
                        }
                    }
                    RuntimeEvent::Worker(event) => {
                        let commands = state.handle_worker_event(event);
                        if handle_commands(&tx, commands) {
                            break;
                        }
                    }
                }
            }
            _ = tick.tick() => state.on_tick(),
        }
    }

    Ok(())
}

fn handle_commands(tx: &mpsc::UnboundedSender<RuntimeEvent>, commands: Vec<AppCommand>) -> bool {
    let mut should_quit = false;
    for command in commands {
        match command {
            AppCommand::Quit => should_quit = true,
            command => execute_command(tx.clone(), command),
        }
    }
    should_quit
}

fn execute_command(tx: mpsc::UnboundedSender<RuntimeEvent>, command: AppCommand) {
    match command {
        AppCommand::Bootstrap => {
            tokio::spawn(async move {
                let payload = AppState::build_bootstrap();
                let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::BootstrapLoaded(payload)));
            });
        }
        AppCommand::Login(credentials) => {
            tokio::spawn(async move {
                match timeout(Duration::from_secs(60), digi::fetch_bookshelf(&credentials)).await {
                    Ok(Ok(books)) => {
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::LoginFinished(Ok(
                            credentials.clone(),
                        ))));
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::BookshelfLoaded(Ok(
                            books,
                        ))));
                    }
                    Ok(Err(error)) => {
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::LoginFinished(Err(
                            error.to_string(),
                        ))));
                    }
                    Err(_) => {
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::LoginFinished(Err(
                            "Timed out while logging in to Digi4School.".to_owned(),
                        ))));
                    }
                }
            });
        }
        AppCommand::LoginSaved => {}
        AppCommand::Logout => {}
        AppCommand::DownloadSelectedBook {
            credentials,
            book,
            output_dir,
        } => {
            tokio::spawn(async move {
                let progress_tx = tx.clone();
                let result = timeout(
                    Duration::from_secs(600),
                    digi::download_selected_book(
                        &credentials,
                        &book,
                        &output_dir,
                        move |progress| send_progress(&progress_tx, progress),
                    ),
                )
                .await;

                match result {
                    Ok(Ok(path)) => {
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::DownloadFinished(Ok(
                            path,
                        ))));
                    }
                    Ok(Err(error)) => {
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::DownloadFinished(Err(
                            error.to_string(),
                        ))));
                    }
                    Err(_) => {
                        let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::DownloadFinished(Err(
                            "Timed out while downloading the selected book.".to_owned(),
                        ))));
                    }
                }
            });
        }
        AppCommand::DownloadAllBooks {
            credentials,
            books,
            output_dir,
        } => {
            tokio::spawn(async move {
                let progress_tx = tx.clone();
                let started_tx = tx.clone();
                let result = digi::download_books(
                    &credentials,
                    &books,
                    &output_dir,
                    move |index, total, book| {
                        let _ =
                            started_tx.send(RuntimeEvent::Worker(WorkerEvent::BatchBookStarted {
                                index,
                                total,
                                title: book.title.clone(),
                            }));
                    },
                    move |progress| send_progress(&progress_tx, progress),
                )
                .await
                .map(|results| {
                    let mut summary = BatchDownloadSummary::default();
                    for result in results {
                        match result.outcome {
                            BatchBookOutcome::Downloaded(_) => summary.downloaded += 1,
                            BatchBookOutcome::Skipped(_) => summary.skipped += 1,
                            BatchBookOutcome::Failed(error) => {
                                summary.failed.push((result.title, error))
                            }
                        }
                    }
                    summary
                })
                .map_err(|error| error.to_string());
                let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::BatchDownloadFinished(
                    result,
                )));
            });
        }
        AppCommand::Quit => {}
    }
}

fn send_progress(tx: &mpsc::UnboundedSender<RuntimeEvent>, progress: digi::BookDownloadProgress) {
    let _ = tx.send(RuntimeEvent::Worker(WorkerEvent::DownloadProgress(
        DownloadProgressUpdate {
            completed: progress.completed,
            total: progress.total,
            kind: match progress.kind {
                digi::DownloadProgressKind::Pages => DownloadProgressKind::Pages,
                digi::DownloadProgressKind::Items => DownloadProgressKind::Items,
            },
        },
    )));
}

fn spawn_input_thread(tx: mpsc::UnboundedSender<RuntimeEvent>) {
    std::thread::spawn(move || {
        loop {
            if !event::poll(Duration::from_millis(100)).unwrap_or(false) {
                continue;
            }
            match event::read() {
                Ok(CrosstermEvent::Key(key)) if key.kind == KeyEventKind::Press => {
                    let _ = tx.send(RuntimeEvent::Key(key));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });
}
