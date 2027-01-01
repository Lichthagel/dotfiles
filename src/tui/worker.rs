use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use zeroize::Zeroizing;

use crate::cli::{TerminalIo, TerminalKey};
use crate::engine::{
    applied_modules, apply_module, apply_package, InstallContext, ModuleOptions, StepStatus,
};
use crate::error::{InstallError, Result};
use crate::file_review::ReviewDecision;
use crate::model::{PackageManager, Platform};
use crate::packages::{
    CommandOutput, CommandRunner, ManagerAdapter, PackageManagerAdapter, PackagePlan,
    SystemCommandRunner,
};
use crate::platform::{default_platform_ops, SystemTimestamp};
use crate::registry::{self, ModuleSpec};
use crate::secrets::IdentitySession;
use crate::setup::http::CurlHttpClient;
use crate::state::StateStore;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Pending,
    Running,
    Succeeded,
    Failed,
    Blocked,
    Skipped,
    Cancelled,
}

impl Status {
    pub(super) fn retryable(self) -> bool {
        matches!(self, Self::Failed | Self::Blocked)
    }
}

pub(super) enum Update {
    Module(&'static str, Status, String),
    Log(bool, String),
    Step(&'static str, String, StepStatus, Option<String>),
    Identity(&'static str, Sender<Option<Zeroizing<String>>>),
    Replacement(&'static str, String, Vec<String>, Sender<ReviewDecision>),
    Suspend(String, Sender<()>),
    Resume,
    Finished,
    Fatal(InstallError),
}

pub(super) struct Job {
    pub platform: Platform,
    pub yes: bool,
    pub order: Vec<&'static ModuleSpec>,
    pub packages: PackagePlan,
}

pub(super) struct Worker {
    pub updates: Receiver<Update>,
    pub retry: Sender<()>,
    pub cancel: Arc<AtomicBool>,
    pub thread: std::thread::JoinHandle<()>,
}

impl Job {
    pub(super) fn start(self) -> Worker {
        let (send, updates) = mpsc::channel();
        let (retry, requests) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let thread = std::thread::spawn(move || {
            if let Err(error) = self.run(&send, &requests, &cancelled) {
                let _ = send.send(Update::Fatal(error));
            }
        });
        Worker {
            updates,
            retry,
            cancel,
            thread,
        }
    }

    fn run(
        &self,
        updates: &Sender<Update>,
        retry: &Receiver<()>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let platform = default_platform_ops()?;
        let mut state = StateStore::open(platform.as_ref())?;
        let mut applied = applied_modules(registry::modules(), self.platform, &state);
        let mut identities = IdentitySession::default();
        let http = CurlHttpClient::new();
        let mut statuses = BTreeMap::new();
        let mut handled = BTreeSet::new();
        let providers = self
            .packages
            .actions()
            .iter()
            .filter(|action| action.selected && !self.manager_available(action.manager))
            .filter_map(|action| {
                self.order
                    .iter()
                    .find(|module| module.provides == Some(action.manager))
                    .map(|module| (action.manager, module.id))
            })
            .collect::<HashMap<_, _>>();

        'attempt: loop {
            let mut failed_packages = BTreeSet::new();
            for module in &self.order {
                if statuses.contains_key(module.id) {
                    continue;
                }
                if cancel.load(Ordering::Acquire) {
                    report(
                        updates,
                        &mut statuses,
                        module.id,
                        Status::Cancelled,
                        "Not started".into(),
                    )?;
                    continue;
                }
                let actions = || {
                    self.packages
                        .actions()
                        .iter()
                        .filter(|action| owns_package(module, &action.package_id))
                };
                let prerequisites = module
                    .requires
                    .iter()
                    .copied()
                    .chain(
                        actions()
                            .filter(|action| {
                                action.selected && !handled.contains(action.package_id.as_str())
                            })
                            .filter_map(|action| providers.get(&action.manager).copied()),
                    )
                    .filter(|dependency| *dependency != module.id);
                if let Some((id, status)) = prerequisites
                    .filter_map(|id| statuses.get(id).map(|status| (id, *status)))
                    .find(|(_, status)| *status != Status::Succeeded)
                {
                    let outcome = if status.retryable() {
                        Status::Blocked
                    } else {
                        Status::Skipped
                    };
                    report(
                        updates,
                        &mut statuses,
                        module.id,
                        outcome,
                        format!("Prerequisite {id} did not complete"),
                    )?;
                    continue;
                }
                if let Some(action) =
                    actions().find(|action| failed_packages.contains(action.package_id.as_str()))
                {
                    report(
                        updates,
                        &mut statuses,
                        module.id,
                        Status::Blocked,
                        format!("Required package {} failed", action.package_id),
                    )?;
                    continue;
                }

                // Shell integration gates individual files. Apply the rest now and retry
                // incomplete mappings if their prerequisite succeeds on a later attempt.
                let pending_mapping = module
                    .mappings
                    .iter()
                    .filter(|mapping| mapping.platform == self.platform)
                    .flat_map(|mapping| mapping.requires.iter().copied())
                    .find(|id| {
                        !applied.iter().any(|applied| applied == id)
                            && statuses.get(id).is_some_and(|status| status.retryable())
                    });
                let started = Instant::now();
                report(
                    updates,
                    &mut statuses,
                    module.id,
                    Status::Running,
                    String::new(),
                )?;
                let terminal = WorkerTerminal {
                    module: module.id,
                    updates,
                    cancel,
                };
                let runner = InstallRunner {
                    terminal: &terminal,
                    package: true,
                };
                let report_step = |label, status, detail| {
                    let _ = send(updates, Update::Step(module.id, label, status, detail));
                };
                let result = (|| {
                    for package in module.packages.iter().filter(|package| {
                        package
                            .sources
                            .iter()
                            .any(|source| source.manager.is_supported_on(self.platform))
                            && !actions().any(|action| action.package_id == package.id)
                    }) {
                        report_step(
                            format!("Package {}", package.id),
                            StepStatus::Unchanged,
                            Some("Already installed".into()),
                        );
                    }
                    for action in actions() {
                        terminal.checkpoint()?;
                        let label = format!(
                            "Package {} via {}",
                            action.package_id,
                            action.manager.label()
                        );
                        if handled.contains(action.package_id.as_str()) {
                            continue;
                        }
                        if action.selected {
                            report_step(label.clone(), StepStatus::Running, None);
                            terminal.log(
                                false,
                                format!(
                                    "Installing {} via {}",
                                    action.package_id,
                                    action.manager.label()
                                ),
                            )?;
                        }
                        // Retry probes for packages left behind by a partially successful command.
                        match apply_package(
                            action,
                            &self.order,
                            self.platform,
                            true,
                            &runner,
                            &mut terminal.clone(),
                        ) {
                            Ok(status) => report_step(label, status, None),
                            Err(error) => {
                                failed_packages.insert(action.package_id.as_str());
                                return Err(error);
                            }
                        }
                        handled.insert(action.package_id.as_str());
                    }
                    terminal.log(false, format!("Configuring {}", module.id))?;
                    let runner = InstallRunner {
                        terminal: &terminal,
                        package: false,
                    };
                    apply_module(
                        module,
                        &mut InstallContext {
                            platform: platform.as_ref(),
                            runner: &runner,
                            http: &http,
                            terminal: &mut terminal.clone(),
                            timestamp: &SystemTimestamp,
                        },
                        &mut state,
                        &mut applied,
                        ModuleOptions {
                            yes: self.yes,
                            identity: Some(&mut identities),
                            report: Some(&report_step),
                            pending_mappings: pending_mapping.is_some(),
                        },
                    )
                })();
                let (status, detail) = match (result, pending_mapping) {
                    (Ok(_), Some(prerequisite)) => (
                        Status::Blocked,
                        format!("Remaining configuration requires {prerequisite}"),
                    ),
                    (Ok(true), None) => (Status::Succeeded, "Configuration applied".into()),
                    (Ok(false), None) => (
                        Status::Skipped,
                        "Configuration partially applied (file replacement skipped)".into(),
                    ),
                    (Err(InstallError::Cancelled), _) => {
                        (Status::Cancelled, "Stopped between operations".into())
                    }
                    (Err(error), _) => (Status::Failed, error.to_string()),
                };
                report(
                    updates,
                    &mut statuses,
                    module.id,
                    status,
                    format!("{detail} ({:.1}s)", started.elapsed().as_secs_f32()),
                )?;
            }
            send(updates, Update::Finished)?;
            if retry.recv().is_err() {
                break 'attempt;
            }
            statuses.retain(|_, status| !status.retryable());
        }
        Ok(())
    }

    fn manager_available(&self, manager: PackageManager) -> bool {
        PackageManagerAdapter::new(self.platform, manager).available(&SystemCommandRunner)
    }
}

pub(super) fn owns_package(module: &ModuleSpec, id: &str) -> bool {
    module.packages.iter().any(|package| package.id == id)
}

fn send(updates: &Sender<Update>, update: Update) -> Result<()> {
    updates.send(update).map_err(|_| InstallError::Cancelled)
}

fn report(
    updates: &Sender<Update>,
    statuses: &mut BTreeMap<&'static str, Status>,
    module: &'static str,
    status: Status,
    detail: String,
) -> Result<()> {
    statuses.insert(module, status);
    send(updates, Update::Module(module, status, detail))
}

#[derive(Clone, Copy)]
struct WorkerTerminal<'a> {
    module: &'static str,
    updates: &'a Sender<Update>,
    cancel: &'a AtomicBool,
}

impl WorkerTerminal<'_> {
    fn ask<T>(&self, update: impl FnOnce(Sender<T>) -> Update) -> Result<T> {
        self.checkpoint()?;
        let (reply, response) = mpsc::channel();
        send(self.updates, update(reply))?;
        let value = response.recv().map_err(|_| InstallError::Cancelled)?;
        self.checkpoint()?;
        Ok(value)
    }

    fn log(&self, verbose: bool, line: String) -> Result<()> {
        send(self.updates, Update::Log(verbose, line))
    }

    fn external<T>(&self, program: &str, run: impl FnOnce() -> Result<T>) -> Result<T> {
        self.ask(|reply| Update::Suspend(format!("{} · running {program}", self.module), reply))?;
        let result = run();
        send(self.updates, Update::Resume)?;
        result
    }
}

impl TerminalIo for WorkerTerminal<'_> {
    fn is_interactive(&self) -> bool {
        true
    }

