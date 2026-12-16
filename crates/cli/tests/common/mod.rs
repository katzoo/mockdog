//! Shared setup for the opt-in E2E tests that drive a real coding CLI against mockdog.

#![allow(dead_code)]

use mockdog::server::start_server;
use mockdog_core::{ScenarioFormat, TranscriptSummary, parse_scenario};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

/// Throwaway directory (in `/dev/shm` when available) with an isolated `home/` and `repo/`.
pub struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    pub fn new(prefix: &str) -> Self {
        let base = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = base.join(format!("{prefix}{}-{nanos}", std::process::id()));
        fs::create_dir_all(root.join("home/.config")).expect("create home");
        fs::create_dir_all(root.join("repo")).expect("create repo");
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// Writes `contents` to `rel` inside the repo and returns the absolute path as a string.
    pub fn write_repo_file(&self, rel: &str, contents: &str) -> String {
        let path = self.repo().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, contents).expect("write repo file");
        path.to_string_lossy().into_owned()
    }

    /// Base command with a cleared environment: only `PATH` / locale / `TERM` are kept, and
    /// `HOME`, XDG dirs and git config point into the sandbox.
    pub fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(self.repo()).env_clear();
        for key in ["PATH", "LANG", "LC_ALL", "TERM"] {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        let home = self.home();
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        cmd
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub struct Run {
    pub output: Output,
    pub summary: TranscriptSummary,
}

impl Run {
    /// Asserts that none of `texts` (prompt, hook output, file content the CLI sent to
    /// mockdog) appears in the transcript. The transcript keeps no request text at all.
    pub fn assert_transcript_omits(&self, texts: &[&str]) {
        let transcript = serde_json::to_string(&self.summary).expect("serialize transcript");
        for text in texts {
            assert!(
                !transcript.contains(text),
                "transcript contains {text:?}: {transcript}"
            );
        }
    }

    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.output.stdout).into_owned()
    }

    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.output.stderr).into_owned()
    }

    /// Asserts a clean exit, every scripted turn used, no unexpected request, and every
    /// `expect` passed.
    pub fn assert_scenario_passed(&self) {
        let summary = &self.summary;
        let context = format!(
            "status: {}\nstdout: {}\nstderr: {}\nsummary: {summary:#?}",
            self.output.status,
            self.stdout(),
            self.stderr()
        );
        assert!(self.output.status.success(), "CLI failed\n{context}");
        assert_eq!(
            summary.main_turns_consumed, summary.total_turns_defined,
            "not every scripted turn was used\n{context}"
        );
        assert_eq!(
            summary.unexpected_requests, 0,
            "harness sent more requests than scripted\n{context}"
        );
        assert!(
            summary.all_expectations_passed,
            "turn expectations failed\n{context}"
        );
    }
}

/// Starts mockdog with a TOML scenario, lets `build` prepare the CLI command for the server
/// base URL, runs it to completion and returns its output with the transcript summary.
pub async fn run_against_mockdog(scenario_toml: &str, build: impl FnOnce(&str) -> Command) -> Run {
    let scenario = parse_scenario(scenario_toml, ScenarioFormat::Toml).expect("valid scenario");
    let server = start_server("127.0.0.1", 0, scenario)
        .await
        .expect("start mockdog server");

    let mut cmd = build(&server.base_url());
    let output = tokio::task::spawn_blocking(move || cmd.output())
        .await
        .expect("join CLI")
        .expect("spawn CLI");

    let summary = server.summary();
    server.shutdown().await;
    Run { output, summary }
}

/// Writes a hook script into the repo and returns the command that runs it.
///
/// The command calls `sh <path>` instead of relying on the `+x` bit: `/dev/shm` is often
/// mounted `noexec`, and a hook that cannot start fails silently in the harness.
pub fn write_hook_script(sandbox: &Sandbox, rel: &str, body: &str) -> String {
    let path = sandbox.write_repo_file(rel, &format!("{body}\n"));
    format!("sh '{path}'")
}

/// Stop hook body that blocks once with `message` on stderr (`exit 2`) and lets the second
/// stop through (`stop_hook_active: true`), the guard every real Stop gate needs.
pub fn stop_once_hook_body(message: &str) -> String {
    format!(
        "input=$(cat)\n\
         if printf '%s' \"$input\" | grep -Eq '\"stop_hook_active\" *: *true'; then exit 0; fi\n\
         echo '{message}' >&2\n\
         exit 2"
    )
}
