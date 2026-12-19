//! The login-service generators and the registration steps, against a temp home and a fake
//! command runner. Nothing here runs systemctl, launchctl or schtasks.

use std::path::PathBuf;
use std::sync::Arc;

use tempfile::TempDir;

use crate::fake::FakeRunner;
use crate::service::{
    CommandResult, LAUNCHD_LABEL, Platform, ServiceControl, ServiceEnv, ServiceError, ServiceSpec,
    ServiceState, SystemService, UNIT_NAME, WINDOWS_TASK, launchd_plist, systemd_unit,
    utf16le_with_bom, windows_task_xml,
};

fn spec(exe: &str) -> ServiceSpec {
    ServiceSpec {
        exe: PathBuf::from(exe),
        config_dir: None,
        log_file: PathBuf::from("/cfg/serve.log"),
        windows_user: None,
    }
}

// ---- generators ------------------------------------------------------------------------

#[test]
fn the_systemd_unit_runs_nexus_serve_and_nothing_else() {
    let unit = systemd_unit(&spec("/opt/nexus/nexus")).unwrap();
    assert!(
        unit.contains("ExecStart=/opt/nexus/nexus serve\n"),
        "{unit}"
    );
    assert!(unit.contains("WantedBy=default.target"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(
        !unit.contains("Environment="),
        "no config override by default"
    );
    assert!(!unit.to_lowercase().contains("token"));
}

#[test]
fn systemd_quotes_and_escapes_a_hard_program_path() {
    // A space, a percent, a dollar, a quote and a backslash in the path.
    let unit = systemd_unit(&spec("/home/a b/nexus 100%/$HOME/we\"ird\\nexus")).unwrap();
    assert!(
        unit.contains("ExecStart=\"/home/a b/nexus 100%%/$$HOME/we\\\"ird\\\\nexus\" serve\n"),
        "{unit}"
    );
    // The repository's own folder has a space in it.
    let unit = systemd_unit(&spec("/home/u/nexus guard/nexus")).unwrap();
    assert!(
        unit.contains("ExecStart=\"/home/u/nexus guard/nexus\" serve\n"),
        "{unit}"
    );
}

#[test]
fn a_config_folder_override_becomes_one_quoted_environment_assignment() {
    let mut s = spec("/x/nexus");
    s.config_dir = Some(PathBuf::from("/tmp/my cfg/100%"));
    let unit = systemd_unit(&s).unwrap();
    assert!(
        unit.contains("Environment=\"NEXUS_CONFIG_DIR=/tmp/my cfg/100%%\"\n"),
        "{unit}"
    );
}

/// Final review, R11: systemd gives `$` no meaning in `Environment=`, so `$$` there would be
/// kept as two characters and the folder would be wrong; in `ExecStart=` it is doubled.
#[test]
fn a_dollar_is_doubled_in_exec_start_and_left_alone_in_environment() {
    let mut s = spec("/opt/$nexus/100%/nexus");
    s.config_dir = Some(PathBuf::from("/tmp/$HOME/100%/cfg"));
    let unit = systemd_unit(&s).unwrap();
    assert!(
        unit.contains("ExecStart=/opt/$$nexus/100%%/nexus serve\n"),
        "{unit}"
    );
    assert!(
        unit.contains("Environment=\"NEXUS_CONFIG_DIR=/tmp/$HOME/100%%/cfg\"\n"),
        "{unit}"
    );
    assert!(
        !unit.contains("Environment=\"NEXUS_CONFIG_DIR=/tmp/$$"),
        "{unit}"
    );
}

/// Final review, R12: `cmd /c` expands `%NAME%` even inside quotes, so a percent sign in a
/// path that goes into that command line is refused; with no config folder there is no
/// `cmd` and the program path may hold one.
#[test]
fn the_windows_task_refuses_a_percent_sign_where_cmd_would_expand_it() {
    let mut s = spec(r"C:\Program Files\Nexus\nexus.exe");
    s.config_dir = Some(PathBuf::from(r"D:\cfg\%APPDATA%"));
    assert_eq!(windows_task_xml(&s), Err(ServiceError::BadPath));
    s.config_dir = Some(PathBuf::from(r"D:\100%cfg"));
    assert_eq!(windows_task_xml(&s), Err(ServiceError::BadPath));
    // The program path is inside the same command line.
    let mut s = spec(r"C:\100%\nexus.exe");
    s.config_dir = Some(PathBuf::from(r"D:\cfg"));
    assert_eq!(windows_task_xml(&s), Err(ServiceError::BadPath));
    // No config folder: the program is the task's command, no `cmd`, nothing to expand.
    s.config_dir = None;
    let xml = windows_task_xml(&s).unwrap();
    assert!(
        xml.contains(r"<Command>C:\100%\nexus.exe</Command>"),
        "{xml}"
    );
    // The other generators do not care about a percent sign in a Windows path.
    let mut s = spec("/opt/n/nexus");
    s.config_dir = Some(PathBuf::from("/tmp/100%"));
    assert!(systemd_unit(&s).is_ok());
    assert!(launchd_plist(&s).is_ok());
}

#[test]
fn a_path_with_a_line_break_is_refused_by_every_generator() {
    let bad = spec("/x/ne\nxus");
    assert_eq!(systemd_unit(&bad), Err(ServiceError::BadPath));
    assert_eq!(launchd_plist(&bad), Err(ServiceError::BadPath));
    assert_eq!(windows_task_xml(&bad), Err(ServiceError::BadPath));
    let mut dir = spec("/x/nexus");
    dir.config_dir = Some(PathBuf::from("/a\rb"));
    assert_eq!(systemd_unit(&dir), Err(ServiceError::BadPath));
}

#[test]
fn the_launchd_plist_is_escaped_and_starts_at_login() {
    let mut s = spec("/Applications/A & B <Nexus>/nexus");
    s.log_file = PathBuf::from("/Users/u/Library/Application Support/nexus-guard/v1/serve.log");
    s.config_dir = Some(PathBuf::from("/tmp/a&b"));
    let plist = launchd_plist(&s).unwrap();
    assert!(plist.contains(&format!("<string>{LAUNCHD_LABEL}</string>")));
    assert!(
        plist.contains("<string>/Applications/A &amp; B &lt;Nexus&gt;/nexus</string>"),
        "{plist}"
    );
    assert!(plist.contains("<string>serve</string>"));
    assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
    assert!(plist.contains("<key>NEXUS_CONFIG_DIR</key>\n    <string>/tmp/a&amp;b</string>"));
    assert!(plist.contains("Application Support/nexus-guard/v1/serve.log"));
    // No raw `&` or `<` is left inside the text between tags.
    let without_entities = plist
        .replace("&amp;", "")
        .replace("&lt;", "")
        .replace("&gt;", "");
    assert!(!without_entities.contains('&'));
    assert!(plist.starts_with("<?xml"));
}

#[test]
fn the_windows_task_has_a_logon_trigger_and_an_escaped_command() {
    let mut s = spec(r"C:\Program Files\Nexus & Co\nexus.exe");
    s.windows_user = Some(r"PC\sam <1>".to_string());
    let xml = windows_task_xml(&s).unwrap();
    assert!(xml.contains("<LogonTrigger>"), "{xml}");
    assert!(xml.contains("<UserId>PC\\sam &lt;1&gt;</UserId>"));
    assert!(xml.contains(r"<Command>C:\Program Files\Nexus &amp; Co\nexus.exe</Command>"));
    assert!(xml.contains("<Arguments>serve</Arguments>"));
    assert!(
        xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"),
        "never times out"
    );
    assert!(
        xml.contains("<RunLevel>LeastPrivilege</RunLevel>"),
        "no admin rights"
    );
    assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));

    s.config_dir = Some(PathBuf::from(r"D:\my cfg&x"));
    let xml = windows_task_xml(&s).unwrap();
    assert!(xml.contains("<Command>cmd.exe</Command>"), "{xml}");
    assert!(xml.contains("NEXUS_CONFIG_DIR=D:\\my cfg&amp;x"), "{xml}");
}

