use crate::app::{AppState, LoginField, Screen};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

const BRAND: Color = Color::Cyan;
const ERROR: Color = Color::Red;
const SUCCESS: Color = Color::Green;
const WARNING: Color = Color::Yellow;
const MUTED: Color = Color::DarkGray;
const HEADER_BG: Color = Color::Indexed(236);
const ALT_BG: Color = Color::Indexed(234);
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
            "Logging in and loading your bookshelf...",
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

fn render_bookshelf(frame: &mut Frame, state: &AppState) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(6),
        ])
        .split(area);
    let top_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(chunks[0]);

    let account_name = state
        .saved_account
        .as_ref()
        .map(|saved| saved.username.as_str())
        .unwrap_or("not logged in");
    let active_filter = state.bookshelf.search_input.value.trim();
    let search_title = if state.bookshelf.search_open {
        "Search"
    } else if active_filter.is_empty() {
        "Search (/)"
    } else {
        "Search (filtered)"
    };
    let search_line = if state.bookshelf.search_open {
        format!(
            "{}  Enter close | Esc clear",
            render_input_text(
                &state.bookshelf.search_input.value,
                state.bookshelf.search_input.cursor,
            )
        )
    } else if active_filter.is_empty() {
        "Press / to search titles".to_owned()
    } else {
        format!("Filter: {active_filter}")
    };
    frame.render_widget(
        Paragraph::new(search_line)
            .block(
                Block::default()
                    .title(search_title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(BRAND)),
            )
            .wrap(Wrap { trim: false }),
        top_chunks[0],
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    "d4s bookshelf",
                    Style::default().fg(BRAND).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(account_name, Style::default().fg(Color::White)),
            ]),
            Line::from(vec![
                Span::styled("Output: ", Style::default().fg(BRAND)),
                Span::raw(if state.bookshelf.download_dir.trim().is_empty() {
                    "not set"
                } else {
                    state.bookshelf.download_dir.as_str()
                }),
            ]),
        ])
        .block(Block::default().borders(Borders::ALL)),
        top_chunks[1],
    );

    let body_block = Block::default()
        .title("Books")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BRAND));
    let inner = body_block.inner(chunks[1]);
    frame.render_widget(body_block, chunks[1]);
    let filtered_items = state.filtered_bookshelf_items();

    if state.bookshelf.loading {
        frame.render_widget(
            Paragraph::new("Loading bookshelf...")
                .style(Style::default().fg(WARNING))
                .wrap(Wrap { trim: false }),
            inner,
        );
    } else if !state.bookshelf.error.is_empty() {
        frame.render_widget(
            Paragraph::new(state.bookshelf.error.clone())
                .style(Style::default().fg(ERROR))
                .wrap(Wrap { trim: false }),
            inner,
        );
    } else if state.bookshelf.items.is_empty() {
        frame.render_widget(
            Paragraph::new("No ebooks were returned for this account.")
                .style(Style::default().fg(MUTED)),
            inner,
        );
    } else if filtered_items.is_empty() {
        frame.render_widget(
            Paragraph::new("No books match current filter.")
                .style(Style::default().fg(WARNING))
                .wrap(Wrap { trim: false }),
            inner,
        );
    } else {
        let row_content_width = usize::from(inner.width).max(24);
        let prefix_width = 2usize;
        let title_col_width = row_content_width.saturating_sub(prefix_width);
        let list_rows = usize::from(inner.height).saturating_sub(2).max(1);
        let visible_start = std::cmp::min(
            state
                .bookshelf
                .selected
                .saturating_sub(list_rows.saturating_div(2)),
            filtered_items.len().saturating_sub(list_rows),
        );
        let visible_end = (visible_start + list_rows).min(filtered_items.len());
        let hidden_above = visible_start;
        let hidden_below = filtered_items.len().saturating_sub(visible_end);
        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            styled_cell("  ", Some(HEADER_BG), Some(MUTED), false),
            styled_cell(
                &fit_text("Title", title_col_width),
                Some(HEADER_BG),
                Some(MUTED),
                true,
            ),
        ]));

        for (index, item) in filtered_items
            .iter()
            .enumerate()
            .skip(visible_start)
            .take(visible_end.saturating_sub(visible_start))
        {
            let is_selected = index == state.bookshelf.selected;
            let row_bg = if is_selected {
                Some(SELECT_BG)
            } else if index % 2 == 1 {
                Some(ALT_BG)
            } else {
                None
            };
            let row_fg = if is_selected {
                Some(Color::White)
            } else {
                None
            };
            lines.push(Line::from(vec![
                styled_cell(
                    if is_selected { "> " } else { "  " },
                    row_bg,
                    Some(if is_selected { BRAND } else { MUTED }),
                    is_selected,
                ),
                styled_cell(
                    &fit_text(&item.title, title_col_width),
                    row_bg,
                    row_fg,
                    is_selected,
                ),
            ]));
        }

        while lines.len() < usize::from(inner.height).saturating_sub(1) {
            lines.push(Line::from(""));
        }

        let mut status_parts = vec![format!(
            "{}/{} selected",
            state.bookshelf.selected + 1,
            filtered_items.len()
        )];
        if hidden_above > 0 {
            status_parts.push(format!("^ {hidden_above} above"));
        }
        if hidden_below > 0 {
            status_parts.push(format!("v {hidden_below} below"));
        }
        if hidden_above == 0 && hidden_below == 0 {
            status_parts.push("All books visible".to_owned());
        }
        if !active_filter.is_empty() {
            status_parts.push(format!("filter: {active_filter}"));
        }
        lines.push(Line::from(Span::styled(
            fit_text(&status_parts.join(" | "), usize::from(inner.width)),
            Style::default().fg(MUTED),
        )));

        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }

    let selected_line = state
        .selected_book()
        .map(|book| format!("Selected: {} [{}]", book.title, book.code))
        .unwrap_or_else(|| "No book selected".to_owned());
    let controls_line = "Up/Down or j/k move | Home/End jump | / search | d download | o output folder | l logout | q quit";
    let output_line = if state.bookshelf.download_dir.trim().is_empty() {
        "Download folder: not set".to_owned()
    } else {
        format!("Download folder: {}", state.bookshelf.download_dir)
    };
    let download_line = if state.bookshelf.download_in_progress {
        let progress = state.bookshelf.download_status.clone().unwrap_or_default();
        let unit = match progress.kind {
            crate::app::DownloadProgressKind::Pages => "pages",
            crate::app::DownloadProgressKind::Items => "items",
        };
        format!(
            "Downloading {}: {}/{} {}",
            state.bookshelf.active_download_title, progress.completed, progress.total, unit
        )
    } else if state.bookshelf.download_message.is_empty() {
        "Press d to download the selected book.".to_owned()
    } else {
        state.bookshelf.download_message.clone()
    };
    let download_style = if state.bookshelf.download_in_progress {
        Style::default().fg(WARNING)
    } else if state.bookshelf.download_message_is_error {
        Style::default().fg(ERROR)
    } else {
        Style::default().fg(SUCCESS)
    };
    let footer = vec![
        Line::from(controls_line),
        Line::from(selected_line),
        Line::from(output_line),
        Line::from(Span::styled(download_line, download_style)),
    ];
    frame.render_widget(
        Paragraph::new(footer)
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
        chunks[2],
    );

    if state.bookshelf.download_dir_editor_open {
        render_download_dir_editor(frame, state);
    }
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

