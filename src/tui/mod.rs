mod view;
mod worker;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, Stdout};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;
use zeroize::Zeroizing;

use crate::cli::supported_modules;
use crate::engine::{installation_order, resolve_interactive_modules, resolve_modules, StepStatus};
use crate::error::{InstallError, Result};
use crate::file_review::{terminal_text, ReviewDecision};
use crate::model::{PackageManager, Platform};
use crate::packages::{build_package_plan, PackagePlan, SystemCommandRunner};
use crate::platform::PlatformOps;
use crate::registry::ModuleSpec;
use crate::state::ModuleState;
use worker::{owns_package, Job, Status, Update, Worker};

const TICK: Duration = Duration::from_millis(90);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Modules,
    Packages,
    Review,
    Install,
    Summary,
}

enum Dialog {
    Cancel,
    Identity(
        &'static str,
        Zeroizing<Vec<char>>,
        Sender<Option<Zeroizing<String>>>,
    ),
    Replacement {
        module: &'static str,
        path: String,
        diff: Vec<String>,
        reply: Sender<ReviewDecision>,
    },
}

struct ModuleResult {
    status: Status,
    detail: String,
    steps: Vec<ModuleStep>,
    active_steps: Vec<String>,
}

struct ModuleStep {
    label: String,
    status: StepStatus,
    detail: Option<String>,
}

impl ModuleResult {
    fn record_step(&mut self, label: String, status: StepStatus, detail: Option<String>) {
        self.active_steps.retain(|active| *active != label);
        if status == StepStatus::Running {
            self.active_steps.push(label);
            return;
        }
        let step = ModuleStep {
            label,
            status,
            detail,
        };
        if let Some(previous) = self
            .steps
            .iter_mut()
            .find(|previous| previous.label == step.label)
        {
            // A retry can find a file unchanged because an earlier attempt already wrote it.
            if previous.status != StepStatus::Applied || step.status != StepStatus::Unchanged {
                *previous = step;
            }
        } else {
            self.steps.push(step);
        }
    }
}

struct App<'a> {
    platform: &'a dyn PlatformOps,
    yes: bool,
    fixed: Option<Vec<String>>,
    screen: Screen,
    modules: Vec<&'static ModuleSpec>,
    state: ModuleState,
    selected: BTreeSet<String>,
    query: String,
    searching: bool,
    module_cursor: usize,
    package_cursor: usize,
    plan: PackagePlan,
    package_ids: Vec<&'static str>,
    overrides: BTreeMap<String, (PackageManager, String, bool)>,
    resolved: Vec<&'static ModuleSpec>,
    order: Vec<&'static ModuleSpec>,
    error: Option<String>,
    worker: Option<Worker>,
    results: BTreeMap<&'static str, ModuleResult>,
    logs: VecDeque<(bool, String)>,
    verbose: bool,
    show_logs: bool,
    follow_module: bool,
    started: Instant,
    elapsed: Duration,
    attempt_started: Instant,
    result_cursor: usize,
    scroll: usize,
    horizontal: u16,
    dialog: Option<Dialog>,
    deferred_prompt: Option<Update>,
    dialog_cursor: usize,
    dialog_scroll: usize,
}

pub(crate) fn run(
    platform: &dyn PlatformOps,
    explicit: Option<&[String]>,
    yes: bool,
) -> Result<()> {
    if explicit.is_some_and(<[String]>::is_empty) {
        return Ok(());
    }
    let mut app = App::new(platform, explicit, yes)?;
    if explicit.is_some() {
        app.prepare()?;
    }
    let mut terminal = Session::new()?;
    let result = app.run(&mut terminal);
    drop(terminal);
    // Drop prompt replies before joining: the worker may be waiting for input.
    drop(app.dialog.take());
    drop(app.deferred_prompt.take());
    if let Some(worker) = app.worker.take() {
        worker.cancel.store(true, Ordering::Release);
        drop(worker.retry);
        drop(worker.updates);
        let joined = worker.thread.join();
        if result.is_ok() && joined.is_err() {
            return Err(InstallError::Setup(
                "installer worker stopped unexpectedly".into(),
            ));
        }
    }
    result
}

