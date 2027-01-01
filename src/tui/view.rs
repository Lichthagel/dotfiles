use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, Gauge, List, ListState, Paragraph, Wrap,
};
use ratatui::Frame;

use crate::engine::StepStatus;
use crate::file_review::terminal_text;
use crate::model::{PackageManager, Target};

use super::{App, Dialog, Screen, Status};

#[derive(Clone, Copy)]
struct Theme {
    color: bool,
}

impl Theme {
    fn tone(self, color: Color) -> Style {
        if self.color {
            Style::default().fg(color)
        } else {
            Style::default()
        }
    }

    fn accent(self) -> Style {
        self.tone(Color::Cyan).add_modifier(Modifier::BOLD)
    }

    fn muted(self) -> Style {
        Style::default().add_modifier(Modifier::DIM)
    }

    fn panel(self, title: &str) -> Block<'_> {
        Block::default()
            .title(Line::styled(format!(" {title} "), self.accent()))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(self.muted())
    }
}

pub(super) fn draw(frame: &mut Frame<'_>, app: &App<'_>) {
    let theme = Theme {
        color: std::env::var_os("NO_COLOR").is_none(),
    };
    let area = frame.area();
    let search = app.screen == Screen::Modules && (app.searching || !app.query.is_empty());
    let notice_height = if app.error.is_some() {
        2
    } else {
        u16::from(search)
    };
    let [header, steps, notice, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(area.height >= 10)),
        Constraint::Length(notice_height),
        Constraint::Min(1),
        Constraint::Length(if area.width < 76 && area.height >= 10 {
            2
        } else {
            1
        }),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" dotfiles", theme.accent()),
            Span::styled(
                format!("   {:?} · {}", app.platform(), std::env::consts::ARCH),
                theme.muted(),
            ),
        ])),
        header,
    );

    let current = match app.screen {
        Screen::Modules => 0,
        Screen::Packages => 1,
        Screen::Review => 2,
        Screen::Install => 3,
        Screen::Summary => 4,
    };
    let steps_line = ["Modules", "Packages", "Review", "Install", "Summary"]
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            let style = if index == current {
                theme.accent()
            } else {
                theme.muted()
            };
            Span::styled(
                format!(
                    " {} {label} ",
                    if index < current {
                        "✓"
                    } else if index == current {
                        "●"
                    } else {
                        "○"
                    }
                ),
                style,
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(Line::from(steps_line)), steps);
    if let Some(error) = &app.error {
        frame.render_widget(
            Paragraph::new(terminal_text(error))
                .wrap(Wrap { trim: true })
                .style(theme.tone(Color::Yellow)),
            notice,
        );
    } else if search {
        frame.render_widget(
            Paragraph::new(format!(
                " / {}{}",
                app.query,
                if app.searching { "▏" } else { "" }
            ))
            .style(theme.accent()),
            notice,
        );
    }

    let keys = match app.screen {
        Screen::Modules => modules(frame, body, app, theme),
        Screen::Packages => packages(frame, body, app, theme),
        Screen::Review => review(frame, body, app, theme),
        Screen::Install => install(frame, body, app, theme),
        Screen::Summary => summary(frame, body, app, theme),
    };
    frame.render_widget(
        Paragraph::new(keys)
            .wrap(Wrap { trim: true })
            .style(theme.muted()),
        footer,
    );
    if let Some(dialog) = &app.dialog {
        overlay(frame, area, app, dialog, theme);
    }
}

fn panes(area: Rect) -> [Rect; 2] {
    let (direction, constraints) = if area.width >= 68 || area.height < 12 {
        (
            Direction::Horizontal,
            [Constraint::Percentage(44), Constraint::Percentage(56)],
        )
    } else {
        (
            Direction::Vertical,
            [Constraint::Percentage(50), Constraint::Percentage(50)],
        )
    };
    Layout::new(direction, constraints).areas(area)
}

fn list(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    rows: Vec<Line<'_>>,
    selected: Option<usize>,
    theme: Theme,
) {
    let mut state = ListState::default().with_selected(selected);
    frame.render_stateful_widget(
        List::new(rows)
            .block(theme.panel(title))
            .highlight_symbol("› ")
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        area,
        &mut state,
    );
}

fn text(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    lines: Vec<Line<'_>>,
    scroll: usize,
    theme: Theme,
) {
    let block = theme.panel(title);
    let inner = block.inner(area);
    let mut paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    let max = paragraph
        .line_count(inner.width)
        .saturating_sub(usize::from(inner.height));
    paragraph = paragraph.scroll((scroll.min(max).min(usize::from(u16::MAX)) as u16, 0));
    frame.render_widget(paragraph, area);
}