fn styled_cell(text: &str, bg: Option<Color>, fg: Option<Color>, bold: bool) -> Span<'static> {
    let mut style = Style::default();
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    if let Some(fg) = fg {
        style = style.fg(fg);
    }
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    Span::styled(text.to_owned(), style)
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
            download_dir: r"C:\Books".to_owned(),
            download_dir_input: TextInputState::from(r"C:\Books".to_owned()),
            ..BookshelfState::default()
        };

        let text = render_text(&state);
        assert!(text.contains("Rust Reader"));
        assert!(text.contains("Title"));
        assert!(text.contains("/ search"));
        assert!(text.contains("d download"));
        assert!(text.contains("Download folder:"));
        assert!(text.contains("d4s bookshelf"));
        assert!(!text.contains("url:"));
        assert!(!text.contains("code: 7"));
    }

    #[test]
    fn bookshelf_screen_renders_download_progress_and_folder_editor() {
        let mut state = AppState::new();
        state.screen = Screen::Bookshelf;
        state.bookshelf.download_dir = r"C:\Books".to_owned();
        state.bookshelf.download_dir_editor_open = true;
        state.bookshelf.download_dir_input = TextInputState::from(r"C:\Books".to_owned());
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

        assert!(text.contains("ru_  Enter close | Esc clear"));
        assert!(text.contains("Enter close | Esc clear"));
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

        assert!(text.contains("Filter: rust"));
        assert!(text.contains("Search (filtered)"));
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
}
