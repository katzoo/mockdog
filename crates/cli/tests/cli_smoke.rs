use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const ONE_TURN: &str = "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n";

/// Shell command that sends one Anthropic request with `stream: false` to `$MOCKDOG_URL`.
const POST_X: &str = r#"curl -sf "$MOCKDOG_URL/v1/messages" -H 'content-type: application/json' -d '{"model":"m","stream":false,"messages":[{"role":"user","content":"x"}]}' > /dev/null"#;

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mockdog-cli-smoke-{}-{id}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mockdog() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mockdog"))
}

/// Kills the child in `Drop`, so a failed assert does not leave the server alive.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn init_writes_starter_scenario_and_refuses_overwrite() {
    let dir = TempDir::new("init");
    let target = dir.path().join("starter.toml");

    let first = mockdog()
        .arg("init")
        .arg(&target)
        .output()
        .expect("run init");
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(target.exists());

    let validate = mockdog()
        .arg("validate")
        .arg(&target)
        .output()
        .expect("validate starter");
    assert!(
        validate.status.success(),
        "starter scenario must validate: {}",
        String::from_utf8_lossy(&validate.stderr)
    );

    let second = mockdog()
        .arg("init")
        .arg(&target)
        .output()
        .expect("run init again");
    assert!(!second.status.success());
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(stderr.contains("already exists"), "stderr: {stderr}");
}

#[test]
fn validate_accepts_examples_and_rejects_typos_or_bad_version() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");

    for example in [
        "examples/anthropic-edit-block.toml",
        "examples/openai-patch-flow.json",
        "examples/gemini-shell-blocked-by-hook.toml",
    ] {
        let path = workspace_root.join(example);
        let out = mockdog()
            .arg("validate")
            .arg(&path)
            .output()
            .expect("validate example");
        assert!(
            out.status.success(),
            "example {example} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.starts_with("valid:"), "stdout: {stdout}");
    }

    let dir = TempDir::new("validate");

    let typo = dir.path().join("typo.toml");
    fs::write(
        &typo,
        "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.expect]\nnew_input_contian = \"x\"\n[turns.reply]\ntext = \"ok\"\n",
    )
    .unwrap();
    let out = mockdog().arg("validate").arg(&typo).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("new_input_contian"), "stderr: {stderr}");

    let bad_ver = dir.path().join("bad-version.toml");
    fs::write(
        &bad_ver,
        "spec_version = 99\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n",
    )
    .unwrap();
    let out = mockdog().arg("validate").arg(&bad_ver).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unsupported spec_version 99"),
        "stderr: {stderr}"
    );
}

#[tokio::test]
async fn serve_print_port_answers_health_check() {
    let dir = TempDir::new("serve");
    let scenario = dir.path().join("one.toml");
    fs::write(
        &scenario,
        "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n",
    )
    .unwrap();

    let mut child = KillOnDrop(
        mockdog()
            .args(["serve", "--port", "0", "--print-port"])
            .arg(&scenario)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mockdog serve"),
    );

    let stdout = child.0.stdout.take().expect("stdout pipe");
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("read bound port");
    let port: u16 = line.trim().parse().expect("stdout prints numeric port");

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/__mockdog/health"))
        .send()
        .await
        .expect("health request");
    assert_eq!(resp.status().as_u16(), 200);
    let body: serde_json::Value = resp.json().await.expect("health json");
    assert_eq!(body["status"], "ok");
}