fn section<'a>(
    lines: &mut Vec<Line<'a>>,
    title: &'static str,
    values: impl IntoIterator<Item = String>,
    theme: Theme,
) {
    let mut rows = values.into_iter().peekable();
    if rows.peek().is_some() {
        lines.push(Line::default());
        lines.push(Line::styled(title, theme.accent()));
        lines.extend(rows.map(|value| Line::raw(format!("  {value}"))));
    }
}

fn modules(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) -> &'static str {
    let [left, right] = panes(area);
    let visible = app.visible_modules();
    let rows = visible
        .iter()
        .map(|module| {
            let checked = app.selected.contains(module.id);
            Line::from(vec![
                Span::styled(
                    if checked { "[✓] " } else { "[ ] " },
                    if checked {
                        theme.accent()
                    } else {
                        theme.muted()
                    },
                ),
                Span::raw(module.id),
                Span::styled(
                    if app.state.contains(module.id) {
                        "  Installed"
                    } else {
                        ""
                    },
                    theme.muted(),
                ),
            ])
        })
        .collect();
    list(
        frame,
        left,
        &format!("Modules · {}/{}", app.selected.len(), app.modules.len()),
        rows,
        (!visible.is_empty()).then_some(app.module_cursor),
        theme,
    );

    let mut lines = Vec::new();
    if let Some(module) = visible.get(app.module_cursor) {
        lines.push(Line::styled(module.id, theme.accent()));
        lines.push(Line::raw(module.description));
        if app.state.contains(module.id) {
            section(&mut lines, "Status", ["Previously installed".into()], theme);
        }
        let packages = module
            .packages
            .iter()
            .filter(|package| {
                package
                    .sources
                    .iter()
                    .any(|source| source.manager.is_supported_on(app.platform()))
            })
            .map(|package| package.id.to_owned());
        section(&mut lines, "Packages", packages, theme);
        let mappings = module
            .mappings
            .iter()
            .filter(|mapping| mapping.platform == app.platform());
        section(
            &mut lines,
            "Configuration",
            mappings.clone().map(|mapping| {
                app.platform
                    .resolve_target(mapping.target)
                    .map(|p| terminal_text(&p.to_string_lossy()))
                    .unwrap_or_else(|_| match mapping.target {
                        Target::Home(path) => format!("~/{path}"),
                        Target::XdgConfig(path) => format!("XDG_CONFIG_HOME/{path}"),
                        Target::RoamingAppData(path) => format!("APPDATA/{path}"),
                        Target::ProfileFile => "PowerShell profile".into(),
                        Target::ProfileSibling(path) => {
                            format!("PowerShell profile directory/{path}")
                        }
                    })
            }),
            theme,
        );
        section(
            &mut lines,
            "Dependencies",
            module
                .requires
                .iter()
                .copied()
                .chain(mappings.flat_map(|mapping| mapping.requires.iter().copied()))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(str::to_owned),
            theme,
        );
        if module.secret_bundle.is_some() {
            section(
                &mut lines,
                "Secrets",
                ["May request an age identity".into()],
                theme,
            );
        }
    } else {
        lines.push(Line::raw("No matching modules"));
    }
    text(frame, right, "Details", lines, app.scroll, theme);

    if app.searching {
        "Type to filter   Enter Apply   Esc Clear"
    } else {
        "↑↓ Move   Space Toggle   / Search   a All   d Defaults   [ ] Details   Enter Next   q Quit"
    }
}

