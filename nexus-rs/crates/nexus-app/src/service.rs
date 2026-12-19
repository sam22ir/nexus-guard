//! The login service: a per-user job that runs `nexus serve` when the user logs in, so agents
//! keep working with the control panel closed. The job is a systemd user unit (Linux), a
//! launchd agent (macOS) or a scheduled task with a log-on trigger (Windows). It runs this
//! same program (`nexus serve`), because the macOS keychain access list is tied to one binary.
//!
//! Three layers, so most of it is tested without systemd, launchd or Task Scheduler:
//!
//! - **Generators** ([`systemd_unit`], [`launchd_plist`], [`windows_task_xml`]): pure
//!   functions from a [`ServiceSpec`] to the file's text. Paths are quoted or escaped for
//!   each format (a program path with a space, `%`, `$` or `&` in it must work).
//! - **[`SystemService`]**: writes the file under a home folder it is given and drives the
//!   service manager through a [`CommandRunner`]. Tests use a fake runner and a temp home.
//! - **[`ServiceControl`]**: what the panel calls. The real one is [`SystemService`] over the
//!   real [`SystemRunner`]; tests and `--demo` use a fake.
//!
//! Nothing here reads the environment: [`ServiceEnv`] is built once, by the code that builds
//! the real backend. No access token or other secret is ever part of a service file or a
//! command line: the server reads its own `local-server.json`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use nexus_core::fsutil::atomic_write;

use crate::guard;

/// The systemd unit's name (without `.service`).
pub const UNIT_NAME: &str = "nexus-guard";
/// The launchd label, which is also the plist's file name.
pub const LAUNCHD_LABEL: &str = "com.nexusguard.serve";
/// The Windows scheduled task's name.
pub const WINDOWS_TASK: &str = "Nexus Guard server";

pub use nexus_core::config_dir::Platform;

/// What the service runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSpec {
    /// The `nexus` program. The service runs `<exe> serve`.
    pub exe: PathBuf,
    /// `NEXUS_CONFIG_DIR`, only when the panel itself was started with one, so the service
    /// uses the same folder. `None` in normal use.
    pub config_dir: Option<PathBuf>,
    /// Where launchd writes the server's output (macOS only).
    pub log_file: PathBuf,
    /// `DOMAIN\user` for the scheduled task (Windows only). `None` leaves it to the task
    /// scheduler (the user who creates the task).
    pub windows_user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    /// A path that cannot be written into a service file: a line break or control
    /// character in it, or, for the Windows task that has to start `cmd`, a `%` (`cmd`
    /// expands `%NAME%` even inside quotes, so the path would turn into something else).
    BadPath,
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The program's or config folder's path contains a line break or control character (or, on Windows, a percent sign), so it cannot be set up as a login service.")
    }
}

impl std::error::Error for ServiceError {}

fn plain_path(path: &Path) -> Result<String, ServiceError> {
    let text = path.to_string_lossy().into_owned();
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(ServiceError::BadPath);
    }
    Ok(text)
}

// ---- systemd ---------------------------------------------------------------------------

/// Escape for inside double quotes in a unit file: `\` and `"` get a backslash and `%` is
/// doubled (unit specifiers, expanded in every setting). `$` is doubled too when
/// `variables` is set, which is right in `ExecStart=` (where `$NAME` expands) and wrong in
/// `Environment=`, where `$` has no special meaning and `$$` would be kept as two.
fn systemd_escape(text: &str, variables: bool) -> String {
    text.chars()
        .flat_map(|c| match c {
            '\\' => vec!['\\', '\\'],
            '"' => vec!['\\', '"'],
            '%' => vec!['%', '%'],
            '$' if variables => vec!['$', '$'],
            other => vec![other],
        })
        .collect()
}

/// One word of an `ExecStart=` line: quoted only when it needs to be.
fn systemd_word(text: &str) -> String {
    let escaped = systemd_escape(text, true);
    let needs_quotes = text.is_empty()
        || text
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';'));
    if needs_quotes {
        format!("\"{escaped}\"")
    } else {
        escaped
    }
}