impl<'a> App<'a> {
    fn new(platform: &'a dyn PlatformOps, explicit: Option<&[String]>, yes: bool) -> Result<Self> {
        let modules = supported_modules(platform.platform());
        let state = ModuleState::load(&platform.state_path()?)?;
        let selected = match explicit {
            Some(ids) => ids.iter().cloned().collect(),
            None => defaults(&modules, &state),
        };
        Ok(Self {
            platform,
            yes,
            fixed: explicit.map(<[String]>::to_vec),
            screen: Screen::Modules,
            modules,
            state,
            selected,
            query: String::new(),
            searching: false,
            module_cursor: 0,
            package_cursor: 0,
            plan: PackagePlan::default(),
            package_ids: Vec::new(),
            overrides: BTreeMap::new(),
            resolved: Vec::new(),
            order: Vec::new(),
            error: None,
            worker: None,
            results: BTreeMap::new(),
            logs: VecDeque::new(),
            verbose: false,
            show_logs: false,
            follow_module: true,
            started: Instant::now(),
            elapsed: Duration::ZERO,
            attempt_started: Instant::now(),
            result_cursor: 0,
            scroll: 0,
            horizontal: 0,
            dialog: None,
            deferred_prompt: None,
            dialog_cursor: 0,
            dialog_scroll: 0,
        })
    }

    fn platform(&self) -> Platform {
        self.platform.platform()
    }

    fn run(&mut self, terminal: &mut Session) -> Result<()> {
        let mut redraw = true;
        let mut interrupted = false;
        loop {
            if terminal.take_interrupt() {
                interrupted = true;
                if self.screen == Screen::Install {
                    self.cancel();
                    self.dialog = None;
                    self.deferred_prompt = None;
                }
            }
            if self.dialog.is_none() {
                if let Some(update) = self.deferred_prompt.take() {
                    self.update(update, terminal)?;
                    redraw = true;
                }
            }
            if let Some(worker) = &self.worker {
                match worker.updates.try_recv() {
                    Ok(update) => {
                        self.update(update, terminal)?;
                        redraw = true;
                        // Process batches so a large burst of verbose output cannot starve input.
                        for _ in 0..127 {
                            let Some(update) = self
                                .worker
                                .as_ref()
                                .and_then(|worker| worker.updates.try_recv().ok())
                            else {
                                break;
                            };
                            self.update(update, terminal)?;
                        }
                    }
                    Err(TryRecvError::Disconnected) if self.screen == Screen::Install => {
                        return Err(InstallError::Setup(
                            "installer worker stopped unexpectedly".into(),
                        ));
                    }
                    Err(_) => {}
                }
            }
            if interrupted && self.screen != Screen::Install {
                return self.exit_result();
            }
            if !terminal.active {
                match self
                    .worker
                    .as_ref()
                    .expect("terminal suspension requires a worker")
                    .updates
                    .recv_timeout(TICK)
                {
                    Ok(update) => {
                        self.update(update, terminal)?;
                        redraw = true;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(InstallError::Setup(
                            "interactive command stopped unexpectedly".into(),
                        ))
                    }
                }
                continue;
            }
            if redraw || (self.screen == Screen::Install && self.dialog.is_none()) {
                terminal.terminal.draw(|frame| view::draw(frame, self))?;
                redraw = false;
            }
            let ready = match event::poll(TICK) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if ready {
                let event = match event::read() {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                match event {
                    Event::Resize(..) => redraw = true,
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if self.key(key, terminal.terminal.get_frame().area())? {
                            return self.exit_result();
                        }
                        redraw = true;
                    }
                    _ => {}
                }
            }
        }
    }

    fn exit_result(&self) -> Result<()> {
        if self
            .results
            .values()
            .any(|result| result.status == Status::Failed)
        {
            return Err(InstallError::Setup("one or more modules failed".into()));
        }
        Ok(())
    }