fn packages(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) -> &'static str {
    let [left, right] = panes(area);
    let rows = app
        .package_ids
        .iter()
        .map(|id| {
            let action = app
                .plan
                .actions
                .iter()
                .find(|action| action.package_id == *id);
            match action {
                None => Line::styled(format!("    {id}  Installed"), theme.muted()),
                Some(action) => {
                    let manager = action.manager.label();
                    let manager = if app.plan.alternatives[*id].len() > 1 {
                        format!("‹ {manager} ›")
                    } else {
                        manager.to_owned()
                    };
                    Line::from(vec![
                        Span::styled(
                            if action.selected { "[✓] " } else { "[ ] " },
                            if action.selected {
                                theme.accent()
                            } else {
                                theme.muted()
                            },
                        ),
                        Span::raw(*id),
                        Span::styled(format!("  {manager}"), theme.muted()),
                    ])
                }
            }
        })
        .collect();
    let count = app
        .plan
        .actions
        .iter()
        .filter(|action| action.selected)
        .count();
    list(
        frame,
        left,
        &format!("Packages · {count}/{}", app.plan.actions.len()),
        rows,
        (!app.package_ids.is_empty()).then_some(app.package_cursor),
        theme,
    );

    let mut lines = Vec::new();
    if let Some(id) = app.package_ids.get(app.package_cursor) {
        lines.push(Line::styled(*id, theme.accent()));
        section(
            &mut lines,
            "Required by",
            app.resolved
                .iter()
                .filter(|module| super::owns_package(module, id))
                .map(|module| module.id.to_owned()),
            theme,
        );
        if let Some(action) = app
            .plan
            .actions
            .iter()
            .find(|action| action.package_id == *id)
        {
            section(
                &mut lines,
                "Available managers",
                app.plan.alternatives[*id].iter().map(|candidate| {
                    let active = candidate.manager == action.manager
                        && candidate.package_name == action.package_name;
                    format!(
                        "{} {} · {}",
                        if active { "●" } else { "○" },
                        candidate.manager.label(),
                        candidate.package_name
                    )
                }),
                theme,
            );
            if !action.selected {
                lines.push(Line::styled(
                    "Package skipped; module setup will still run.",
                    theme.tone(Color::Yellow),
                ));
            }
        } else {
            lines.push(Line::styled("Already installed", theme.tone(Color::Green)));
        }
    } else {
        lines.push(Line::raw("No packages required for the selected modules."));
    }
    text(frame, right, "Details", lines, app.scroll, theme);
    if app.fixed.is_some() {
        "↑↓ Move   ←→ Manager   Space Toggle   [ ] Details   Enter Next   q Quit"
    } else {
        "↑↓ Move   ←→ Manager   Space Toggle   [ ] Details   b Back   Enter Next   q Quit"
    }
}

fn review(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) -> &'static str {
    let elevated = app.plan.actions.iter().any(|action| {
        action.selected
            && matches!(
                action.manager,
                PackageManager::Apt
                    | PackageManager::Dnf
                    | PackageManager::Pacman
                    | PackageManager::Winget
            )
    });
    let [content, notes] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(if elevated { 3 } else { 2 }),
    ])
    .areas(area);
    let [left, right] = panes(content);
    let ordered = app
        .order
        .iter()
        .enumerate()
        .map(|(index, module)| Line::raw(format!("{}. {}", index + 1, module.id)))
        .collect();
    text(
        frame,
        left,
        "Installation order",
        ordered,
        app.scroll,
        theme,
    );
    let mut packages = app
        .plan
        .actions
        .iter()
        .map(|action| {
            if action.selected {
                Line::raw(format!(
                    "{} · {}",
                    action.package_id,
                    action.manager.label()
                ))
            } else {
                Line::styled(format!("{} · Skipped", action.package_id), theme.muted())
            }
        })
        .collect::<Vec<_>>();
    if packages.is_empty() {
        packages.push(Line::raw("No package changes"));
    }
    text(frame, right, "Packages", packages, app.scroll, theme);
    let mut lines = vec![
        Line::raw(format!(
            " {} modules · {} packages to install · {} already installed",
            app.order.len(),
            app.plan
                .actions
                .iter()
                .filter(|action| action.selected)
                .count(),
            app.package_ids.len().saturating_sub(app.plan.actions.len())
        )),
        Line::styled(
            " Existing files may be reviewed during installation.",
            theme.muted(),
        ),
    ];
    if elevated {
        lines.push(Line::styled(
            " ! A package manager may request elevated privileges.",
            theme.tone(Color::Yellow),
        ));
    }
    frame.render_widget(Paragraph::new(lines), notes);
    "↑↓ Scroll   b Back   Enter Install   q Quit"
}

pub(super) fn status_label(status: Status) -> &'static str {
    match status {
        Status::Pending => "Pending",
        Status::Running => "Running",
        Status::Succeeded => "Completed",
        Status::Failed => "Failed",
        Status::Blocked | Status::Skipped => "Skipped",
        Status::Cancelled => "Cancelled",
    }
}

fn status_style(status: Status, theme: Theme) -> Style {
    match status {
        Status::Running => theme.accent(),
        Status::Succeeded => theme.tone(Color::Green),
        Status::Failed => theme.tone(Color::Red),
        Status::Blocked | Status::Skipped | Status::Cancelled => theme.tone(Color::Yellow),
        Status::Pending => theme.muted(),
    }
}