pub fn systemd_unit(spec: &ServiceSpec) -> Result<String, ServiceError> {
    let exe = plain_path(&spec.exe)?;
    let mut unit = String::new();
    unit.push_str("[Unit]\n");
    unit.push_str("Description=Nexus: the local MCP server for your coding agents\n");
    unit.push_str("\n[Service]\n");
    unit.push_str("Type=simple\n");
    let _ = writeln!(unit, "ExecStart={} serve", systemd_word(&exe));
    if let Some(dir) = &spec.config_dir {
        let assignment = format!("NEXUS_CONFIG_DIR={}", plain_path(dir)?);
        // The whole assignment is one quoted word. `$` is left alone: it means nothing here.
        let _ = writeln!(
            unit,
            "Environment=\"{}\"",
            systemd_escape(&assignment, false)
        );
    }
    unit.push_str("Restart=on-failure\n");
    unit.push_str("RestartSec=5\n");
    unit.push_str("NoNewPrivileges=yes\n");
    unit.push_str("\n[Install]\n");
    unit.push_str("WantedBy=default.target\n");
    Ok(unit)
}

// ---- launchd ---------------------------------------------------------------------------

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

pub fn launchd_plist(spec: &ServiceSpec) -> Result<String, ServiceError> {
    let exe = xml_escape(&plain_path(&spec.exe)?);
    let log = xml_escape(&plain_path(&spec.log_file)?);
    let mut plist = String::new();
    plist.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    plist.push_str("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n");
    plist.push_str("<plist version=\"1.0\">\n<dict>\n");
    let _ = writeln!(
        plist,
        "  <key>Label</key>\n  <string>{LAUNCHD_LABEL}</string>"
    );
    let _ = writeln!(
        plist,
        "  <key>ProgramArguments</key>\n  <array>\n    <string>{exe}</string>\n    <string>serve</string>\n  </array>"
    );
    if let Some(dir) = &spec.config_dir {
        let dir = xml_escape(&plain_path(dir)?);
        let _ = writeln!(
            plist,
            "  <key>EnvironmentVariables</key>\n  <dict>\n    <key>NEXUS_CONFIG_DIR</key>\n    <string>{dir}</string>\n  </dict>"
        );
    }
    plist.push_str("  <key>RunAtLoad</key>\n  <true/>\n");
    plist.push_str("  <key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n");
    plist.push_str("  <key>ProcessType</key>\n  <string>Background</string>\n");
    let _ = writeln!(
        plist,
        "  <key>StandardOutPath</key>\n  <string>{log}</string>"
    );
    let _ = writeln!(
        plist,
        "  <key>StandardErrorPath</key>\n  <string>{log}</string>"
    );
    plist.push_str("</dict>\n</plist>\n");
    Ok(plist)
}

// ---- Windows ---------------------------------------------------------------------------

pub fn windows_task_xml(spec: &ServiceSpec) -> Result<String, ServiceError> {
    let exe = plain_path(&spec.exe)?;
    // With a config folder to pass on, the task starts `cmd /c "set X=Y && "exe" serve"`:
    // a task action has no environment of its own. `cmd` expands `%NAME%` even inside
    // quotes and nothing escapes that reliably, so a `%` in either path is refused (without
    // a config folder the program is started directly and a `%` is fine).
    let (command, arguments) = match &spec.config_dir {
        None => (exe.clone(), "serve".to_string()),
        Some(dir) => {
            let dir = plain_path(dir)?;
            if dir.contains('%') || exe.contains('%') {
                return Err(ServiceError::BadPath);
            }
            (
                "cmd.exe".to_string(),
                format!("/c \"set \"NEXUS_CONFIG_DIR={dir}\" && \"{exe}\" serve\""),
            )
        }
    };
    let user = spec
        .windows_user
        .as_deref()
        .map(|u| format!("      <UserId>{}</UserId>\n", xml_escape(u)))
        .unwrap_or_default();
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n");
    xml.push_str(
        "<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n",
    );
    xml.push_str("  <RegistrationInfo>\n    <Description>Nexus: the local MCP server for your coding agents</Description>\n  </RegistrationInfo>\n");
    let _ = writeln!(
        xml,
        "  <Triggers>\n    <LogonTrigger>\n      <Enabled>true</Enabled>\n{user}    </LogonTrigger>\n  </Triggers>"
    );
    let principal_user = user.replace("      <UserId>", "    <UserId>");
    let _ = writeln!(
        xml,
        "  <Principals>\n    <Principal id=\"Author\">\n{principal_user}      <LogonType>InteractiveToken</LogonType>\n      <RunLevel>LeastPrivilege</RunLevel>\n    </Principal>\n  </Principals>"
    );
    xml.push_str("  <Settings>\n");
    for line in [
        "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
        "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
        "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
        "<AllowHardTerminate>true</AllowHardTerminate>",
        "<StartWhenAvailable>true</StartWhenAvailable>",
        "<AllowStartOnDemand>true</AllowStartOnDemand>",
        "<Enabled>true</Enabled>",
        "<Hidden>false</Hidden>",
        "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
        "<Priority>7</Priority>",
        "<RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>",
    ] {
        let _ = writeln!(xml, "    {line}");
    }
    xml.push_str("  </Settings>\n");
    let _ = writeln!(
        xml,
        "  <Actions Context=\"Author\">\n    <Exec>\n      <Command>{}</Command>\n      <Arguments>{}</Arguments>\n    </Exec>\n  </Actions>",
        xml_escape(&command),
        xml_escape(&arguments)
    );
    xml.push_str("</Task>\n");
    Ok(xml)
}