    fn update(&mut self, update: Update, terminal: &mut Session) -> Result<()> {
        if matches!(
            update,
            Update::Identity(..) | Update::Replacement(..) | Update::Suspend(..)
        ) {
            if self.cancelling() {
                return Ok(());
            }
            if matches!(self.dialog, Some(Dialog::Cancel)) {
                self.deferred_prompt = Some(update);
                return Ok(());
            }
        }
        match update {
            Update::Module(id, status, detail) => {
                let result = self
                    .results
                    .get_mut(id)
                    .expect("module is part of the current plan");
                result.status = status;
                result.detail = terminal_text(&detail);
                if matches!(status, Status::Failed | Status::Cancelled) {
                    let step_status = if status == Status::Failed {
                        StepStatus::Failed
                    } else {
                        StepStatus::Cancelled
                    };
                    for label in std::mem::take(&mut result.active_steps) {
                        result.record_step(label, step_status, None);
                    }
                }
                if status == Status::Running && self.follow_module {
                    if let Some(index) = self.order.iter().position(|module| module.id == id) {
                        self.result_cursor = index;
                        if !self.show_logs {
                            self.scroll = 0;
                        }
                    }
                }
                if !matches!(status, Status::Running | Status::Pending) {
                    self.push_log(
                        false,
                        format!(
                            "{id} · {} · {}",
                            view::status_label(status),
                            terminal_text(&detail)
                        ),
                    );
                }
            }
            Update::Log(verbose, text) => self.push_log(verbose, terminal_text(&text)),
            Update::Step(id, label, status, detail) => {
                if let Some(result) = self.results.get_mut(id) {
                    result.record_step(
                        terminal_text(&label),
                        status,
                        detail.map(|detail| terminal_text(&detail)),
                    );
                }
            }
            Update::Identity(module, reply) => {
                self.prompt(Dialog::Identity(module, Zeroizing::new(Vec::new()), reply))
            }
            Update::Replacement(module, path, diff, reply) => self.prompt(Dialog::Replacement {
                module,
                path,
                diff,
                reply,
            }),
            Update::Suspend(message, reply) => {
                terminal.yield_to_command()?;
                println!("\ndotfiles › {message}");
                let _ = reply.send(());
            }
            Update::Resume => terminal.resume()?,
            Update::Finished => {
                self.elapsed += self.attempt_started.elapsed();
                self.screen = Screen::Summary;
                self.show_logs = false;
                self.dialog = None;
                self.scroll = 0;
                self.result_cursor = self
                    .order
                    .iter()
                    .position(|module| self.results[module.id].status == Status::Failed)
                    .unwrap_or(0);
            }
            Update::Fatal(error) => return Err(error),
        }
        Ok(())
    }

    fn push_log(&mut self, verbose: bool, text: String) {
        if self.logs.len() == 4000 {
            self.logs.pop_front();
        }
        if self.show_logs && self.scroll > 0 && (self.verbose || !verbose) {
            self.scroll += 1;
        }
        self.logs.push_back((verbose, text));
    }

    fn prompt(&mut self, dialog: Dialog) {
        if self.cancelling() {
            return;
        }
        self.dialog = Some(dialog);
        self.dialog_cursor = usize::from(matches!(self.dialog, Some(Dialog::Replacement { .. })));
        self.dialog_scroll = 0;
    }

