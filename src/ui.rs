use crate::app::{AppState, LoginField, Screen};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, LineGauge, Paragraph, Wrap};

const BRAND: Color = Color::Cyan;
const ERROR: Color = Color::Red;
const SUCCESS: Color = Color::Green;
const WARNING: Color = Color::Yellow;
const MUTED: Color = Color::DarkGray;
const SELECT_BG: Color = Color::Indexed(238);

pub fn render(frame: &mut Frame, state: &AppState) {
    match state.screen {
        Screen::Loading => render_loading(frame),
        Screen::Login => render_login(frame, state),
        Screen::Bookshelf => render_bookshelf(frame, state),
    }
}

fn render_loading(frame: &mut Frame) {
    let area = centered_rect(frame.area(), 60, 20);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new("Loading Digi4School...")
            .block(
                Block::default()
                    .title("d4s")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(BRAND)),
            )
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_login(frame: &mut Frame, state: &AppState) {
    let area = centered_rect(frame.area(), 76, 65);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title("d4s - Login")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BRAND));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let password_value = "*".repeat(state.login.password.value.chars().count());

    let mut lines = vec![
        Line::from("Enter your Digi4School credentials."),
        Line::from("Saved passwords are stored through your OS secure storage when available."),
        Line::from(""),
        login_field_line(
            "Username",
            &state.login.username.value,
            "Digi4School username",
            state.login.active_field == LoginField::Username,
        ),
        login_field_line(
            "Password",
            &password_value,
            "Digi4School password",
            state.login.active_field == LoginField::Password,
        ),
    ];

    if let Some(saved) = &state.saved_account {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("Saved account: ", Style::default().fg(BRAND)),
            Span::raw(&saved.username),
            Span::raw(" | Alt+s login saved"),
        ]));
    }

    if !state.app_error.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            state.app_error.clone(),
            Style::default().fg(ERROR),
        )));
    }

    if !state.login.error.is_empty() {
        lines.push(Line::from(Span::styled(
            state.login.error.clone(),
            Style::default().fg(ERROR),
        )));
    }

    if !state.secure_storage_notice.is_empty() {
        lines.push(Line::from(Span::styled(
            state.secure_storage_notice.clone(),
            Style::default().fg(WARNING),
        )));
    }

    if state.login.loading {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!(
                "{} Logging in and loading your bookshelf...",
                spinner(state)
            ),
            Style::default().fg(WARNING),
        )));
    } else {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Enter next/submit | Tab switch field | Alt+s login saved | Alt+q quit",
            Style::default().fg(MUTED),
        )));
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn spinner(state: &AppState) -> &'static str {
    SPINNER[state.tick % SPINNER.len()]
}

/// Bookshelf shortcuts, grouped for the `?` help popup.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Navigate",
        &[
            ("j / ↓", "next book"),
            ("k / ↑", "previous book"),
            ("Home / End", "first / last book"),
            ("/", "search titles"),
        ],
    ),
    (
        "Download",
        &[
            ("d", "download selected book"),
            ("a", "download all listed books"),
            ("o", "change output folder"),
        ],
    ),
    (
        "General",
        &[("?", "toggle this help"), ("l", "log out"), ("q", "quit")],
    ),
];

fn render_bookshelf(frame: &mut Frame, state: &AppState) {
    let bookshelf = &state.bookshelf;
    let downloading = bookshelf.download_in_progress;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(if downloading { 1 } else { 0 }),
            Constraint::Length(1),
        ])
        .split(frame.area());

    // Header: app name, account and output folder.
    let account_name = state
        .saved_account
        .as_ref()
        .map(|saved| saved.username.as_str())
        .unwrap_or("not logged in");
    let output = if bookshelf.download_dir.trim().is_empty() {
        "not set"
    } else {
        bookshelf.download_dir.as_str()
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " d4s ",
                Style::default()
                    .fg(Color::Black)
                    .bg(BRAND)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(account_name, Style::default().fg(Color::White)),
            Span::styled("  →  ", Style::default().fg(MUTED)),
            Span::styled(output, Style::default().fg(MUTED)),
        ])),
        chunks[0],
    );

    render_book_list(frame, state, chunks[1]);

    if downloading {
        let progress = bookshelf.download_status.clone().unwrap_or_default();
        let ratio = if progress.total == 0 {
            0.0
        } else {
            (progress.completed as f64 / progress.total as f64).clamp(0.0, 1.0)
        };
        frame.render_widget(
            LineGauge::default()
                .filled_style(Style::default().fg(BRAND))
                .unfilled_style(Style::default().fg(MUTED))
                .ratio(ratio),
            chunks[2],
        );
    }

    render_status_bar(frame, state, chunks[3]);

    if bookshelf.download_dir_editor_open {
        render_download_dir_editor(frame, state);
    }
    if bookshelf.help_open {
        render_help(frame);
    }
}