fn outcome_rows<'a>(app: &'a App<'_>, theme: Theme) -> Vec<Line<'a>> {
    let tick = (app.started.elapsed().as_millis() / 100) as usize;
    app.order
        .iter()
        .map(|module| {
            let status = app.results[module.id].status;
            let icon = match status {
                Status::Pending => "○",
                Status::Running => ["◐", "◓", "◑", "◒"][tick % 4],
                Status::Succeeded => "✓",
                Status::Failed => "×",
                Status::Blocked | Status::Skipped => "−",
                Status::Cancelled => "·",
            };
            Line::from(vec![
                Span::styled(format!("{icon} {}", module.id), status_style(status, theme)),
                Span::styled(format!("  {}", status_label(status)), theme.muted()),
            ])
        })
        .collect()
}

fn logs(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) {
    let name = if app.verbose {
        "Activity · verbose"
    } else {
        "Activity"
    };
    let block = theme.panel(name);
    let inner = block.inner(area);
    let rows = app
        .logs
        .iter()
        .filter(|(verbose, _)| app.verbose || !verbose)
        .collect::<Vec<_>>();
    let height = usize::from(inner.height);
    let scroll = app.scroll.min(rows.len().saturating_sub(height));
    let end = rows.len() - scroll;
    let lines = rows[end.saturating_sub(height)..end]
        .iter()
        .map(|(verbose, message)| {
            let style = if *verbose {
                theme.muted()
            } else {
                Style::default()
            };
            Line::styled(message.as_str(), style)
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((0, app.horizontal)),
        area,
    );
}

fn install(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) -> &'static str {
    let finished = app
        .results
        .values()
        .filter(|result| !matches!(result.status, Status::Running | Status::Pending))
        .count();
    let total = app.order.len();
    let seconds = (app.elapsed + app.attempt_started.elapsed()).as_secs();
    let [progress, content] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let state = if app.cancelling() {
        "Stopping after current operation"
    } else {
        "Applying configuration"
    };
    frame.render_widget(
        Gauge::default()
            .block(Block::default().title(state))
            .gauge_style(theme.accent())
            .ratio(finished as f64 / total.max(1) as f64)
            .label(format!(
                "{finished}/{total}  ·  {:02}:{:02}",
                seconds / 60,
                seconds % 60
            )),
        progress,
    );
    let [left, right] = panes(content);
    list(
        frame,
        left,
        "Modules",
        outcome_rows(app, theme),
        Some(app.result_cursor),
        theme,
    );
    if app.show_logs {
        logs(frame, right, app, theme);
        "↑↓ Logs   ←→ Pan   End Follow logs   Tab Steps   v Verbose   q Cancel"
    } else {
        module_steps(frame, right, app, theme);
        "↑↓ Modules   PgUp/PgDn Steps   End Follow module   Tab Logs   q Cancel"
    }
}

fn summary(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) -> &'static str {
    let count = |status| {
        app.results
            .values()
            .filter(|result| result.status == status)
            .count()
    };
    let failed = count(Status::Failed);
    let retry = failed > 0 && !app.cancelling();
    let [header, content] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let (title, color) = if app.cancelling() {
        ("Installation cancelled", Color::Yellow)
    } else if failed > 0 {
        ("Installation completed with errors", Color::Red)
    } else if count(Status::Skipped) > 0 {
        ("Installation completed with skips", Color::Yellow)
    } else {
        ("Installation complete", Color::Green)
    };
    let seconds = app.elapsed.as_secs();
    frame.render_widget(
        Paragraph::new(Text::from(vec![
            Line::styled(title, theme.tone(color).add_modifier(Modifier::BOLD)),
            Line::from(vec![
                Span::styled(
                    format!("✓ {} completed   ", count(Status::Succeeded)),
                    theme.tone(Color::Green),
                ),
                Span::styled(format!("× {failed} failed   "), theme.tone(Color::Red)),
                Span::styled(
                    format!(
                        "− {} skipped   ",
                        count(Status::Skipped) + count(Status::Blocked)
                    ),
                    theme.tone(Color::Yellow),
                ),
                Span::styled(
                    format!(
                        "{} cancelled   {:02}:{:02}",
                        count(Status::Cancelled),
                        seconds / 60,
                        seconds % 60
                    ),
                    theme.muted(),
                ),
            ]),
        ])),
        header,
    );
    if app.show_logs {
        logs(frame, content, app, theme);
        return "↑↓ Scroll   ←→ Pan   v Verbose   b Back   q Exit";
    }
    let [left, right] = panes(content);
    list(
        frame,
        left,
        "Modules",
        outcome_rows(app, theme),
        Some(app.result_cursor),
        theme,
    );
    module_steps(frame, right, app, theme);
    if retry {
        "↑↓ Modules   PgUp/PgDn Steps   v Logs   r Retry failed   q Exit"
    } else {
        "↑↓ Modules   PgUp/PgDn Steps   v Logs   q Exit"
    }
}