    fn cancelling(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| worker.cancel.load(Ordering::Acquire))
    }

    fn visible_modules(&self) -> Vec<&'static ModuleSpec> {
        let query = self.query.to_lowercase();
        self.modules
            .iter()
            .copied()
            .filter(|module| {
                query.is_empty()
                    || module.id.contains(&query)
                    || module.description.to_lowercase().contains(&query)
            })
            .collect()
    }

    fn prepare(&mut self) -> Result<()> {
        let selected = self
            .modules
            .iter()
            .filter(|module| self.selected.contains(module.id))
            .map(|module| module.id.to_owned())
            .collect::<Vec<_>>();
        let platform = self.platform();
        self.resolved = if let Some(ids) = &self.fixed {
            resolve_modules(ids, platform, &SystemCommandRunner)?
        } else {
            resolve_interactive_modules(&selected, platform, &self.state)?
        };
        self.plan = build_package_plan(&SystemCommandRunner, platform, &self.resolved, self.yes)?;
        self.package_ids = self
            .resolved
            .iter()
            .flat_map(|module| module.packages)
            .filter(|package| {
                package
                    .sources
                    .iter()
                    .any(|source| source.manager.is_supported_on(platform))
            })
            .map(|package| package.id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for action in &mut self.plan.actions {
            if let Some((manager, name, selected)) = self.overrides.get(&action.package_id) {
                if self.plan.alternatives[&action.package_id]
                    .iter()
                    .any(|candidate| {
                        candidate.manager == *manager && candidate.package_name == *name
                    })
                {
                    action.manager = *manager;
                    action.package_name.clone_from(name);
                }
                action.selected = *selected;
            }
        }
        self.package_cursor = self
            .package_cursor
            .min(self.package_ids.len().saturating_sub(1));
        self.scroll = 0;
        self.error = None;
        if self.yes {
            self.review()?;
            self.start();
        } else {
            self.screen = Screen::Packages;
        }
        Ok(())
    }

    fn review(&mut self) -> Result<()> {
        self.order = installation_order(
            &self.resolved,
            &self.plan,
            self.platform(),
            &SystemCommandRunner,
        )?;
        self.screen = Screen::Review;
        self.scroll = 0;
        Ok(())
    }

    fn start(&mut self) {
        self.results = self
            .order
            .iter()
            .map(|module| {
                (
                    module.id,
                    ModuleResult {
                        status: Status::Pending,
                        detail: String::new(),
                        steps: Vec::new(),
                        active_steps: Vec::new(),
                    },
                )
            })
            .collect();
        self.started = Instant::now();
        self.attempt_started = self.started;
        self.elapsed = Duration::ZERO;
        self.scroll = 0;
        self.worker = Some(
            Job {
                platform: self.platform(),
                yes: self.yes,
                order: self.order.clone(),
                packages: self.plan.clone(),
            }
            .start(),
        );
        self.screen = Screen::Install;
    }

    fn key(&mut self, key: KeyEvent, area: Rect) -> Result<bool> {
        let ctrl_c =
            key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
        if self.dialog.is_some() {
            self.dialog_key(if ctrl_c { KeyCode::Esc } else { key.code }, area);
            return Ok(false);
        }
        if self.searching {
            match key.code {
                _ if ctrl_c => return Ok(true),
                KeyCode::Esc => {
                    self.query.clear();
                    self.searching = false;
                }
                KeyCode::Enter => self.searching = false,
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(ch) if !ch.is_control() => self.query.push(ch),
                _ => {}
            }
            self.module_cursor = 0;
            return Ok(false);
        }
        let code = if ctrl_c { KeyCode::Char('q') } else { key.code };
        if matches!(code, KeyCode::Char('q') | KeyCode::Esc) {
            if self.screen != Screen::Install {
                return Ok(true);
            }
            if !self.cancelling() {
                self.prompt(Dialog::Cancel);
            }
            return Ok(false);
        }
        match self.screen {
            Screen::Modules => self.module_key(code),
            Screen::Packages => self.package_key(code),
            Screen::Review => match code {
                KeyCode::Char('b') => {
                    self.screen = Screen::Packages;
                    self.scroll = 0;
                }
                KeyCode::Enter => self.start(),
                _ => self.scroll_key(code),
            },
            Screen::Install => self.install_key(code),
            Screen::Summary => self.summary_key(code)?,
        }
        Ok(false)
    }

    fn module_key(&mut self, code: KeyCode) {
        let visible = self.visible_modules();
        match code {
            KeyCode::Char(' ') => {
                if let Some(module) = visible.get(self.module_cursor) {
                    if !self.selected.remove(module.id) {
                        self.selected.insert(module.id.into());
                    }
                    self.error = None;
                }
            }
            KeyCode::Char('a') => {
                self.selected = if self.selected.len() == self.modules.len() {
                    BTreeSet::new()
                } else {
                    self.modules.iter().map(|module| module.id.into()).collect()
                };
                self.error = None;
            }
            KeyCode::Char('d') => {
                self.selected = defaults(&self.modules, &self.state);
                self.error = None;
            }
            KeyCode::Char('/') => {
                self.searching = true;
                self.error = None;
            }
            KeyCode::Char('[') => self.scroll = self.scroll.saturating_sub(3),
            KeyCode::Char(']') => self.scroll = self.scroll.saturating_add(3),
            KeyCode::Enter if !self.selected.is_empty() => {
                if let Err(error) = self.prepare() {
                    self.error = Some(error.to_string());
                }
            }
            _ => {
                move_cursor(&mut self.module_cursor, visible.len(), code);
                self.scroll = 0;
            }
        }
    }

    fn package_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('b') if self.fixed.is_none() => {
                self.screen = Screen::Modules;
                self.error = None;
                self.scroll = 0;
            }
            KeyCode::Char('[') => self.scroll = self.scroll.saturating_sub(3),
            KeyCode::Char(']') => self.scroll = self.scroll.saturating_add(3),
            KeyCode::Enter => {
                self.error = self.review().err().map(|error| error.to_string());
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') => {
                let Some(id) = self.package_ids.get(self.package_cursor) else {
                    return;
                };
                let Some(action) = self
                    .plan
                    .actions
                    .iter_mut()
                    .find(|action| action.package_id == *id)
                else {
                    return;
                };
                if code == KeyCode::Char(' ') {
                    action.selected = !action.selected;
                } else {
                    let candidates = &self.plan.alternatives[*id];
                    let current = candidates
                        .iter()
                        .position(|candidate| {
                            candidate.manager == action.manager
                                && candidate.package_name == action.package_name
                        })
                        .unwrap_or(0);
                    let step = if code == KeyCode::Left {
                        candidates.len() - 1
                    } else {
                        1
                    };
                    let next = &candidates[(current + step) % candidates.len()];
                    action.manager = next.manager;
                    action.package_name.clone_from(&next.package_name);
                }
                self.overrides.insert(
                    action.package_id.clone(),
                    (action.manager, action.package_name.clone(), action.selected),
                );
                self.error = None;
            }
            _ => {
                move_cursor(&mut self.package_cursor, self.package_ids.len(), code);
                self.scroll = 0;
            }
        }
    }

    fn dialog_key(&mut self, code: KeyCode, area: Rect) {
        let dialog = self.dialog.as_mut().expect("dialog is open");
        match dialog {
            Dialog::Identity(_, input, _) => match code {
                KeyCode::Enter | KeyCode::Esc => {
                    if let Some(Dialog::Identity(_, input, reply)) = self.dialog.take() {
                        let identity = (code == KeyCode::Enter && !input.is_empty()).then(|| {
                            let mut value = Zeroizing::new(String::with_capacity(input.len() * 4));
                            value.extend(input.iter().copied());
                            value
                        });
                        let _ = reply.send(identity);
                    }
                }
                KeyCode::Backspace => {
                    if let Some(last) = input.last_mut() {
                        *last = '\0';
                    }
                    input.pop();
                }
                KeyCode::Char(ch) if !ch.is_control() && input.len() < 4096 => {
                    if input.capacity() == 0 {
                        input.reserve_exact(4096);
                    }
                    input.push(ch);
                }
                _ => {}
            },
            Dialog::Cancel => match code {
                KeyCode::Left | KeyCode::Right | KeyCode::Tab => self.dialog_cursor ^= 1,
                KeyCode::Esc => self.dialog = None,
                KeyCode::Enter => {
                    if self.dialog_cursor == 1 {
                        self.cancel();
                    }
                    self.dialog = None;
                }
                _ => {}
            },
            Dialog::Replacement { diff, .. } => match code {
                KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                    let step = if code == KeyCode::Left { 3 } else { 1 };
                    self.dialog_cursor = (self.dialog_cursor + step) % 4;
                }
                KeyCode::Esc => self.finish_replacement(ReviewDecision::Decline),
                KeyCode::Char('y') => self.finish_replacement(ReviewDecision::Approve),
                KeyCode::Char('m') => self.finish_replacement(ReviewDecision::MarkApplied),
                KeyCode::Enter => {
                    let decision = match self.dialog_cursor {
                        0 => ReviewDecision::Approve,
                        2 => ReviewDecision::MarkApplied,
                        3 => {
                            self.cancel();
                            ReviewDecision::Decline
                        }
                        _ => ReviewDecision::Decline,
                    };
                    self.finish_replacement(decision);
                }
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Char('k' | 'j')
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End => {
                    let max = view::diff_scroll_limit(area, diff);
                    self.dialog_scroll = self.dialog_scroll.min(max);
                    move_cursor(&mut self.dialog_scroll, max + 1, code);
                }
                _ => {}
            },
        }
    }

    fn finish_replacement(&mut self, decision: ReviewDecision) {
        if let Some(Dialog::Replacement { reply, .. }) = self.dialog.take() {
            let _ = reply.send(decision);
        }
    }

    fn cancel(&self) {
        if let Some(worker) = &self.worker {
            worker.cancel.store(true, Ordering::Release);
        }
    }

    fn scroll_key(&mut self, code: KeyCode) {
        let max = self
            .order
            .len()
            .max(self.plan.actions.len())
            .max(self.logs.len());
        move_cursor(&mut self.scroll, max, code);
        match code {
            KeyCode::Left => self.horizontal = self.horizontal.saturating_sub(8),
            KeyCode::Right => self.horizontal = self.horizontal.saturating_add(8),
            _ => {}
        }
    }

    fn log_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('v') => {
                self.verbose = !self.verbose;
                self.scroll = 0;
                self.horizontal = 0;
            }
            KeyCode::End => self.scroll = 0,
            KeyCode::Home => self.scroll = self.logs.len().saturating_sub(1),
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = (self.scroll + 1).min(self.logs.len().saturating_sub(1))
            }
            KeyCode::Down | KeyCode::Char('j') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::PageUp => {
                self.scroll = (self.scroll + 10).min(self.logs.len().saturating_sub(1))
            }
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            _ => self.scroll_key(code),
        }
    }

    fn install_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Tab => {
                self.show_logs = !self.show_logs;
                self.scroll = 0;
            }
            KeyCode::Char('v') if !self.show_logs => {
                self.show_logs = true;
                self.verbose = true;
                self.scroll = 0;
                self.horizontal = 0;
            }
            _ if self.show_logs => self.log_key(code),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(5),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(5),
            KeyCode::End => {
                self.follow_module = true;
                if let Some(index) = self
                    .order
                    .iter()
                    .position(|module| self.results[module.id].status == Status::Running)
                {
                    self.result_cursor = index;
                }
                self.scroll = 0;
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k') | KeyCode::Home => {
                self.follow_module = false;
                move_cursor(&mut self.result_cursor, self.order.len(), code);
                self.scroll = 0;
            }
            _ => {}
        }
    }

    fn summary_key(&mut self, code: KeyCode) -> Result<()> {
        match code {
            KeyCode::Char('r')
                if !self.cancelling()
                    && self
                        .results
                        .values()
                        .any(|result| result.status == Status::Failed) =>
            {
                let worker = self.worker.as_ref().expect("summary requires a worker");
                worker
                    .retry
                    .send(())
                    .map_err(|_| InstallError::Setup("could not retry installation".into()))?;
                for result in self
                    .results
                    .values_mut()
                    .filter(|result| result.status.retryable())
                {
                    result.status = Status::Pending;
                    result.detail.clear();
                }
                self.attempt_started = Instant::now();
                self.screen = Screen::Install;
                self.follow_module = true;
                self.show_logs = false;
                self.scroll = 0;
            }
            KeyCode::Char('v') if !self.show_logs => {
                self.show_logs = true;
                self.scroll = 0;
            }
            KeyCode::Char('b') if self.show_logs => {
                self.show_logs = false;
                self.scroll = 0;
            }
            _ if self.show_logs => self.log_key(code),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(5),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(5),
            _ => {
                move_cursor(&mut self.result_cursor, self.order.len(), code);
                self.scroll = 0;
            }
        }
        Ok(())
    }
}