#[test]
fn run_verifies_scenario_and_propagates_child_exit_code() {
    let dir = TempDir::new("run");
    let scenario = dir.path().join("one-turn.toml");
    fs::write(
        &scenario,
        r#"
spec_version = 1
[[turns]]
id = "greet"
[turns.expect]
user_prompt_contains = "hello-run"
[turns.reply]
text = "hi back"
"#,
    )
    .unwrap();

    // 1. Passing run: child posts to $MOCKDOG_URL and checks $MOCKDOG_PORT matches.
    let ok = mockdog()
        .arg("run")
        .arg(&scenario)
        .args([
            "--",
            "sh",
            "-c",
            r#"test "$MOCKDOG_URL" = "http://127.0.0.1:$MOCKDOG_PORT" && curl -sf "$MOCKDOG_URL/v1/messages" -H 'content-type: application/json' -d '{"model":"m","stream":false,"messages":[{"role":"user","content":"hello-run"}]}' > /dev/null"#,
        ])
        .output()
        .expect("run mockdog run");
    assert!(
        ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );

    // 2. Unconsumed turn fails verification even when child exits 0.
    let missing = mockdog()
        .arg("run")
        .arg(&scenario)
        .args(["--", "sh", "-c", "exit 0"])
        .output()
        .expect("run with unconsumed turn");
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(
        stderr.contains("expected 1 main turn(s) to be consumed, got 0"),
        "stderr: {stderr}"
    );

    // 3. Failed expectation fails verification.
    let wrong_prompt = mockdog()
        .arg("run")
        .arg(&scenario)
        .args([
            "--",
            "sh",
            "-c",
            r#"curl -sf "$MOCKDOG_URL/v1/messages" -H 'content-type: application/json' -d '{"model":"m","stream":false,"messages":[{"role":"user","content":"wrong"}]}' > /dev/null"#,
        ])
        .output()
        .expect("run with failing expectation");
    assert!(!wrong_prompt.status.success());
    let stderr = String::from_utf8_lossy(&wrong_prompt.stderr);
    assert!(
        stderr.contains(r#"turn "greet" (seq 1): expected user prompt to contain 'hello-run'"#),
        "stderr: {stderr}"
    );

    // 4. Child non-zero exit code is propagated when scenario verification passes.
    let child_fail = mockdog()
        .arg("run")
        .arg(&scenario)
        .args([
            "--",
            "sh",
            "-c",
            r#"curl -sf "$MOCKDOG_URL/v1/messages" -H 'content-type: application/json' -d '{"model":"m","stream":false,"messages":[{"role":"user","content":"hello-run"}]}' > /dev/null && exit 7"#,
        ])
        .output()
        .expect("run with child exit 7");
    assert_eq!(child_fail.status.code(), Some(7));

    // 5. A request after the last turn names its seq, not a debug `None` turn id.
    let extra = mockdog()
        .arg("run")
        .arg(&scenario)
        .args([
            "--",
            "sh",
            "-c",
            r#"for i in 1 2; do curl -sf "$MOCKDOG_URL/v1/messages" -H 'content-type: application/json' -d '{"model":"m","stream":false,"messages":[{"role":"user","content":"hello-run"}]}' > /dev/null; done"#,
        ])
        .output()
        .expect("run with an extra request");
    assert!(!extra.status.success());
    let stderr = String::from_utf8_lossy(&extra.stderr);
    assert!(
        stderr.contains("  - seq 2: unexpected request"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("None"), "stderr: {stderr}");
}

#[cfg(unix)]
#[test]
fn run_maps_child_signal_to_128_plus_signal() {
    let dir = TempDir::new("run-signal");
    let scenario = dir.path().join("one-turn.toml");
    fs::write(&scenario, ONE_TURN).unwrap();

    let out = mockdog()
        .arg("run")
        .arg(&scenario)
        .args(["--", "sh", "-c", &format!("{POST_X}; kill -9 $$")])
        .output()
        .expect("run with child killed by SIGKILL");
    assert_eq!(out.status.code(), Some(128 + 9));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("signal: 9"), "stderr: {stderr}");
}

#[cfg(unix)]
#[test]
fn run_lets_child_clean_up_after_ctrl_c() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    let dir = TempDir::new("run-interrupt");
    let scenario = dir.path().join("one-turn.toml");
    fs::write(&scenario, ONE_TURN).unwrap();
    let ready = dir.path().join("ready");
    let cleaned = dir.path().join("cleaned");

    // The trap takes 100 ms, so an instant SIGKILL from mockdog would skip it.
    let script = format!(
        "trap 'sleep 0.1; touch \"{}\"; exit 0' INT; touch \"{}\"; sleep 5",
        cleaned.display(),
        ready.display()
    );
    let mut child = KillOnDrop(
        mockdog()
            .arg("run")
            .arg(&scenario)
            .args(["--", "sh", "-c", &script])
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("spawn mockdog run"),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "child never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    // mockdog listens for SIGINT right after it starts the child. Leave it a moment.
    std::thread::sleep(Duration::from_millis(50));

    // Ctrl-C in a terminal sends SIGINT to the whole process group.
    let pgid = child.0.id();
    let killed = Command::new("sh")
        .args(["-c", &format!("kill -INT -{pgid}")])
        .status()
        .expect("send SIGINT");
    assert!(killed.success());

    let status = child.0.wait().expect("wait for mockdog run");
    assert_eq!(status.code(), Some(130));
    assert!(cleaned.exists(), "child had no time to run its INT trap");
}

/// Waits up to 5 s for `child` to exit and returns its status.
fn wait_with_timeout(child: &mut Child) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("poll child") {
            return Some(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    None
}

/// The npm API keeps stdin open. When the Node process dies, even from SIGKILL, the OS closes
/// the pipe. Then mockdog must stop. It must not run forever.
#[test]
fn serve_exits_when_stdin_closes() {
    let dir = TempDir::new("serve-stdin");
    let scenario = dir.path().join("one-turn.toml");
    fs::write(&scenario, ONE_TURN).unwrap();

    let mut child = KillOnDrop(
        mockdog()
            .args([
                "serve",
                "--port",
                "0",
                "--print-port",
                "--exit-on-stdin-close",
            ])
            .arg(&scenario)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mockdog serve"),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().expect("stdout pipe"))
        .read_line(&mut line)
        .expect("read port");
    assert!(line.trim().parse::<u16>().is_ok(), "port line: {line:?}");

    drop(child.0.stdin.take());
    let status = wait_with_timeout(&mut child.0).expect("mockdog still runs after stdin closed");
    assert!(status.success(), "status: {status}");
}

/// A CI timeout or `kill` sends SIGTERM to mockdog only. The command it runs must not outlive it.
#[cfg(unix)]
#[test]
fn run_stops_the_command_on_sigterm() {
    let dir = TempDir::new("run-sigterm");
    let scenario = dir.path().join("one-turn.toml");
    fs::write(&scenario, ONE_TURN).unwrap();
    let pid_file = dir.path().join("child.pid");

    let script = format!("echo $$ > \"{}\"; exec sleep 30", pid_file.display());
    let mut run = KillOnDrop(
        mockdog()
            .arg("run")
            .arg(&scenario)
            .args(["--", "sh", "-c", &script])
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mockdog run"),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let child_pid = loop {
        if let Ok(text) = fs::read_to_string(&pid_file)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            break pid;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "command never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    // mockdog listens for SIGTERM right after it starts the command. Leave it a moment.
    std::thread::sleep(std::time::Duration::from_millis(50));

    let kill = |signal: &str, pid: u32| {
        Command::new("kill")
            .args([signal, &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    assert!(kill("-TERM", run.0.id()));
    let status = wait_with_timeout(&mut run.0).expect("mockdog run did not exit after SIGTERM");
    let child_alive = kill("-0", child_pid);
    if child_alive {
        kill("-KILL", child_pid);
    }
    assert_eq!(status.code(), Some(128 + 15), "status: {status}");
    assert!(!child_alive, "the command outlived mockdog run");
}

/// When the process runs out of file descriptors, accept fails at once. The server must wait
/// between tries. It must not take a whole CPU core.
#[cfg(target_os = "linux")]
#[test]
fn accept_errors_do_not_spin() {
    let dir = TempDir::new("emfile");
    let scenario = dir.path().join("one-turn.toml");
    fs::write(&scenario, ONE_TURN).unwrap();

    let serve = format!(
        "ulimit -n 20; exec \"{}\" serve \"{}\" --port 0 --print-port",
        env!("CARGO_BIN_EXE_mockdog"),
        scenario.display()
    );
    let mut child = KillOnDrop(
        Command::new("sh")
            .args(["-c", &serve])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mockdog serve"),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().expect("stdout pipe"))
        .read_line(&mut line)
        .expect("read port");
    let port: u16 = line.trim().parse().expect("port");

    // More connections than the limit leaves free descriptors for.
    let clients: Vec<_> = (0..40)
        .filter_map(|_| std::net::TcpStream::connect(("127.0.0.1", port)).ok())
        .collect();
    assert!(clients.len() > 20, "only {} connections", clients.len());

    let cpu_ticks = || {
        let stat = fs::read_to_string(format!("/proc/{}/stat", child.0.id())).expect("stat");
        let fields: Vec<u64> = stat
            .rsplit_once(')')
            .expect("comm field")
            .1
            .split_whitespace()
            .skip(11)
            .take(2)
            .map(|f| f.parse().expect("tick count"))
            .collect();
        fields[0] + fields[1]
    };
    let before = cpu_ticks();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let used = cpu_ticks() - before;
    // Ticks are 1/100 s on Linux. A loop that spins takes about 50 in half a second.
    assert!(
        used < 15,
        "mockdog used {used} CPU ticks in 0.5 s while out of descriptors"
    );
    drop(clients);
}