fn render_book_list(frame: &mut Frame, state: &AppState, area: Rect) {
    let bookshelf = &state.bookshelf;
    let filtered_items = state.filtered_bookshelf_items();
    let active_filter = bookshelf.search_input.value.trim();

    let mut title = vec![Span::styled(" Books ", Style::default().fg(BRAND))];
    if !bookshelf.items.is_empty() {
        let count = if active_filter.is_empty() {
            format!("({}) ", bookshelf.items.len())
        } else {
            format!("({}/{}) ", filtered_items.len(), bookshelf.items.len())
        };
        title.push(Span::styled(count, Style::default().fg(MUTED)));
    }
    if bookshelf.search_open {
        title.push(Span::styled(
            format!(
                "/{} ",
                render_input_text(&bookshelf.search_input.value, bookshelf.search_input.cursor)
            ),
            Style::default().fg(WARNING),
        ));
    } else if !active_filter.is_empty() {
        title.push(Span::styled(
            format!("filter: {active_filter} "),
            Style::default().fg(WARNING),
        ));
    }

    let block = Block::default()
        .title(Line::from(title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(MUTED));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let notice = if state.bookshelf.loading {
        Some((format!("{} Loading bookshelf...", spinner(state)), WARNING))
    } else if !bookshelf.error.is_empty() {
        Some((bookshelf.error.clone(), ERROR))
    } else if bookshelf.items.is_empty() {
        Some((
            "No ebooks were returned for this account.".to_owned(),
            MUTED,
        ))
    } else if filtered_items.is_empty() {
        Some(("No books match the current filter.".to_owned(), WARNING))
    } else {
        None
    };
    if let Some((text, color)) = notice {
        frame.render_widget(
            Paragraph::new(text)
                .style(Style::default().fg(color))
                .wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }

    let width = usize::from(inner.width);
    let rows = usize::from(inner.height).max(1);
    let visible_start = bookshelf
        .selected
        .saturating_sub(rows / 2)
        .min(filtered_items.len().saturating_sub(rows));
    let lines = filtered_items
        .iter()
        .enumerate()
        .skip(visible_start)
        .take(rows)
        .map(|(index, item)| {
            let selected = index == bookshelf.selected;
            let style = if selected {
                Style::default()
                    .bg(SELECT_BG)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            Line::from(vec![
                Span::styled(
                    if selected { "▌ " } else { "  " },
                    style.fg(if selected { BRAND } else { MUTED }),
                ),
                Span::styled(fit_text(&item.title, width.saturating_sub(2)), style),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_status_bar(frame: &mut Frame, state: &AppState, area: Rect) {
    let bookshelf = &state.bookshelf;
    let (text, color) = if bookshelf.download_in_progress {
        let progress = bookshelf.download_status.clone().unwrap_or_default();
        let batch = bookshelf
            .batch_position
            .map(|(current, total)| format!("[{current}/{total}] "))
            .unwrap_or_default();
        let detail = if progress.total == 0 {
            "preparing...".to_owned()
        } else {
            let unit = match progress.kind {
                crate::app::DownloadProgressKind::Pages => "pages",
                crate::app::DownloadProgressKind::Items => "items",
            };
            format!("{}/{} {unit}", progress.completed, progress.total)
        };
        (
            format!(
                "{} {batch}Downloading {}: {detail}",
                spinner(state),
                bookshelf.active_download_title
            ),
            WARNING,
        )
    } else if !bookshelf.download_message.is_empty() {
        (
            bookshelf.download_message.clone(),
            if bookshelf.download_message_is_error {
                ERROR
            } else {
                SUCCESS
            },
        )
    } else {
        (String::new(), MUTED)
    };

    let hint = " ? shortcuts ";
    let hint_width = hint.chars().count();
    let text_width = usize::from(area.width).saturating_sub(hint_width + 1);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                fit_text(&format!(" {text}"), text_width),
                Style::default().fg(color),
            ),
            Span::raw(" "),
            Span::styled(hint, Style::default().fg(Color::Black).bg(MUTED)),
        ])),
        area,
    );
}

fn render_help(frame: &mut Frame) {
    let key_width = SHORTCUTS
        .iter()
        .flat_map(|(_, keys)| keys.iter())
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    for (group, keys) in SHORTCUTS {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            *group,
            Style::default().fg(BRAND).add_modifier(Modifier::BOLD),
        )));
        for (key, description) in *keys {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {key:>key_width$}  "),
                    Style::default().fg(WARNING),
                ),
                Span::raw(*description),
            ]));
        }
    }

    let height = (lines.len() as u16 + 2).min(frame.area().height);
    let width = 44.min(frame.area().width);
    let area = Rect {
        x: frame.area().width.saturating_sub(width) / 2,
        y: frame.area().height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(" Shortcuts ")
                .title_bottom(Line::from(" ? / Esc close ").right_aligned())
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(BRAND)),
        ),
        area,
    );
}