fn defaults(modules: &[&ModuleSpec], state: &ModuleState) -> BTreeSet<String> {
    modules
        .iter()
        .filter(|module| module.default_selected && !state.contains(module.id))
        .map(|module| module.id.to_owned())
        .collect()
}

fn move_cursor(cursor: &mut usize, len: usize, code: KeyCode) {
    *cursor = match code {
        KeyCode::Up | KeyCode::Char('k') => cursor.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => *cursor + 1,
        KeyCode::PageUp => cursor.saturating_sub(10),
        KeyCode::PageDown => *cursor + 10,
        KeyCode::Home => 0,
        KeyCode::End => len,
        _ => *cursor,
    }
    .min(len.saturating_sub(1));
}

struct Session {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    active: bool,
    #[cfg(unix)]
    _interrupt: InterruptGuard,
    #[cfg(windows)]
    interrupt: Option<InterruptGuard>,
}

impl Session {
    fn new() -> Result<Self> {
        let mut session = Self {
            terminal: Terminal::new(CrosstermBackend::new(io::stdout()))?,
            active: false,
            #[cfg(unix)]
            _interrupt: InterruptGuard::new()?,
            #[cfg(windows)]
            interrupt: None,
        };
        session.resume()?;
        Ok(session)
    }

    fn resume(&mut self) -> Result<()> {
        terminal::enable_raw_mode()?;
        self.active = true;
        execute!(self.terminal.backend_mut(), EnterAlternateScreen)?;
        self.terminal.hide_cursor()?;
        self.terminal.clear()?;
        #[cfg(windows)]
        {
            self.interrupt = None;
        }
        Ok(())
    }