fn module_steps(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, theme: Theme) {
    let Some(module) = app.order.get(app.result_cursor) else {
        return;
    };
    let result = &app.results[module.id];
    let mut lines = vec![Line::styled(
        status_label(result.status),
        status_style(result.status, theme),
    )];
    if !result.detail.is_empty() {
        lines.extend(result.detail.lines().map(Line::raw));
    }
    lines.push(Line::default());
    if let Some(label) = result.active_steps.last() {
        lines.push(step_line(label, StepStatus::Running, theme));
    }
    for step in &result.steps {
        lines.push(step_line(&step.label, step.status, theme));
        if let Some(detail) = &step.detail {
            lines.push(Line::styled(format!("  {detail}"), theme.muted()));
        }
    }
    if result.active_steps.is_empty() && result.steps.is_empty() {
        lines.push(Line::styled("No steps recorded", theme.muted()));
    }
    text(
        frame,
        area,
        &format!("Steps · {}", module.id),
        lines,
        app.scroll,
        theme,
    );
}

fn step_line<'a>(label: &'a str, status: StepStatus, theme: Theme) -> Line<'a> {
    let (marker, style) = match status {
        StepStatus::Running => ("› Running", theme.accent()),
        StepStatus::Applied => ("✓ Applied", theme.tone(Color::Green)),
        StepStatus::Completed => ("✓ Completed", theme.tone(Color::Green)),
        StepStatus::Unchanged => ("· Unchanged", theme.muted()),
        StepStatus::Skipped => ("− Skipped", theme.tone(Color::Yellow)),
        StepStatus::Failed => ("× Failed", theme.tone(Color::Red)),
        StepStatus::Cancelled => ("− Cancelled", theme.tone(Color::Yellow)),
    };
    Line::from(vec![
        Span::styled(marker, style),
        Span::raw("  "),
        Span::raw(label),
    ])
}

fn overlay(frame: &mut Frame<'_>, area: Rect, app: &App<'_>, dialog: &Dialog, theme: Theme) {
    let (title, popup) = match dialog {
        Dialog::Cancel => ("Cancel installation?", centered(area, 62, 9)),
        Dialog::Identity(..) => ("Unlock secrets", centered(area, 70, 10)),
        Dialog::Replacement { .. } => ("File replacement", replacement_popup(area)),
    };
    let block = theme.panel(title).border_style(theme.accent());
    let content = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);
    match dialog {
        Dialog::Cancel => {
            let [copy, buttons] =
                Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).areas(content);
            frame.render_widget(Paragraph::new("The current operation will finish before installation stops. Completed changes will be preserved.").wrap(Wrap { trim: true }), copy);
            frame.render_widget(
                action_buttons(&["Continue", "Stop setup"], app.dialog_cursor, theme),
                buttons,
            );
        }
        Dialog::Identity(module, input, _) => {
            let [copy, field, hint] = Layout::vertical([
                Constraint::Min(1),
                Constraint::Length(3),
                Constraint::Length(2),
            ])
            .areas(content);
            frame.render_widget(Paragraph::new(format!("{module} · Enter an age key or identity file path.\nCredentials are decrypted in memory.")).wrap(Wrap { trim: true }), copy);
            let mask = "•".repeat(input.len().min(usize::from(field.width.saturating_sub(3))));
            frame.render_widget(
                Paragraph::new(format!("{mask}▏")).block(theme.panel("Age identity")),
                field,
            );
            frame.render_widget(
                Paragraph::new("Enter Unlock   Esc Skip prompt").style(theme.muted()),
                hint,
            );
        }
        Dialog::Replacement {
            module, path, diff, ..
        } => {
            let [file, changes, actions] = replacement_areas(content);
            frame.render_widget(
                Paragraph::new(format!("{module} · {path}")).wrap(Wrap { trim: false }),
                file,
            );
            let paragraph = wrapped_diff(diff, theme);
            let scroll = app
                .dialog_scroll
                .min(wrapped_diff_limit(&paragraph, changes)) as u16;
            frame.render_widget(paragraph.scroll((scroll, 0)), changes);
            let [note, buttons] =
                Layout::vertical([Constraint::Length(1), Constraint::Length(2)]).areas(actions);
            frame.render_widget(
                Paragraph::new("Replacement creates a backup.  ↑↓ Scroll diff")
                    .style(theme.muted()),
                note,
            );
            frame.render_widget(
                action_buttons(
                    &["Replace", "Skip", "Keep as applied", "Stop setup"],
                    app.dialog_cursor,
                    theme,
                ),
                buttons,
            );
        }
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn replacement_popup(area: Rect) -> Rect {
    centered(area, 108, area.height.saturating_sub(4).max(10))
}