/// UTF-16 little endian with a byte-order mark: the encoding `schtasks /XML` accepts.
pub fn utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

// ---- running programs ------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandResult {
    /// The program started and exited with status 0.
    pub ok: bool,
    /// The program could not be started at all (not installed).
    pub missing: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a program and waits for it. Arguments never hold a secret.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> CommandResult;
}

/// Runs real programs. Never called from a test (`guard` panics).
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[String]) -> CommandResult {
        guard::forbid_real_command(program);
        let output = std::process::Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output();
        match output {
            Ok(out) => CommandResult {
                ok: out.status.success(),
                missing: false,
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            },
            Err(e) => CommandResult {
                ok: false,
                missing: e.kind() == std::io::ErrorKind::NotFound,
                stdout: String::new(),
                stderr: String::new(),
            },
        }
    }
}

// ---- the service -----------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceState {
    /// Not set up to start at login.
    NotRegistered,
    Registered {
        /// The service manager says the server is up now.
        running: bool,
        /// The registered file is the one this program would write. `false` when it was set
        /// up for a different copy of Nexus (moved, rebuilt, reinstalled elsewhere).
        up_to_date: bool,
    },
    /// This computer has no service manager Nexus can use; the text says what to do.
    Unavailable(String),
}

/// What the panel asks of the login service.
pub trait ServiceControl: Send + Sync {
    fn state(&self) -> ServiceState;
    /// Write the service file and register it. `start` also starts it now; pass `false` when
    /// the server is already running some other way (a second copy would fail on the port).
    fn register(&self, start: bool) -> Result<(), String>;
    fn start(&self) -> Result<(), String>;
    fn stop(&self) -> Result<(), String>;
    /// Stop, deregister and delete the service file.
    fn unregister(&self) -> Result<(), String>;
}

/// Where things are, found once from the environment by the code that builds the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceEnv {
    pub platform: Platform,
    pub home: PathBuf,
    /// `XDG_CONFIG_HOME` (absolute), Linux only.
    pub xdg_config_home: Option<PathBuf>,
    pub spec: ServiceSpec,
    /// The user id launchd needs (macOS). Read from the owner of the home folder, because
    /// nothing in std returns it and `unsafe` is not allowed here.
    pub uid: Option<u32>,
    /// A folder for the task file Windows imports (the Nexus config folder).
    pub work_dir: PathBuf,
}

pub struct SystemService<R: CommandRunner> {
    env: ServiceEnv,
    runner: R,
}

impl<R: CommandRunner> SystemService<R> {
    pub fn new(env: ServiceEnv, runner: R) -> Self {
        SystemService { env, runner }
    }

    fn run(&self, program: &str, args: &[&str]) -> CommandResult {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        self.runner.run(program, &args)
    }

