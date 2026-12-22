//! The two programs as people run them.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

struct Service {
    process: Child,
    home: TempDir,
}

fn spawn(home: &Path) -> Child {
    spawn_at(home, &socket(home))
}

fn spawn_at(home: &Path, socket: &Path) -> Child {
    nearlaned(home, socket).stderr(Stdio::null()).spawn().unwrap()
}

fn nearlaned(home: &Path, socket: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nearlaned"));
    command
        .args(["--bind", "127.0.0.1", "--port", "0", "--no-mdns", "--device-name", "desk"])
        .arg("--data-dir")
        .arg(home.join("data"))
        .arg("--ipc-path")
        .arg(socket)
        .env("HOME", home);
    command
}

fn socket(home: &Path) -> PathBuf {
    if cfg!(windows) {
        let name = home.file_name().unwrap().to_string_lossy().replace('.', "");
        return format!(r"\\.\pipe\nearlane-test-{name}").into();
    }
    home.join("run/d.sock")
}

fn cli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nearlane")).arg("--ipc").arg(socket(home)).args(args).output().unwrap()
}

impl Service {
    fn start() -> Self {
        let home = TempDir::new().unwrap();
        let service = Self { process: spawn(home.path()), home };
        service.wait_until_ready();
        service
    }

    fn wait_until_ready(&self) {
        let start = Instant::now();
        while !cli(self.home.path(), &["status"]).status.success() {
            assert!(start.elapsed() < Duration::from_secs(60), "the service did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = cli(self.home.path(), &[args, &["--json"]].concat());
        serde_json::from_slice(&output.stdout).unwrap_or_else(|err| panic!("{args:?}: {err}: {output:?}"))
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.json(&["status"])["this_device"]["port"])
    }

    /// Accept the invitation of `other`.
    fn pair(&self, other: &Service) {
        let mut open = Command::new(env!("CARGO_BIN_EXE_nearlane"))
            .arg("--ipc")
            .arg(socket(other.home.path()))
            .args(["pair", "open", "--json"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (mut invitation, mut output) = (String::new(), BufReader::new(open.stdout.take().unwrap()));
        output.read_line(&mut invitation).unwrap();
        let invitation: Value = serde_json::from_str(&invitation).unwrap();
        // The services listen on the loopback address only, which invitations leave out.
        let uri = invitation["uri"].as_str().unwrap().split("&addrs").next().unwrap();
        let joined = cli(self.home.path(), &["pair", "join", &format!("{uri}&addrs={}", other.address())]);
        assert!(joined.status.success(), "{joined:?}");
        assert!(open.wait().unwrap().success(), "both commands end");
    }

    fn wait_for(&self, args: &[&str], wanted: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            let value = self.json(args);
            if wanted(&value) {
                return value;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "{args:?} stayed {value}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn a_file_goes_from_one_command_line_to_the_other() {
    let (a, b) = (Service::start(), Service::start());
    let received = b.home.path().join("in");
    assert!(cli(b.home.path(), &["folder", received.to_str().unwrap()]).status.success());
    let file = a.home.path().join("你好.txt");
    fs::write(&file, "content").unwrap();
    let (home, to, file) = (a.home.path().to_owned(), b.address(), file.to_str().unwrap().to_owned());
    let sending = std::thread::spawn(move || cli(&home, &["send", "--to", &to, &file]));
    let requests = b.wait_for(&["requests"], |requests| requests[0]["id"].is_string());
    assert_eq!(requests[0]["items"][0], "你好.txt");
    assert!(cli(b.home.path(), &["accept", requests[0]["id"].as_str().unwrap()]).status.success());
    let sent = sending.join().unwrap();
    assert!(sent.status.success(), "{sent:?}");
    assert!(String::from_utf8_lossy(&sent.stdout).contains("Sent  To desk  你好.txt"));
    assert_eq!(fs::read(received.join("你好.txt")).unwrap(), b"content");
    b.wait_for(&["transfers"], |transfers| transfers[0]["status"] == "completed");
    let list = cli(b.home.path(), &["history", "--lang", "zh-Hans"]);
    assert!(String::from_utf8_lossy(&list.stdout).contains("已收到  来自 desk"), "{list:?}");
}

#[test]
fn failures_are_explained_and_have_an_exit_code() {
    let nobody = TempDir::new().unwrap();
    let alone = cli(nobody.path(), &["status"]);
    assert!(!alone.status.success());
    assert!(String::from_utf8_lossy(&alone.stderr).starts_with("Nearlane is not running in the background."));

    let service = Service::start();
    let missing = cli(service.home.path(), &["send", "--to", "127.0.0.1:9", "/no/such/file", "--json"]);
    assert!(!missing.status.success());
    let missing: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing["error"]["code"], "source_unreadable");
}

#[test]
fn own_devices_are_paired_and_removed_by_name() {
    let (a, b, c) = (Service::start(), Service::start(), Service::start());
    a.pair(&b);
    a.pair(&c);
    let own = a.json(&["fleet", "list"]);
    assert_eq!(own.as_array().unwrap().len(), 2, "{own}");
    // All of them are called the same, and removing the wrong one would be bad.
    let ambiguous = a.json(&["remove", "desk"]);
    assert_eq!(ambiguous["error"]["code"], "invalid_request");
    assert!(cli(a.home.path(), &["remove", own[0]["id"].as_str().unwrap()]).status.success());
    assert!(cli(a.home.path(), &["remove", "desk"]).status.success());
    assert_eq!(a.json(&["devices"]), serde_json::json!([]));
    assert_eq!(a.json(&["queue", "list"]), serde_json::json!([]));
}

#[test]
fn text_from_others_cannot_control_the_terminal() {
    let (a, b) = (Service::start(), Service::start());
    let (home, to) = (a.home.path().to_owned(), b.address());
    let sending = std::thread::spawn(move || cli(&home, &["send-text", "--to", &to, "\u{1b}]0;gotcha\u{7}hi"]));
    let id = b.wait_for(&["requests"], |requests| requests[0]["id"].is_string())[0]["id"].clone();
    let shown = cli(b.home.path(), &["requests"]).stdout;
    assert!(shown.ends_with(b"hi\n") && !shown.iter().any(|byte| [0x1b, 7].contains(byte)), "{shown:?}");
    assert!(cli(b.home.path(), &["decline", id.as_str().unwrap()]).status.success());
    assert!(!sending.join().unwrap().status.success());
}

#[cfg(unix)]
#[test]
fn a_socket_can_be_named_without_its_folder() {
    let home = TempDir::new().unwrap();
    let mut service = Command::new(env!("CARGO_BIN_EXE_nearlaned"))
        .args(["--bind", "127.0.0.1", "--port", "0", "--no-mdns", "--data-dir", "data", "--ipc-path", "d.sock"])
        .current_dir(home.path())
        .env("HOME", home.path())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !home.path().join("d.sock").exists() && start.elapsed() < Duration::from_secs(20) {
        assert_eq!(service.try_wait().unwrap(), None, "it ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    service.kill().unwrap();
    service.wait().unwrap();
    assert!(home.path().join("d.sock").exists());
}

#[test]
fn a_second_service_leaves_the_first_alone() {
    let service = Service::start();
    let second = spawn(service.home.path()).wait().unwrap();
    assert!(!second.success());
    assert!(cli(service.home.path(), &["status"]).status.success());
}

/// It may still be moving files to their place, although it no longer listens.
#[cfg(unix)]
#[test]
fn a_new_service_waits_until_the_last_one_is_done() {
    let mut service = Service::start();
    let socket = service.home.path().join("run/next.sock");
    let status = || Command::new(env!("CARGO_BIN_EXE_nearlane")).arg("--ipc").arg(&socket).arg("status").output();
    let mut next = spawn_at(service.home.path(), &socket);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(next.try_wait().unwrap(), None, "it gave up");
    service.process.kill().unwrap();
    service.process.wait().unwrap();
    let ready = status().unwrap();
    next.kill().unwrap();
    next.wait().unwrap();
    assert!(ready.status.success(), "{ready:?}");
}

/// It outlives an app that started it and crashed.
#[cfg(unix)]
#[test]
fn it_goes_on_if_nobody_reads_its_log() {
    let home = TempDir::new().unwrap();
    let mut command = nearlaned(home.path(), &socket(home.path()));
    let mut process = command.env("RUST_LOG", "info").stderr(Stdio::piped()).spawn().unwrap();
    drop(process.stderr.take());
    let mut service = Service { process, home };
    service.wait_until_ready();
    // SAFETY: the process is a child that has not been waited for.
    unsafe { libc::kill(service.process.id() as i32, libc::SIGTERM) };
    let status = service.process.wait().unwrap();
    assert!(status.success(), "{status}");
}

#[cfg(unix)]
#[test]
fn it_ends_cleanly_and_recovers_from_a_crash() {
    use std::os::unix::fs::PermissionsExt;

    let mut service = Service::start();
    let socket = socket(service.home.path());
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&socket), mode(socket.parent().unwrap())), (0o600, 0o700));
    assert_eq!(mode(&service.home.path().join("data/identity.p256.key")), 0o600);

    // SAFETY: the process is a child that has not been waited for.
    unsafe { libc::kill(service.process.id() as i32, libc::SIGTERM) };
    assert!(service.process.wait().unwrap().success());
    assert!(!socket.exists());

    service.process = spawn(service.home.path());
    service.wait_until_ready();
    service.process.kill().unwrap();
    service.process.wait().unwrap();
    assert!(socket.exists(), "a crash leaves it behind");
    service.process = spawn(service.home.path());
    service.wait_until_ready();
}