    fn yield_to_command(&mut self) -> Result<()> {
        #[cfg(windows)]
        {
            self.interrupt = Some(InterruptGuard::new()?);
        }
        self.suspend()
    }

    fn take_interrupt(&self) -> bool {
        #[cfg(unix)]
        {
            INTERRUPTED.swap(false, Ordering::Relaxed)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    fn suspend(&mut self) -> Result<()> {
        let raw = terminal::disable_raw_mode();
        let screen = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let cursor = self.terminal.show_cursor();
        self.active = raw.is_err() || screen.is_err() || cursor.is_err();
        raw?;
        screen?;
        cursor?;
        Ok(())
    }
}

#[cfg(unix)]
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
static INTERRUPT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
struct InterruptGuard {
    previous: libc::sigaction,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(unix)]
extern "C" fn handle_interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
impl InterruptGuard {
    fn new() -> io::Result<Self> {
        let lock = INTERRUPT_LOCK
            .try_lock()
            .map_err(|_| io::Error::other("another terminal session is active"))?;
        INTERRUPTED.store(false, Ordering::Relaxed);
        let mut previous = std::mem::MaybeUninit::uninit();
        // The handler only sets an atomic flag. The UI thread performs all cleanup.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handle_interrupt as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGINT, &action, previous.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                previous: previous.assume_init(),
                _lock: lock,
            })
        }
    }
}

