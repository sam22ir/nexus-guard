//! The real `nexus serve` program, started as a user's login service would start it, against
//! a temporary config folder and a temporary home. It checks what the packaged build must do:
//! come up, answer `/healthz`, keep its token file private and never print the token.
//!
//! Nothing here touches the real config folder or home: every folder the program could use
//! is pointed at a fresh temporary one.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Running {
    child: Child,
    config: std::path::PathBuf,
    output: Arc<Mutex<String>>,
    _dir: tempfile::TempDir,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn collect(mut stream: impl Read + Send + 'static, into: Arc<Mutex<String>>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        while let Ok(n) = stream.read(&mut buf) {
            if n == 0 {
                break;
            }
            into.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    });
}

fn start() -> Running {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let config = dir.path().join("config");
    std::fs::create_dir_all(&home).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_nexus"));
    command
        .arg("serve")
        .env("NEXUS_CONFIG_DIR", &config)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        // No session bus, so the program can never reach the real keychain from here.
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("XDG_RUNTIME_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("start `nexus serve`");
    let output = Arc::new(Mutex::new(String::new()));
    collect(child.stdout.take().unwrap(), output.clone());
    collect(child.stderr.take().unwrap(), output.clone());
    Running {
        child,
        config,
        output,
        _dir: dir,
    }
}

/// One plain HTTP/1.1 request; returns the status line and the whole reply.
fn request(port: u16, raw: &str) -> Option<(u16, String)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.write_all(raw.as_bytes()).ok()?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    let status = reply.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, reply))
}

fn get(port: u16, path: &str, host: &str) -> Option<(u16, String)> {
    request(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
    )
}

fn port_and_token(config: &Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(config.join("local-server.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((
        u16::try_from(value["port"].as_u64()?).ok()?,
        value["token"].as_str()?.to_string(),
    ))
}

#[test]
fn nexus_serve_comes_up_answers_healthz_and_keeps_its_token_private() {
    let mut server = start();
    let give_up = Instant::now() + Duration::from_secs(30);
    let (port, token) = loop {
        if let Some(status) = server.child.try_wait().unwrap() {
            panic!(
                "`nexus serve` exited early ({status}): {}",
                server.output.lock().unwrap()
            );
        }
        if let Some((port, token)) = port_and_token(&server.config)
            && get(port, "/healthz", &format!("127.0.0.1:{port}")).is_some_and(|(s, _)| s == 200)
        {
            break (port, token);
        }
        assert!(
            Instant::now() < give_up,
            "`nexus serve` did not answer /healthz in time: {}",
            server.output.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    };

    let (status, reply) = get(port, "/healthz", &format!("127.0.0.1:{port}")).unwrap();
    assert_eq!(status, 200);
    assert!(reply.contains(r#""service":"nexus-http""#), "{reply}");
    assert!(!reply.contains(&token), "healthz never has the token");

    // Not reachable by a web page or a rebinding name.
    let (status, _) = get(port, "/healthz", "evil.example").unwrap();
    assert_ne!(status, 200, "a request addressed elsewhere is refused");
    // The MCP endpoint wants the token.
    let (status, _) = request(
        port,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    )
    .unwrap();
    assert_eq!(status, 401, "no token, no access");

    assert_eq!(token.len(), 64, "a 32-byte token, in hex");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&server.config.join("local-server.json")), 0o600);
        assert_eq!(mode(&server.config), 0o700);
    }

    // Give the program a moment to print everything it is going to, then check it said
    // where it is listening but not the token.
    std::thread::sleep(Duration::from_millis(300));
    let output = server.output.lock().unwrap().clone();
    assert!(
        output.contains(&format!("127.0.0.1:{port}/mcp")),
        "{output}"
    );
    assert!(!output.contains(&token), "the token is never printed");
}