#[test]
fn the_task_file_is_utf16_little_endian_with_a_byte_order_mark() {
    let bytes = utf16le_with_bom("<a>é</a>");
    assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
    let units: Vec<u16> = bytes[2..]
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    assert_eq!(String::from_utf16(&units).unwrap(), "<a>é</a>");
}

// ---- registering, with a fake runner ---------------------------------------------------

struct Rig {
    _dir: TempDir,
    home: PathBuf,
    runner: Arc<FakeRunner>,
    service: SystemService<Arc<FakeRunner>>,
}

fn rig(platform: Platform) -> Rig {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home dir");
    std::fs::create_dir_all(&home).unwrap();
    let runner = Arc::new(FakeRunner::new());
    let env = ServiceEnv {
        platform,
        uid: Some(501),
        xdg_config_home: None,
        spec: ServiceSpec {
            // A literal path, so the expected text is the same on every OS.
            exe: PathBuf::from("/opt/nexus app/nexus"),
            config_dir: None,
            log_file: dir.path().join("cfg").join("serve.log"),
            windows_user: Some(r"PC\sam".to_string()),
        },
        work_dir: dir.path().join("cfg"),
        home: home.clone(),
    };
    Rig {
        service: SystemService::new(env, runner.clone()),
        runner,
        home,
        _dir: dir,
    }
}