    /// The service file's path, where there is one on disk (Linux, macOS).
    pub fn file_path(&self) -> Option<PathBuf> {
        match self.env.platform {
            Platform::Linux => {
                let base = self
                    .env
                    .xdg_config_home
                    .clone()
                    .unwrap_or_else(|| self.env.home.join(".config"));
                Some(
                    base.join("systemd")
                        .join("user")
                        .join(format!("{UNIT_NAME}.service")),
                )
            }
            Platform::MacOs => Some(
                self.env
                    .home
                    .join("Library")
                    .join("LaunchAgents")
                    .join(format!("{LAUNCHD_LABEL}.plist")),
            ),
            Platform::Windows => None,
        }
    }

    fn wanted_file(&self) -> Result<String, String> {
        match self.env.platform {
            Platform::Linux => systemd_unit(&self.env.spec),
            Platform::MacOs => launchd_plist(&self.env.spec),
            Platform::Windows => windows_task_xml(&self.env.spec),
        }
        .map_err(|e| e.to_string())
    }

    fn write_file(&self, path: &Path, text: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            guard::forbid_real_path(parent);
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create the folder for the service file: {e}"))?;
        }
        guard::forbid_real_path(path);
        atomic_write(path, text.as_bytes())
            .map_err(|e| format!("Could not write the service file: {e}"))
    }

    fn remove_file(&self, path: &Path) {
        guard::forbid_real_path(path);
        let _ = std::fs::remove_file(path);
    }

    fn mac_target(&self) -> Result<String, String> {
        match self.env.uid {
            Some(uid) => Ok(format!("gui/{uid}")),
            None => Err(
                "Nexus could not tell which user you are, so it cannot set up the login service."
                    .to_string(),
            ),
        }
    }

    fn failure(what: &str, result: &CommandResult) -> String {
        let said = first_line(&result.stderr)
            .or_else(|| first_line(&result.stdout))
            .map(|line| format!(" It said: {line}"))
            .unwrap_or_default();
        format!("{what} failed.{said}")
    }

    // ---- Linux ----

    fn linux_unavailable(&self) -> Option<String> {
        let probe = self.run("systemctl", &["--user", "--version"]);
        if probe.missing {
            return Some(no_systemd());
        }
        None
    }

    fn linux_state(&self) -> ServiceState {
        let Some(path) = self.file_path() else {
            return ServiceState::NotRegistered;
        };
        if !path.exists() {
            return match self.linux_unavailable() {
                Some(why) => ServiceState::Unavailable(why),
                None => ServiceState::NotRegistered,
            };
        }
        let active = self.run(
            "systemctl",
            &["--user", "is-active", &format!("{UNIT_NAME}.service")],
        );
        if active.missing {
            return ServiceState::Unavailable(no_systemd());
        }
        ServiceState::Registered {
            running: active.stdout.trim() == "active",
            up_to_date: self.file_is_current(&path),
        }
    }

    fn file_is_current(&self, path: &Path) -> bool {
        match (std::fs::read_to_string(path), self.wanted_file()) {
            (Ok(on_disk), Ok(wanted)) => on_disk == wanted,
            _ => false,
        }
    }

    fn linux_register(&self, start: bool) -> Result<(), String> {
        if let Some(why) = self.linux_unavailable() {
            return Err(why);
        }
        let path = self.file_path().ok_or("no service file path")?;
        let existed = path.exists();
        self.write_file(&path, &self.wanted_file()?)?;
        let unit = format!("{UNIT_NAME}.service");
        let reload = self.run("systemctl", &["--user", "daemon-reload"]);
        let enable = if reload.ok {
            if start {
                self.run("systemctl", &["--user", "enable", "--now", &unit])
            } else {
                self.run("systemctl", &["--user", "enable", &unit])
            }
        } else {
            reload
        };
        if !enable.ok {
            if !existed {
                self.remove_file(&path);
            }
            return Err(Self::failure(
                "Registering the login service with systemd",
                &enable,
            ));
        }
        Ok(())
    }

    fn linux_unregister(&self) -> Result<(), String> {
        let unit = format!("{UNIT_NAME}.service");
        let disable = self.run("systemctl", &["--user", "disable", "--now", &unit]);
        if disable.missing {
            return Err(no_systemd());
        }
        if let Some(path) = self.file_path() {
            self.remove_file(&path);
        }
        let _ = self.run("systemctl", &["--user", "daemon-reload"]);
        Ok(())
    }

    // ---- macOS ----

    fn mac_state(&self) -> ServiceState {
        let Some(path) = self.file_path() else {
            return ServiceState::NotRegistered;
        };
        if !path.exists() {
            return ServiceState::NotRegistered;
        }
        let Ok(domain) = self.mac_target() else {
            return ServiceState::Unavailable(
                "Nexus could not tell which user you are, so it cannot manage the login service."
                    .to_string(),
            );
        };
        let print = self.run(
            "launchctl",
            &["print", &format!("{domain}/{LAUNCHD_LABEL}")],
        );
        ServiceState::Registered {
            running: print.ok && print.stdout.contains("state = running"),
            up_to_date: self.file_is_current(&path),
        }
    }

    fn mac_register(&self, start: bool) -> Result<(), String> {
        let domain = self.mac_target()?;
        let path = self.file_path().ok_or("no service file path")?;
        let existed = path.exists();
        self.write_file(&path, &self.wanted_file()?)?;
        if !start {
            // It loads at the next login, when no other copy is running.
            return Ok(());
        }
        // A loaded copy (an older plist) is replaced.
        let _ = self.run(
            "launchctl",
            &["bootout", &format!("{domain}/{LAUNCHD_LABEL}")],
        );
        let boot = self.run(
            "launchctl",
            &["bootstrap", &domain, &path.to_string_lossy()],
        );
        if !boot.ok {
            if !existed {
                self.remove_file(&path);
            }
            return Err(Self::failure(
                "Registering the login service with launchd",
                &boot,
            ));
        }
        Ok(())
    }

    // ---- Windows ----

    fn windows_state(&self) -> ServiceState {
        let query = self.run("schtasks", &["/Query", "/TN", WINDOWS_TASK, "/FO", "LIST"]);
        if query.missing {
            return ServiceState::Unavailable(
                "Windows Task Scheduler (schtasks) is not available, so Nexus cannot set up a login service.".to_string(),
            );
        }
        if !query.ok {
            return ServiceState::NotRegistered;
        }
        ServiceState::Registered {
            running: query.stdout.lines().any(|l| {
                l.trim_start().to_lowercase().starts_with("status:") && l.contains("Running")
            }),
            // The task's own XML is not read back, so a moved program is not noticed here.
            up_to_date: true,
        }
    }

    fn windows_register(&self, start: bool) -> Result<(), String> {
        let xml = self.wanted_file()?;
        let staged = self.env.work_dir.join("nexus-task.xml");
        guard::forbid_real_path(&self.env.work_dir);
        std::fs::create_dir_all(&self.env.work_dir)
            .map_err(|e| format!("Could not create a folder for the task file: {e}"))?;
        guard::forbid_real_path(&staged);
        atomic_write(&staged, &utf16le_with_bom(&xml))
            .map_err(|e| format!("Could not write the task file: {e}"))?;
        let create = self.run(
            "schtasks",
            &[
                "/Create",
                "/TN",
                WINDOWS_TASK,
                "/XML",
                &staged.to_string_lossy(),
                "/F",
            ],
        );
        self.remove_file(&staged);
        if create.missing {
            return Err("Windows Task Scheduler (schtasks) is not available.".to_string());
        }
        if !create.ok {
            return Err(Self::failure("Registering the login task", &create));
        }
        if start {
            return self.windows_start();
        }
        Ok(())
    }

    fn windows_start(&self) -> Result<(), String> {
        let run = self.run("schtasks", &["/Run", "/TN", WINDOWS_TASK]);
        if run.ok {
            Ok(())
        } else {
            Err(Self::failure("Starting the login task", &run))
        }
    }
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(200).collect())
}