fn replacement_areas(area: Rect) -> [Rect; 3] {
    Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(3),
    ])
    .areas(area)
}

fn wrapped_diff<'a>(diff: &'a [String], theme: Theme) -> Paragraph<'a> {
    Paragraph::new(diff_lines(diff, theme))
        .block(theme.panel("Unified diff"))
        .wrap(Wrap { trim: false })
}

fn wrapped_diff_limit(paragraph: &Paragraph<'_>, area: Rect) -> usize {
    // line_count includes the two border rows but takes the width of the text area.
    paragraph
        .line_count(area.width.saturating_sub(2))
        .saturating_sub(usize::from(area.height))
        .min(usize::from(u16::MAX))
}

pub(super) fn diff_scroll_limit(area: Rect, diff: &[String]) -> usize {
    let theme = Theme { color: false };
    let content = theme
        .panel("File replacement")
        .inner(replacement_popup(area));
    let [_, changes, _] = replacement_areas(content);
    wrapped_diff_limit(&wrapped_diff(diff, theme), changes)
}

fn action_buttons<'a>(labels: &[&'a str], cursor: usize, theme: Theme) -> Paragraph<'a> {
    let buttons = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let style = if index == cursor {
                theme.accent().add_modifier(Modifier::REVERSED)
            } else {
                theme.muted()
            };
            Span::styled(format!(" [{label}] "), style)
        })
        .collect::<Vec<_>>();
    Paragraph::new(Line::from(buttons)).wrap(Wrap { trim: true })
}

fn diff_lines<'a>(diff: &'a [String], theme: Theme) -> Vec<Line<'a>> {
    let mut old = 0;
    let mut new = 0;
    diff.iter()
        .map(|line| {
            if line.starts_with("@@ ") {
                let starts = |field: Option<&str>| {
                    field
                        .and_then(|field| field.get(1..))
                        .and_then(|value| value.split(',').next())
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(0)
                };
                let mut fields = line.split_whitespace().skip(1);
                old = starts(fields.next());
                new = starts(fields.next());
                return Line::styled(line.as_str(), theme.accent());
            }
            if line == "--- current" || line == "+++ proposed" {
                return Line::styled(line.as_str(), theme.muted());
            }
            let (prefix, style) = match line.as_bytes().first() {
                Some(b'+') => {
                    let prefix = format!("     {new:>4} ");
                    new += 1;
                    (prefix, theme.tone(Color::Green))
                }
                Some(b'-') => {
                    let prefix = format!("{old:>4}      ");
                    old += 1;
                    (prefix, theme.tone(Color::Red))
                }
                Some(b' ') => {
                    let prefix = format!("{old:>4} {new:>4} ");
                    old += 1;
                    new += 1;
                    (prefix, Style::default())
                }
                _ => return Line::raw(line),
            };
            Line::from(vec![
                Span::styled(prefix, theme.muted()),
                Span::styled(line.as_str(), style),
            ])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use ratatui::widgets::Widget;

    #[test]
    fn replacement_diff_can_scroll_to_the_end_of_a_long_line() {
        let diff = vec![format!("+{}TAIL", "x".repeat(300))];
        let area = Rect::new(0, 0, 36, 16);
        let theme = Theme { color: false };
        let content = theme
            .panel("File replacement")
            .inner(replacement_popup(area));
        let [_, changes, _] = replacement_areas(content);
        let limit = diff_scroll_limit(area, &diff);
        assert!(limit > diff.len());

        let mut buffer = Buffer::empty(area);
        wrapped_diff(&diff, theme)
            .scroll((limit as u16, 0))
            .render(changes, &mut buffer);
        assert!(buffer.content.chunks(usize::from(area.width)).any(|row| {
            row.iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("TAIL")
        }));
    }
}