fn login_field_line(label: &str, value: &str, placeholder: &str, focused: bool) -> Line<'static> {
    let display = if value.is_empty() { placeholder } else { value };
    let style = if focused {
        Style::default().fg(BRAND).add_modifier(Modifier::BOLD)
    } else if value.is_empty() {
        Style::default().fg(MUTED)
    } else {
        Style::default()
    };

    Line::from(vec![
        Span::styled(format!("{label:>8}: "), Style::default().fg(Color::White)),
        Span::styled(display.to_owned(), style),
    ])
}

fn fit_text(value: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }

    let count = value.chars().count();
    if count <= width {
        return format!("{value:<width$}");
    }

    if width <= 3 {
        return ".".repeat(width);
    }

    let mut truncated = value.chars().take(width - 3).collect::<String>();
    truncated.push_str("...");
    truncated
}

fn render_input_text(value: &str, cursor: usize) -> String {
    if value.is_empty() {
        return "_".to_owned();
    }
    if cursor >= value.len() {
        return format!("{value}_");
    }
    value.to_owned()
}

fn render_download_dir_editor(frame: &mut Frame, state: &AppState) {
    let area = centered_rect(frame.area(), 75, 25);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from("Set the folder where downloaded PDFs should be saved."),
            Line::from(""),
            Line::from(vec![
                Span::styled("Path: ", Style::default().fg(BRAND)),
                Span::raw(render_input_text(
                    &state.bookshelf.download_dir_input.value,
                    state.bookshelf.download_dir_input.cursor,
                )),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "Enter save | Esc cancel | Type full path",
                Style::default().fg(MUTED),
            )),
        ])
        .block(
            Block::default()
                .title("Download Folder")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(BRAND)),
        )
        .wrap(Wrap { trim: false }),
        area,
    );
}

