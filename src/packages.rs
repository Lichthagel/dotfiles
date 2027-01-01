use std::collections::BTreeMap;
use std::env;
use std::io::{self, IsTerminal, Read, Write};
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(windows)]
use std::os::windows::io::AsHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{InstallError, Result};
use crate::model::{PackageManager, Platform};
use crate::platform::{current_home, current_scoop_root, package_manager_program};
use crate::registry::{ModuleSpec, Package};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub trait CommandRunner {
    fn available(&self, program: &str) -> bool;

    fn refresh(&self) -> Result<()> {
        Ok(())
    }

    fn run(
        &self,
        program: &str,
        args: &[String],
        env: &[(String, String)],
        stdin: Option<&[u8]>,
    ) -> Result<CommandOutput>;

    fn run_interactive(&self, program: &str, _args: &[String], _confirmation: &str) -> Result<i32> {
        Err(InstallError::Setup(format!(
            "{program} requires a terminal for interactive setup"
        )))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn available(&self, program: &str) -> bool {
        find_in_path(program)
    }

    fn run_interactive(&self, program: &str, args: &[String], confirmation: &str) -> Result<i32> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(InstallError::Setup(format!(
                "{program} requires a terminal for interactive setup"
            )));
        }
        {
            let mut stdout = io::stdout().lock();
            writeln!(stdout, "{confirmation} [y/N]").map_err(InstallError::Io)?;
            stdout.flush().map_err(InstallError::Io)?;
        }
        let mut answer = String::new();
        io::stdin()
            .read_line(&mut answer)
            .map_err(InstallError::Io)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Err(InstallError::Setup(
                "interactive login was not confirmed".into(),
            ));
        }
        let mut command = Command::new(program);
        command.args(args);
        if !io::stderr().is_terminal() {
            // Some commands write their interactive prompts to stderr.
            #[cfg(unix)]
            let terminal = io::stdout().as_fd().try_clone_to_owned();
            #[cfg(windows)]
            let terminal = io::stdout().as_handle().try_clone_to_owned();
            command.stderr(Stdio::from(terminal.map_err(InstallError::Io)?));
        }
        let status = command
            .status()
            .map_err(|error| InstallError::Setup(format!("could not run {program}: {error}")))?;
        Ok(status.code().unwrap_or(1))
    }

    fn run(
        &self,
        program: &str,
        args: &[String],
        environment: &[(String, String)],
        stdin: Option<&[u8]>,
    ) -> Result<CommandOutput> {
        Self::run_captured(program, args, environment, stdin, None)
    }
}

impl SystemCommandRunner {
    pub(crate) fn run_for_tui(
        program: &str,
        args: &[String],
        environment: &[(String, String)],
        stdin: Option<&[u8]>,
        attached: bool,
    ) -> Result<CommandOutput> {
        Self::run_captured(program, args, environment, stdin, Some(attached))
    }