fn unit_path(r: &Rig) -> PathBuf {
    r.home
        .join(".config/systemd/user")
        .join(format!("{UNIT_NAME}.service"))
}

fn failing(stderr: &str) -> CommandResult {
    CommandResult {
        ok: false,
        stderr: stderr.to_string(),
        ..CommandResult::default()
    }
}

#[test]
fn linux_register_writes_the_unit_then_enables_and_starts_it() {
    let r = rig(Platform::Linux);
    assert_eq!(r.service.state(), ServiceState::NotRegistered);
    r.service.register(true).unwrap();
    let unit = std::fs::read_to_string(unit_path(&r)).unwrap();
    assert!(unit.contains("\"/opt/nexus app/nexus\" serve"), "{unit}");
    let calls = r.runner.calls();
    assert!(
        calls.contains(&"systemctl --user daemon-reload".to_string()),
        "{calls:?}"
    );
    assert!(
        calls.contains(&format!(
            "systemctl --user enable --now {UNIT_NAME}.service"
        )),
        "{calls:?}"
    );
    // Nothing run so far carries a secret: they are fixed words and paths.
    assert!(calls.iter().all(|c| !c.to_lowercase().contains("bearer")));
}

#[test]
fn linux_register_without_start_only_enables() {
    let r = rig(Platform::Linux);
    r.service.register(false).unwrap();
    let calls = r.runner.calls();
    assert!(
        calls.contains(&format!("systemctl --user enable {UNIT_NAME}.service")),
        "{calls:?}"
    );
    assert!(!calls.iter().any(|c| c.contains("--now")));
}

#[test]
fn linux_state_reads_the_unit_and_asks_systemd_whether_it_runs() {
    let r = rig(Platform::Linux);
    r.service.register(true).unwrap();
    r.runner.when(
        "is-active",
        CommandResult {
            ok: true,
            stdout: "active\n".to_string(),
            ..CommandResult::default()
        },
    );
    assert_eq!(
        r.service.state(),
        ServiceState::Registered {
            running: true,
            up_to_date: true
        }
    );
    // A unit written for another copy of the program is reported as out of date.
    std::fs::write(unit_path(&r), "[Service]\nExecStart=/old/nexus serve\n").unwrap();
    assert_eq!(
        r.service.state(),
        ServiceState::Registered {
            running: true,
            up_to_date: false
        }
    );
}

#[test]
fn linux_start_stop_and_unregister_use_systemctl_and_remove_the_file() {
    let r = rig(Platform::Linux);
    r.service.register(true).unwrap();
    r.service.stop().unwrap();
    r.service.start().unwrap();
    r.service.unregister().unwrap();
    let calls = r.runner.calls();
    for wanted in [
        format!("systemctl --user stop {UNIT_NAME}.service"),
        format!("systemctl --user start {UNIT_NAME}.service"),
        format!("systemctl --user disable --now {UNIT_NAME}.service"),
    ] {
        assert!(calls.contains(&wanted), "{wanted} in {calls:?}");
    }
    assert!(!unit_path(&r).exists(), "the unit file is deleted");
}

#[test]
fn a_failed_enable_says_what_systemd_said_and_leaves_no_new_file() {
    let r = rig(Platform::Linux);
    r.runner.when(
        "enable",
        failing("Failed to enable unit: Access denied\nmore"),
    );
    let err = r.service.register(true).unwrap_err();
    assert!(
        err.contains("Registering the login service with systemd failed"),
        "{err}"
    );
    assert!(err.contains("Access denied"), "{err}");
    assert!(!err.contains("more"), "only the first line is shown");
    assert!(
        !unit_path(&r).exists(),
        "a file that was only just written is rolled back"
    );
}

#[test]
fn without_systemctl_linux_is_unavailable_with_advice_that_needs_no_terminal() {
    let r = rig(Platform::Linux);
    r.runner.when(
        "systemctl",
        CommandResult {
            missing: true,
            ..CommandResult::default()
        },
    );
    let ServiceState::Unavailable(why) = r.service.state() else {
        panic!("expected unavailable")
    };
    assert!(why.contains("systemd"));
    assert!(!why.to_lowercase().contains("terminal"));
    assert!(r.service.register(true).is_err());
    assert!(!unit_path(&r).exists());
}