fn centered_rect(area: Rect, width_percent: u16, height_percent: u16) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - height_percent) / 2),
            Constraint::Percentage(height_percent),
            Constraint::Percentage((100 - height_percent) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - width_percent) / 2),
            Constraint::Percentage(width_percent),
            Constraint::Percentage((100 - width_percent) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{BookshelfState, LoginState, TextInputState};
    use crate::models::{BookshelfItem, SavedAccount};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render_text(state: &AppState) -> String {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, state)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("")
    }

    #[test]
    fn login_screen_shows_saved_hint() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        state.saved_account = Some(SavedAccount {
            username: "reader".to_owned(),
        });

        let text = render_text(&state);
        assert!(text.contains("d4s - Login"));
        assert!(text.contains("Saved account:"));
    }

    #[test]
    fn bookshelf_screen_renders_items() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.saved_account = Some(SavedAccount {
            username: "reader".to_owned(),
        });
        state.bookshelf = BookshelfState {
            items: vec![BookshelfItem {
                code: "7".to_owned(),
                title: "Rust Reader".to_owned(),
                ebook_url: "https://digi4school.at/ebook/7".to_owned(),
            }],
            selected: 0,
            search_open: false,
            search_input: TextInputState::default(),
            loading: false,
            error: String::new(),
            download_dir: "Books".to_owned(),
            download_dir_input: TextInputState::from("Books".to_owned()),
            ..BookshelfState::default()
        };

        let text = render_text(&state);
        assert!(text.contains("Rust Reader"));
        assert!(text.contains("Books (1)"));
        assert!(text.contains("? shortcuts"));
        assert!(text.contains("Books"));
        assert!(text.contains("reader"));
        assert!(!text.contains("d download"));
        assert!(!text.contains("url:"));
        assert!(!text.contains("code: 7"));
    }

    #[test]
    fn bookshelf_screen_renders_download_progress_and_folder_editor() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir = "Books".to_owned();
        state.bookshelf.download_dir_editor_open = true;
        state.bookshelf.download_dir_input = TextInputState::from("Books".to_owned());
        state.bookshelf.download_in_progress = true;
        state.bookshelf.active_download_title = "Rust Reader".to_owned();
        state.bookshelf.download_status = Some(crate::app::DownloadStatusState {
            completed: 7,
            total: 84,
            kind: crate::app::DownloadProgressKind::Pages,
        });

        let text = render_text(&state);

        assert!(text.contains("Downloading Rust Reader: 7/84 pages"));
        assert!(text.contains("Download Folder"));
        assert!(text.contains("Enter save | Esc cancel"));
    }

    #[test]
    fn bookshelf_screen_renders_item_download_progress() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_in_progress = true;
        state.bookshelf.active_download_title = "Best Shots".to_owned();
        state.bookshelf.download_status = Some(crate::app::DownloadStatusState {
            completed: 2,
            total: 9,
            kind: crate::app::DownloadProgressKind::Items,
        });

        let text = render_text(&state);

        assert!(text.contains("Downloading Best Shots: 2/9 items"));
    }

    #[test]
    fn bookshelf_screen_renders_search_prompt() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![BookshelfItem {
            code: "1".to_owned(),
            title: "Rust Reader".to_owned(),
            ebook_url: "https://digi4school.at/ebook/1".to_owned(),
        }];
        state.bookshelf.search_open = true;
        state.bookshelf.search_input = TextInputState::from("ru".to_owned());

        let text = render_text(&state);

        assert!(text.contains("/ru_"));
    }

    #[test]
    fn bookshelf_screen_shows_active_filter_when_search_is_closed() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![BookshelfItem {
            code: "1".to_owned(),
            title: "Rust Reader".to_owned(),
            ebook_url: "https://digi4school.at/ebook/1".to_owned(),
        }];
        state.bookshelf.search_input = TextInputState::from("rust".to_owned());

        let text = render_text(&state);

        assert!(text.contains("filter: rust"));
        assert!(text.contains("(1/1)"));
    }

    #[test]
    fn bookshelf_screen_filters_visible_books() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.items = vec![
            BookshelfItem {
                code: "1".to_owned(),
                title: "Rust Reader".to_owned(),
                ebook_url: "https://digi4school.at/ebook/1".to_owned(),
            },
            BookshelfItem {
                code: "2".to_owned(),
                title: "Math Basics".to_owned(),
                ebook_url: "https://digi4school.at/ebook/2".to_owned(),
            },
        ];
        state.bookshelf.search_input = TextInputState::from("rust".to_owned());

        let text = render_text(&state);

        assert!(text.contains("Rust Reader"));
        assert!(!text.contains("Math Basics"));
    }

    #[test]
    fn bookshelf_screen_renders_error_state() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.error = "fetch failed".to_owned();

        let text = render_text(&state);
        assert!(text.contains("fetch failed"));
    }

    #[test]
    fn login_screen_renders_loading_state() {
        let mut state = AppState::new();
        state.screen = Screen::Login;
        state.login = LoginState {
            loading: true,
            ..LoginState::default()
        };

        let text = render_text(&state);
        assert!(text.contains("Logging in and loading your bookshelf"));
    }

    #[test]
    fn help_popup_lists_shortcuts() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.help_open = true;

        let text = render_text(&state);

        assert!(text.contains("Shortcuts"));
        assert!(text.contains("download all listed books"));
        assert!(text.contains("change output folder"));
    }

    #[test]
    fn batch_download_shows_position_and_preparing_state() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_in_progress = true;
        state.bookshelf.batch_position = Some((1, 12));
        state.bookshelf.active_download_title = "Math 5".to_owned();
        state.bookshelf.download_status = Some(crate::app::DownloadStatusState::default());

        let text = render_text(&state);

        assert!(text.contains("[1/12] Downloading Math 5: preparing..."));
    }
}