    fn checkpoint(&self) -> Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(InstallError::Cancelled);
        }
        Ok(())
    }

    fn review_replacement(
        &mut self,
        path: &str,
        diff: &[String],
    ) -> Result<Option<ReviewDecision>> {
        self.ask(|reply| Update::Replacement(self.module, path.into(), diff.to_vec(), reply))
            .map(Some)
    }

    fn read_key(&mut self) -> Result<TerminalKey> {
        Err(InstallError::Usage(
            "unexpected installer keyboard prompt".into(),
        ))
    }

    fn read_secret(&mut self, _prompt: &str) -> Result<Option<Zeroizing<String>>> {
        self.ask(|reply| Update::Identity(self.module, reply))
    }

    fn clear(&mut self) -> Result<()> {
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> Result<()> {
        self.log(line.starts_with("unchanged:"), line.into())
    }
}

struct InstallRunner<'a> {
    terminal: &'a WorkerTerminal<'a>,
    package: bool,
}

impl CommandRunner for InstallRunner<'_> {
    fn available(&self, program: &str) -> bool {
        SystemCommandRunner.available(program)
    }

    fn refresh(&self) -> Result<()> {
        SystemCommandRunner.refresh()
    }

    fn run(
        &self,
        program: &str,
        args: &[String],
        env: &[(String, String)],
        stdin: Option<&[u8]>,
    ) -> Result<CommandOutput> {
        self.terminal.checkpoint()?;
        let attached = matches!(program, "sudo" | "run0");
        let run = || SystemCommandRunner::run_for_tui(program, args, env, stdin, attached);
        let output = if attached {
            self.terminal.external(program, run)?
        } else {
            run()?
        };
        // Setup commands may accept or return credentials. Only package operations enter the log.
        if self.package && env.is_empty() && stdin.is_none() {
            for stream in [&output.stdout, &output.stderr] {
                for line in String::from_utf8_lossy(stream)
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                {
                    self.terminal.log(true, line.into())?;
                }
            }
        }
        Ok(output)
    }

    fn run_interactive(&self, program: &str, args: &[String], confirmation: &str) -> Result<i32> {
        self.terminal.external(program, || {
            SystemCommandRunner.run_interactive(program, args, confirmation)
        })
    }
}