#[test]
fn macos_register_writes_the_plist_and_bootstraps_it_for_this_user() {
    let r = rig(Platform::MacOs);
    r.service.register(true).unwrap();
    let plist = r
        .home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCHD_LABEL}.plist"));
    assert!(
        std::fs::read_to_string(&plist)
            .unwrap()
            .contains("/opt/nexus app/nexus")
    );
    let calls = r.runner.calls();
    let boot = format!("launchctl bootstrap gui/501 {}", plist.display());
    assert!(calls.contains(&boot), "{boot} in {calls:?}");

    r.runner.when(
        "launchctl print",
        CommandResult {
            ok: true,
            stdout: "state = running\n".to_string(),
            ..CommandResult::default()
        },
    );
    assert_eq!(
        r.service.state(),
        ServiceState::Registered {
            running: true,
            up_to_date: true
        }
    );
    r.service.stop().unwrap();
    assert!(
        r.runner
            .calls()
            .contains(&format!("launchctl bootout gui/501/{LAUNCHD_LABEL}"))
    );
    r.service.unregister().unwrap();
    assert!(!plist.exists());
}

#[test]
fn macos_register_without_start_writes_the_plist_and_loads_nothing() {
    let r = rig(Platform::MacOs);
    r.service.register(false).unwrap();
    assert!(!r.runner.calls().iter().any(|c| c.contains("bootstrap")));
}

#[test]
fn macos_without_a_user_id_cannot_register() {
    let mut r = rig(Platform::MacOs);
    r.service = SystemService::new(
        ServiceEnv {
            uid: None,
            ..ServiceEnvCopy::of(&r)
        },
        r.runner.clone(),
    );
    assert!(r.service.register(true).is_err());
}

/// Rebuilds the env of a rig (ServiceEnv is plain data).
struct ServiceEnvCopy;
impl ServiceEnvCopy {
    fn of(r: &Rig) -> ServiceEnv {
        ServiceEnv {
            platform: Platform::MacOs,
            uid: Some(501),
            xdg_config_home: None,
            spec: ServiceSpec {
                exe: PathBuf::from("/x/nexus"),
                config_dir: None,
                log_file: PathBuf::from("/x/log"),
                windows_user: None,
            },
            work_dir: r.home.clone(),
            home: r.home.clone(),
        }
    }
}

#[test]
fn windows_register_imports_a_utf16_task_file_then_deletes_it() {
    let r = rig(Platform::Windows);
    r.runner.when(
        "/Query",
        failing("ERROR: The system cannot find the file specified."),
    );
    assert_eq!(r.service.state(), ServiceState::NotRegistered);
    r.service.register(true).unwrap();
    let calls = r.runner.calls();
    let create = calls
        .iter()
        .find(|c| c.starts_with("schtasks /Create"))
        .unwrap();
    assert!(create.contains(&format!("/TN {WINDOWS_TASK}")), "{create}");
    assert!(create.contains("/XML"), "{create}");
    assert!(create.ends_with("/F"));
    assert!(
        calls.contains(&format!("schtasks /Run /TN {WINDOWS_TASK}")),
        "{calls:?}"
    );
    let staged = r.home.parent().unwrap().join("cfg").join("nexus-task.xml");
    assert!(!staged.exists(), "the staged task file is deleted");

    r.runner.when(
        "/Delete",
        CommandResult {
            ok: true,
            ..CommandResult::default()
        },
    );
    r.service.stop().unwrap();
    r.service.unregister().unwrap();
    let calls = r.runner.calls();
    assert!(calls.contains(&format!("schtasks /End /TN {WINDOWS_TASK}")));
    assert!(calls.contains(&format!("schtasks /Delete /TN {WINDOWS_TASK} /F")));
}

#[test]
fn windows_state_reads_the_status_line() {
    let r = rig(Platform::Windows);
    r.runner.when(
        "/Query",
        CommandResult {
            ok: true,
            stdout: "TaskName: \\Nexus Guard server\nStatus:   Running\n".to_string(),
            ..CommandResult::default()
        },
    );
    assert_eq!(
        r.service.state(),
        ServiceState::Registered {
            running: true,
            up_to_date: true
        }
    );
}

// ---- the guard -------------------------------------------------------------------------

#[cfg(unix)]
#[test]
#[should_panic(expected = "outside the temp folder")]
fn a_service_pointed_at_a_real_folder_panics_instead_of_writing() {
    let runner = Arc::new(FakeRunner::new());
    let service = SystemService::new(
        ServiceEnv {
            platform: Platform::Linux,
            uid: None,
            xdg_config_home: None,
            spec: spec("/x/nexus"),
            work_dir: PathBuf::from("/nonexistent-real-home/cfg"),
            home: PathBuf::from("/nonexistent-real-home"),
        },
        runner,
    );
    let _ = service.register(true);
}

#[test]
#[should_panic(expected = "for real")]
fn the_real_runner_panics_in_a_test() {
    use crate::service::{CommandRunner, SystemRunner};
    SystemRunner.run("systemctl", &["--user".to_string()]);
}