fn no_systemd() -> String {
    "This computer has no systemd user session, so Nexus cannot set up a login service. Add the Nexus server to your desktop's startup applications instead.".to_string()
}

impl<R: CommandRunner> ServiceControl for SystemService<R> {
    fn state(&self) -> ServiceState {
        match self.env.platform {
            Platform::Linux => self.linux_state(),
            Platform::MacOs => self.mac_state(),
            Platform::Windows => self.windows_state(),
        }
    }

    fn register(&self, start: bool) -> Result<(), String> {
        match self.env.platform {
            Platform::Linux => self.linux_register(start),
            Platform::MacOs => self.mac_register(start),
            Platform::Windows => self.windows_register(start),
        }
    }

    fn start(&self) -> Result<(), String> {
        match self.env.platform {
            Platform::Linux => {
                let r = self.run(
                    "systemctl",
                    &["--user", "start", &format!("{UNIT_NAME}.service")],
                );
                if r.ok {
                    Ok(())
                } else {
                    Err(Self::failure("Starting the server", &r))
                }
            }
            Platform::MacOs => {
                let domain = self.mac_target()?;
                let kick = self.run(
                    "launchctl",
                    &["kickstart", &format!("{domain}/{LAUNCHD_LABEL}")],
                );
                if kick.ok {
                    return Ok(());
                }
                // Not loaded (stopped with bootout): load it, which starts it.
                let path = self.file_path().ok_or("no service file path")?;
                let boot = self.run(
                    "launchctl",
                    &["bootstrap", &domain, &path.to_string_lossy()],
                );
                if boot.ok {
                    Ok(())
                } else {
                    Err(Self::failure("Starting the server", &boot))
                }
            }
            Platform::Windows => self.windows_start(),
        }
    }