#[cfg(unix)]
impl Drop for InterruptGuard {
    fn drop(&mut self) {
        unsafe {
            libc::sigaction(libc::SIGINT, &self.previous, std::ptr::null_mut());
        }
    }
}

#[cfg(windows)]
struct InterruptGuard;

#[cfg(windows)]
unsafe extern "system" fn handle_external_interrupt(event: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    i32::from(matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT))
}

#[cfg(windows)]
impl InterruptGuard {
    fn new() -> io::Result<Self> {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        if unsafe { SetConsoleCtrlHandler(Some(handle_external_interrupt), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self)
    }
}

#[cfg(windows)]
impl Drop for InterruptGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        unsafe { SetConsoleCtrlHandler(Some(handle_external_interrupt), 0) };
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.active {
            let _ = self.suspend();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_keeps_an_applied_step_and_its_backup_when_the_file_is_unchanged() {
        let mut result = ModuleResult {
            status: Status::Failed,
            detail: String::new(),
            steps: Vec::new(),
            active_steps: Vec::new(),
        };
        let file = "File .bashrc";
        result.record_step(
            file.into(),
            StepStatus::Applied,
            Some("Backup: saved".into()),
        );
        result.record_step(file.into(), StepStatus::Running, None);
        result.record_step(file.into(), StepStatus::Unchanged, None);

        assert!(result.active_steps.is_empty());
        assert_eq!(result.steps.len(), 1);
        assert!(result.steps[0].status == StepStatus::Applied);
        assert_eq!(result.steps[0].detail.as_deref(), Some("Backup: saved"));
    }
}