    fn run_captured(
        program: &str,
        args: &[String],
        environment: &[(String, String)],
        stdin: Option<&[u8]>,
        tui_attached: Option<bool>,
    ) -> Result<CommandOutput> {
        #[cfg(windows)]
        let mut command = if program == "scoop" {
            let mut command = Command::new("cmd.exe");
            command.arg("/D").arg("/C").arg(program);
            command
        } else {
            Command::new(program)
        };
        #[cfg(not(windows))]
        let mut command = Command::new(program);
        command
            .args(args)
            .envs(environment.iter().cloned())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin.is_some() {
            command.stdin(Stdio::piped());
        } else if tui_attached == Some(false) {
            // While the TUI owns the terminal, only its event loop may read the keyboard.
            command.stdin(Stdio::null());
        }
        let mut child = command.spawn().map_err(|error| {
            InstallError::Package(format!("could not start {program}: {error}"))
        })?;
        if let Some(input) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(input).map_err(|error| {
                    InstallError::Package(format!("could not send input to {program}: {error}"))
                })?;
            }
        }
        if tui_attached == Some(true) {
            return std::thread::scope(|scope| {
                // Forward prompts immediately (including prompts without a trailing newline),
                // retaining output for package errors and the run0-to-sudo fallback.
                let stdout = child.stdout.take().expect("piped stdout");
                let stderr = child.stderr.take().expect("piped stderr");
                let out = scope.spawn(|| forward_output(stdout, io::stdout()));
                let err = scope.spawn(|| forward_output(stderr, io::stderr()));
                let status = child.wait()?;
                Ok(CommandOutput {
                    status: status.code().unwrap_or(1),
                    stdout: out.join().expect("stdout forwarding thread")?,
                    stderr: err.join().expect("stderr forwarding thread")?,
                })
            });
        }
        let output = child.wait_with_output().map_err(|error| {
            InstallError::Package(format!("could not wait for {program}: {error}"))
        })?;
        Ok(CommandOutput {
            status: output.status.code().unwrap_or(1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

fn forward_output(mut input: impl Read, mut terminal: impl Write) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let length = input.read(&mut buffer)?;
        if length == 0 {
            return Ok(output);
        }
        let chunk = &buffer[..length];
        output.extend_from_slice(chunk);
        // Keep draining if the display was disconnected so the child can exit normally.
        let _ = terminal.write_all(chunk).and_then(|_| terminal.flush());
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        let extension = path
            .extension()
            .map(|value| format!(".{}", value.to_string_lossy()).to_ascii_uppercase());
        let extensions = env::var("PATHEXT")
            .ok()
            .map(|value| {
                value
                    .split(';')
                    .map(str::to_ascii_uppercase)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec![".COM".into(), ".EXE".into(), ".BAT".into(), ".CMD".into()]);
        extension.is_some_and(|value| extensions.iter().any(|item| item == &value))
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

fn find_in_path(program: &str) -> bool {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return is_executable_file(path);
    }
    let Some(path_value) = env::var_os("PATH") else {
        return false;
    };
    for directory in env::split_paths(&path_value) {
        if is_executable_file(&directory.join(program)) {
            return true;
        }
        #[cfg(windows)]
        {
            let extensions = env::var("PATHEXT")
                .ok()
                .map(|value| {
                    value
                        .split(';')
                        .map(str::to_ascii_uppercase)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| {
                    vec![".COM".into(), ".EXE".into(), ".BAT".into(), ".CMD".into()]
                });
            if extensions.iter().any(|extension| {
                is_executable_file(&directory.join(format!("{program}{extension}")))
            }) {
                return true;
            }
        }
    }
    false
}

fn listed_exact_name(stdout: &[u8], package_name: &str) -> bool {
    String::from_utf8_lossy(stdout)
        .lines()
        .any(|line| line.split_whitespace().next() == Some(package_name))
}

fn run0_transient_service_denied(output: &CommandOutput) -> bool {
    [&output.stdout, &output.stderr].iter().any(|stream| {
        String::from_utf8_lossy(stream)
            .to_ascii_lowercase()
            .contains("failed to start transient service unit")
    })
}

fn package_not_found(manager: PackageManager, output: &CommandOutput) -> bool {
    let detail = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .to_ascii_lowercase();
    match manager {
        PackageManager::Apt => {
            detail.contains("unable to locate package")
                || detail.contains("has no installation candidate")
        }
        PackageManager::Dnf => {
            detail.contains("no match for argument")
                || detail.contains("unable to find a match")
                || (detail.contains("no package") && detail.contains("available"))
        }
        _ => false,
    }
}

fn installation_failure(
    manager: PackageManager,
    package_name: &str,
    output: CommandOutput,
) -> InstallError {
    let detail = String::from_utf8_lossy(&output.stderr);
    InstallError::Package(format!(
        "{} failed for {package_name}{}",
        manager.label(),
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}

pub trait ManagerAdapter {
    fn manager(&self) -> PackageManager;
    fn available(&self, runner: &dyn CommandRunner) -> bool;
    fn installed(&self, runner: &dyn CommandRunner, package_name: &str) -> Result<bool>;
    fn install(&self, runner: &dyn CommandRunner, package_name: &str) -> Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackageManagerAdapter {
    platform: Platform,
    manager: PackageManager,
}

impl PackageManagerAdapter {
    pub const fn new(platform: Platform, manager: PackageManager) -> Self {
        Self { platform, manager }
    }

    fn program(self) -> Result<&'static str> {
        package_manager_program(self.platform, self.manager).ok_or_else(|| {
            InstallError::Package(format!(
                "{} is not supported on {:?}",
                self.manager.label(),
                self.platform
            ))
        })
    }

    fn scoop_script() -> Option<PathBuf> {
        current_home().ok().map(|home| {
            current_scoop_root(&home)
                .join("apps")
                .join("scoop")
                .join("current")
                .join("bin")
                .join("scoop.ps1")
        })
    }

    fn scoop_command(
        self,
        runner: &dyn CommandRunner,
        args: &[String],
    ) -> Result<(String, Vec<String>)> {
        if runner.available("scoop") {
            return Ok(("scoop".into(), args.to_vec()));
        }
        if runner.available("pwsh") {
            if let Some(script) = Self::scoop_script().filter(|path| path.is_file()) {
                let mut command = vec![
                    "-NoProfile".into(),
                    "-File".into(),
                    script.to_string_lossy().into_owned(),
                ];
                command.extend(args.iter().cloned());
                return Ok(("pwsh".into(), command));
            }
        }
        Err(InstallError::Package("Scoop is not available".into()))
    }

    fn privilege_program(self, runner: &dyn CommandRunner) -> Result<&'static str> {
        if runner.available("run0") {
            Ok("run0")
        } else if runner.available("sudo") {
            Ok("sudo")
        } else {
            Err(InstallError::Package(format!(
                "{} requires run0 or sudo for package installation",
                self.manager.label()
            )))
        }
    }

    fn run_privileged(
        self,
        runner: &dyn CommandRunner,
        args: &[&str],
        operation: &str,
    ) -> Result<CommandOutput> {
        let privilege = self.privilege_program(runner)?;
        let args = args
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        let output = runner.run(privilege, &args, &[], None).map_err(|error| {
            error.with_context(|error| {
                InstallError::Package(format!(
                    "{} {operation} could not run: {error}",
                    self.manager.label()
                ))
            })
        })?;
        if privilege == "run0"
            && output.status != 0
            && runner.available("sudo")
            && run0_transient_service_denied(&output)
        {
            return runner.run("sudo", &args, &[], None).map_err(|error| {
                error.with_context(|error| {
                    InstallError::Package(format!(
                        "{} {operation} could not run: {error}",
                        self.manager.label()
                    ))
                })
            });
        }
        Ok(output)
    }

    fn run_privileged_success(
        self,
        runner: &dyn CommandRunner,
        args: &[&str],
        operation: &str,
    ) -> Result<()> {
        let output = self.run_privileged(runner, args, operation)?;
        if output.status == 0 {
            return Ok(());
        }
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(InstallError::Package(format!(
            "{} {operation} failed{}",
            self.manager.label(),
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        )))
    }

    fn install_privileged_package(
        self,
        runner: &dyn CommandRunner,
        args: &[&str],
        package_name: &str,
    ) -> Result<()> {
        let output = self.run_privileged(runner, args, "install package")?;
        if output.status == 0 {
            Ok(())
        } else {
            Err(installation_failure(self.manager, package_name, output))
        }
    }

    fn install_apt_mise(self, runner: &dyn CommandRunner) -> Result<()> {
        let output = self.run_privileged(
            runner,
            &["apt-get", "install", "-y", "mise"],
            "install mise",
        )?;
        if output.status == 0 {
            return Ok(());
        }
        if !package_not_found(PackageManager::Apt, &output) {
            return Err(installation_failure(self.manager, "mise", output));
        }

        self.run_privileged_success(
            runner,
            &["apt-get", "install", "-y", "extrepo"],
            "install extrepo",
        )?;
        self.run_privileged_success(
            runner,
            &["extrepo", "enable", "mise"],
            "enable the mise APT repository",
        )?;
        self.run_privileged_success(
            runner,
            &["apt-get", "update"],
            "refresh APT package metadata",
        )?;
        self.run_privileged_success(
            runner,
            &["apt-get", "install", "-y", "mise"],
            "install mise from the mise APT repository",
        )
    }

    fn rhel_major(runner: &dyn CommandRunner) -> Option<u32> {
        let output = runner
            .run("rpm", &["-E".into(), "%{?rhel}".into()], &[], None)
            .ok()?;
        if output.status != 0 {
            return None;
        }
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }

    fn install_dnf_mise(self, runner: &dyn CommandRunner) -> Result<()> {
        let output =
            self.run_privileged(runner, &["dnf", "install", "-y", "mise"], "install mise")?;
        if output.status == 0 {
            return Ok(());
        }
        if !package_not_found(PackageManager::Dnf, &output) {
            return Err(installation_failure(self.manager, "mise", output));
        }

        match Self::rhel_major(runner) {
            Some(8) => {
                self.run_privileged_success(
                    runner,
                    &["dnf", "install", "-y", "yum-utils"],
                    "install yum-utils",
                )?;
                self.run_privileged_success(
                    runner,
                    &[
                        "yum-config-manager",
                        "--add-repo",
                        "https://mise.jdx.dev/rpm/mise.repo",
                    ],
                    "enable the mise RPM repository",
                )?;
            }
            release => {
                let plugin_package = if runner.available("dnf5") {
                    "dnf5-plugins"
                } else {
                    "dnf-plugins-core"
                };
                self.run_privileged_success(
                    runner,
                    &["dnf", "install", "-y", plugin_package],
                    "install the DNF COPR plugin",
                )?;
                if release == Some(9) {
                    self.run_privileged_success(
                        runner,
                        &[
                            "dnf",
                            "copr",
                            "enable",
                            "-y",
                            "jdxcode/mise",
                            "centos-stream+epel-next-9",
                        ],
                        "enable the mise COPR repository",
                    )?;
                } else {
                    self.run_privileged_success(
                        runner,
                        &["dnf", "copr", "enable", "-y", "jdxcode/mise"],
                        "enable the mise COPR repository",
                    )?;
                }
            }
        }
        self.run_privileged_success(
            runner,
            &["dnf", "install", "-y", "mise"],
            "install mise from the mise repository",
        )
    }

    fn query(self, runner: &dyn CommandRunner, args: &[String]) -> Result<CommandOutput> {
        if self.manager == PackageManager::Scoop {
            let (program, command_args) = self.scoop_command(runner, args)?;
            return runner.run(&program, &command_args, &[], None);
        }
        let program = match self.manager {
            PackageManager::Apt => "dpkg-query",
            PackageManager::Dnf => "rpm",
            PackageManager::Pacman => "pacman",
            PackageManager::Brew => "brew",
            PackageManager::Mise => "mise",
            PackageManager::Winget => "winget",
            PackageManager::Scoop => "scoop",
        };
        runner.run(program, args, &[], None)
    }
}

impl ManagerAdapter for PackageManagerAdapter {
    fn manager(&self) -> PackageManager {
        self.manager
    }

    fn available(&self, runner: &dyn CommandRunner) -> bool {
        if self.manager == PackageManager::Scoop {
            return runner.available("scoop")
                || (runner.available("pwsh")
                    && Self::scoop_script().is_some_and(|path| path.is_file()));
        }
        self.program()
            .map(|program| runner.available(program))
            .unwrap_or(false)
    }

    fn installed(&self, runner: &dyn CommandRunner, package_name: &str) -> Result<bool> {
        let args = match self.manager {
            PackageManager::Apt => vec!["-W".into(), "-f=${Status}".into(), package_name.into()],
            PackageManager::Dnf => vec!["-q".into(), package_name.into()],
            PackageManager::Pacman => vec!["-Q".into(), package_name.into()],
            PackageManager::Brew => vec!["list".into(), "--versions".into(), package_name.into()],
            PackageManager::Mise => vec!["list".into()],
            PackageManager::Winget => vec![
                "list".into(),
                "--id".into(),
                package_name.into(),
                "--exact".into(),
                "--accept-source-agreements".into(),
            ],
            PackageManager::Scoop => vec!["list".into()],
        };
        let output = self.query(runner, &args)?;
        if output.status == 0 {
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Ok(match self.manager {
                PackageManager::Apt => stdout.contains("install ok installed"),
                PackageManager::Dnf | PackageManager::Pacman => true,
                PackageManager::Brew | PackageManager::Winget => {
                    stdout.lines().any(|line| line.contains(package_name))
                }
                PackageManager::Mise | PackageManager::Scoop => {
                    listed_exact_name(&output.stdout, package_name)
                }
            });
        }
        Ok(false)
    }

    fn install(&self, runner: &dyn CommandRunner, package_name: &str) -> Result<()> {
        self.program()?;
        if package_name == "mise" {
            match self.manager {
                PackageManager::Apt => return self.install_apt_mise(runner),
                PackageManager::Dnf => return self.install_dnf_mise(runner),
                _ => {}
            }
        }
        let (program, args): (String, Vec<String>) = match self.manager {
            PackageManager::Apt => {
                return self.install_privileged_package(
                    runner,
                    &["apt-get", "install", "-y", package_name],
                    package_name,
                )
            }
            PackageManager::Dnf => {
                return self.install_privileged_package(
                    runner,
                    &["dnf", "install", "-y", package_name],
                    package_name,
                )
            }
            PackageManager::Pacman => {
                return self.install_privileged_package(
                    runner,
                    &["pacman", "-S", "--needed", "--noconfirm", package_name],
                    package_name,
                )
            }
            PackageManager::Brew => ("brew".into(), vec!["install".into(), package_name.into()]),
            PackageManager::Mise => (
                "mise".into(),
                vec!["use".into(), "--global".into(), package_name.into()],
            ),
            PackageManager::Winget => (
                "winget".into(),
                vec![
                    "install".into(),
                    "--id".into(),
                    package_name.into(),
                    "--exact".into(),
                    "--accept-source-agreements".into(),
                    "--accept-package-agreements".into(),
                ],
            ),
            PackageManager::Scoop => {
                self.scoop_command(runner, &["install".into(), package_name.into()])?
            }
        };
        let output = runner.run(&program, &args, &[], None)?;
        if output.status != 0 {
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(InstallError::Package(format!(
                "{} failed for {package_name}{}",
                self.manager.label(),
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageAction {
    pub package_id: String,
    pub module: String,
    pub manager: PackageManager,
    pub package_name: String,
    pub selected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageCandidate {
    pub manager: PackageManager,
    pub package_name: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PackagePlan {
    pub actions: Vec<PackageAction>,
    pub alternatives: BTreeMap<String, Vec<PackageCandidate>>,
}

impl PackagePlan {
    pub fn actions(&self) -> &[PackageAction] {
        &self.actions
    }

    pub fn actions_mut(&mut self) -> &mut [PackageAction] {
        &mut self.actions
    }
}

pub fn build_package_plan(
    runner: &dyn CommandRunner,
    platform: Platform,
    modules: &[&ModuleSpec],
    noninteractive: bool,
) -> Result<PackagePlan> {
    build_package_plan_with_providers(
        runner,
        platform,
        modules,
        crate::registry::modules(),
        noninteractive,
    )
}

pub fn build_package_plan_with_providers(
    runner: &dyn CommandRunner,
    platform: Platform,
    modules: &[&ModuleSpec],
    provider_catalog: &[ModuleSpec],
    _noninteractive: bool,
) -> Result<PackagePlan> {
    let mut packages_by_id = BTreeMap::<&str, Vec<(&str, &Package)>>::new();
    for module in modules {
        for package in module.packages.iter().filter(|package| {
            package
                .sources
                .iter()
                .any(|source| source.manager.is_supported_on(platform))
        }) {
            packages_by_id
                .entry(package.id)
                .or_default()
                .push((module.id, package));
        }
    }

    let mut alternatives = BTreeMap::new();
    let mut actions = Vec::new();
    for (package_id, packages) in packages_by_id {
        if packages.iter().any(|(_, package)| {
            package
                .command
                .is_some_and(|command| runner.available(command))
        }) {
            continue;
        }
        let mut candidates = Vec::new();
        for source in packages
            .iter()
            .flat_map(|(_, package)| package.sources)
            .filter(|source| source.manager.is_supported_on(platform))
        {
            let available = PackageManagerAdapter::new(platform, source.manager).available(runner);
            let provided = modules.iter().any(|module| {
                module.supports(platform)
                    && module.provides == Some(source.manager)
                    && packages.iter().all(|(owner, _)| *owner != module.id)
            });
            let candidate = PackageCandidate {
                manager: source.manager,
                package_name: source.name.to_owned(),
            };
            if (available || provided) && !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
        if candidates.is_empty() {
            let supported = PackageManager::priority(platform)
                .iter()
                .map(|manager| manager.label())
                .collect::<Vec<_>>()
                .join(", ");
            let providers = provider_catalog
                .iter()
                .filter(|module| {
                    module.supports(platform)
                        && module.provides.is_some_and(|manager| {
                            packages.iter().any(|(_, package)| {
                                package
                                    .sources
                                    .iter()
                                    .any(|source| source.manager == manager)
                            })
                        })
                })
                .map(|module| module.id)
                .collect::<Vec<_>>();
            let provider_hint = if providers.is_empty() {
                String::new()
            } else {
                format!(
                    "; explicitly select one of its provider modules ({}) in the module checklist or with --modules",
                    providers.join(", ")
                )
            };
            return Err(InstallError::Package(format!(
                "no supported package manager is available for {package_id}; supported managers: {supported}{provider_hint}"
            )));
        }
        let installed = candidates.iter().try_fold(false, |installed, candidate| {
            let adapter = PackageManagerAdapter::new(platform, candidate.manager);
            if installed || !adapter.available(runner) {
                return Ok(installed);
            }
            adapter.installed(runner, &candidate.package_name)
        })?;
        alternatives.insert(package_id.to_owned(), candidates.clone());
        if installed {
            continue;
        }
        let selected = PackageManager::priority(platform)
            .iter()
            .find_map(|manager| {
                candidates
                    .iter()
                    .find(|candidate| candidate.manager == *manager)
            })
            .ok_or_else(|| {
                InstallError::Package(format!(
                    "no prioritized package manager is available for {package_id}"
                ))
            })?;
        actions.push(PackageAction {
            package_id: package_id.to_owned(),
            module: packages[0].0.to_owned(),
            manager: selected.manager,
            package_name: selected.package_name.clone(),
            selected: true,
        });
    }
    Ok(PackagePlan {
        actions,
        alternatives,
    })
}

pub fn install_package(
    runner: &dyn CommandRunner,
    platform: Platform,
    action: &PackageAction,
) -> Result<()> {
    let adapter = PackageManagerAdapter::new(platform, action.manager);
    adapter.install(runner, &action.package_name)
}

impl PackageManager {
    pub const fn is_supported_on(self, platform: Platform) -> bool {
        matches!(
            (platform, self),
            (
                Platform::Linux,
                Self::Apt | Self::Dnf | Self::Pacman | Self::Brew | Self::Mise
            ) | (
                Platform::Windows,
                Self::Winget | Self::Scoop | Self::Brew | Self::Mise
            )
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Apt => "apt",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Brew => "brew",
            Self::Mise => "mise",
            Self::Winget => "winget",
            Self::Scoop => "scoop",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_runner_captures_command_output() {
        let (program, args) = if cfg!(windows) {
            ("cmd", vec!["/C".into(), "echo output".into()])
        } else {
            ("sh", vec!["-c".into(), "printf output".into()])
        };
        let output = SystemCommandRunner
            .run(program, &args, &[], None)
            .expect("command output");

        assert_eq!(output.status, 0);
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "output");
        assert!(output.stderr.is_empty());
    }

    #[test]
    fn manager_support_matches_platforms() {
        assert!(PackageManager::Apt.is_supported_on(Platform::Linux));
        assert!(!PackageManager::Apt.is_supported_on(Platform::Windows));
        assert!(PackageManager::Winget.is_supported_on(Platform::Windows));
        assert!(!PackageManager::Winget.is_supported_on(Platform::Linux));
    }
}