    fn stop(&self) -> Result<(), String> {
        match self.env.platform {
            Platform::Linux => {
                let r = self.run(
                    "systemctl",
                    &["--user", "stop", &format!("{UNIT_NAME}.service")],
                );
                if r.ok {
                    Ok(())
                } else {
                    Err(Self::failure("Stopping the server", &r))
                }
            }
            Platform::MacOs => {
                let domain = self.mac_target()?;
                let r = self.run(
                    "launchctl",
                    &["bootout", &format!("{domain}/{LAUNCHD_LABEL}")],
                );
                if r.ok {
                    Ok(())
                } else {
                    Err(Self::failure("Stopping the server", &r))
                }
            }
            Platform::Windows => {
                let r = self.run("schtasks", &["/End", "/TN", WINDOWS_TASK]);
                if r.ok {
                    Ok(())
                } else {
                    Err(Self::failure("Stopping the server", &r))
                }
            }
        }
    }

    fn unregister(&self) -> Result<(), String> {
        match self.env.platform {
            Platform::Linux => self.linux_unregister(),
            Platform::MacOs => {
                if let Ok(domain) = self.mac_target() {
                    let _ = self.run(
                        "launchctl",
                        &["bootout", &format!("{domain}/{LAUNCHD_LABEL}")],
                    );
                }
                if let Some(path) = self.file_path() {
                    self.remove_file(&path);
                }
                Ok(())
            }
            Platform::Windows => {
                let r = self.run("schtasks", &["/Delete", "/TN", WINDOWS_TASK, "/F"]);
                if r.ok || !r.missing {
                    Ok(())
                } else {
                    Err(Self::failure("Removing the login task", &r))
                }
            }
        }
    }
}

/// The user id of the folder's owner: the current user's id when `home` is their home.
#[cfg(unix)]
pub fn owner_uid(home: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(home).ok().map(|m| m.uid())
}

#[cfg(not(unix))]
pub fn owner_uid(_home: &Path) -> Option<u32> {
    None
}

/// The environment-dependent parts, read once. The only place in this module that reads the
/// environment.
pub fn service_env_from_process(
    config_dir: &Path,
    explicit_config_dir: bool,
) -> Result<ServiceEnv, String> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let home = var("HOME")
        .or_else(|| var("USERPROFILE"))
        .ok_or("Nexus could not find your home folder.")?;
    let exe = std::env::current_exe()
        .map_err(|_| "Nexus could not find its own program file.".to_string())?;
    let windows_user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(user)) if !domain.is_empty() && !user.is_empty() => {
            Some(format!("{domain}\\{user}"))
        }
        _ => None,
    };
    Ok(ServiceEnv {
        platform: Platform::current(),
        uid: owner_uid(&home),
        xdg_config_home: var("XDG_CONFIG_HOME").filter(|p| p.is_absolute()),
        spec: ServiceSpec {
            exe,
            config_dir: explicit_config_dir.then(|| config_dir.to_path_buf()),
            log_file: config_dir.join("serve.log"),
            windows_user,
        },
        work_dir: config_dir.to_path_buf(),
        home,
    })
}
