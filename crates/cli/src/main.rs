use clap::{Parser, Subcommand};
use mockdog::server::start_server;
use mockdog_core::{ParseScenarioError, ScenarioFormat, parse_scenario};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus};
use std::time::Duration;

/// How long `mockdog run` waits for the command to exit after Ctrl-C before it kills it.
const INTERRUPT_GRACE: Duration = Duration::from_secs(2);
/// Exit code after Ctrl-C: 128 + SIGINT, like a shell.
const EXIT_INTERRUPTED: u8 = 130;
/// Exit code after SIGTERM: 128 + SIGTERM, like a shell.
const EXIT_TERMINATED: u8 = 143;

const STARTER_SCENARIO_TOML: &str = r#"spec_version = 1
name = "starter-edit-flow"

[side_requests]
reply_when_no_tools = "ok"

[[turns]]
id = "emit-edit"

[[turns.reply.tool_calls]]
id = "toolu_edit_1"
name = "Edit"

[turns.reply.tool_calls.input]
file_path = "src/app.ts"
old_string = "export const a = 1;"
new_string = "export const a: any = 1;"

[[turns]]
id = "finish"

[turns.expect]
last_tool_result_contains = "no-any"

[turns.reply]
text = "Done."
"#;

#[derive(Parser)]
#[command(
    name = "mockdog",
    version,
    about = "Deterministic, protocol-agnostic Mock LLM HTTP/SSE server for AI coding agent harnesses"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Write a starter mockdog.scenario.toml file in the current directory
    Init {
        #[arg(default_value = "mockdog.scenario.toml")]
        path: PathBuf,
    },
    /// Parse and statically validate a TOML or JSON scenario file
    Validate { path: PathBuf },
    /// Run the local Mock LLM HTTP/SSE server for a scenario file
    Serve {
        path: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Print only the bound port number to stdout (useful for scripts/CI)
        #[arg(long)]
        print_port: bool,
        /// Exit when stdin closes. A wrapper keeps stdin open, so mockdog stops when the
        /// process that started it dies, even from SIGKILL
        #[arg(long)]
        exit_on_stdin_close: bool,
    },
    /// Start mockdog for a scenario, run a command with MOCKDOG_URL and MOCKDOG_PORT, then verify
    Run {
        path: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Command and arguments to run (pass after `--`)
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Init { path } => cmd_init(&path),
        Commands::Validate { path } => cmd_validate(&path),
        Commands::Serve {
            path,
            host,
            port,
            print_port,
            exit_on_stdin_close,
        } => run_async(cmd_serve(
            &path,
            &host,
            port,
            print_port,
            exit_on_stdin_close,
        )),
        Commands::Run {
            path,
            host,
            port,
            command,
        } => run_async(cmd_run(&path, &host, port, &command)),
    }
}

fn run_async<F: Future<Output = ExitCode>>(fut: F) -> ExitCode {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(fut),
        Err(err) => {
            eprintln!("error: failed to start runtime: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_init(path: &Path) -> ExitCode {
    if path.exists() {
        eprintln!("error: {} already exists", path.display());
        return ExitCode::FAILURE;
    }
    if let Err(err) = fs::write(path, STARTER_SCENARIO_TOML) {
        eprintln!("error: failed to write {}: {err}", path.display());
        return ExitCode::FAILURE;
    }
    println!("created {}", path.display());
    ExitCode::SUCCESS
}

fn cmd_validate(path: &Path) -> ExitCode {
    match load_and_validate(path) {
        Ok(scenario) => {
            println!(
                "valid: {} ({} turn{})",
                scenario.name.as_deref().unwrap_or("unnamed"),
                scenario.turns.len(),
                if scenario.turns.len() == 1 { "" } else { "s" }
            );
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

async fn cmd_serve(
    path: &Path,
    host: &str,
    port: u16,
    print_port: bool,
    exit_on_stdin_close: bool,
) -> ExitCode {
    let scenario = match load_and_validate(path) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    let handle = match start_server(host, port, scenario).await {
        Ok(h) => h,
        Err(err) => {
            eprintln!("error: failed to bind {host}:{port}: {err}");
            return ExitCode::FAILURE;
        }
    };

    if print_port {
        println!("{}", handle.addr().port());
    } else {
        eprintln!("mockdog listening on {}", handle.base_url());
        eprintln!(
            "inspect transcript: {}/__mockdog/transcript",
            handle.base_url()
        );
    }

    tokio::select! {
        () = ctrl_c() => {}
        () = stdin_closed(), if exit_on_stdin_close => {}
    }
    handle.shutdown().await;
    ExitCode::SUCCESS
}

/// Resolves on Ctrl-C. If the listener cannot start, it never resolves.
async fn ctrl_c() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("warning: ctrl-c listener failed: {err}");
        std::future::pending::<()>().await;
    }
}

/// Resolves when stdin reaches its end or fails. A thread reads it, so the runtime stays free.
async fn stdin_closed() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        // `io::copy` retries reads that a signal interrupts (EINTR), so only EOF or an error ends it.
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = tx.send(());
    });
    let _ = rx.await;
}

/// Listens for SIGTERM from the moment `listen` returns. Other platforms have no SIGTERM.
struct Terminated {
    #[cfg(unix)]
    signal: Option<tokio::signal::unix::Signal>,
}

impl Terminated {
    fn listen() -> Self {
        Self {
            #[cfg(unix)]
            signal: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok(),
        }
    }

    /// Resolves on SIGTERM. If the listener could not start, it never resolves.
    async fn recv(&mut self) {
        #[cfg(unix)]
        if let Some(signal) = &mut self.signal {
            signal.recv().await;
            return;
        }
        std::future::pending::<()>().await;
    }
}

async fn cmd_run(path: &Path, host: &str, port: u16, command: &[String]) -> ExitCode {
    let scenario = match load_and_validate(path) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    let handle = match start_server(host, port, scenario).await {
        Ok(h) => h,
        Err(err) => {
            eprintln!("error: failed to bind {host}:{port}: {err}");
            return ExitCode::FAILURE;
        }
    };

    // Listen before the command starts. A SIGTERM in between would kill mockdog only.
    let mut terminated = Terminated::listen();
    let program = &command[0];
    let mut child = match tokio::process::Command::new(program)
        .args(&command[1..])
        .env("MOCKDOG_URL", handle.base_url())
        .env("MOCKDOG_PORT", handle.addr().port().to_string())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            eprintln!("error: failed to run {program}: {err}");
            handle.shutdown().await;
            return ExitCode::FAILURE;
        }
    };

    let status = tokio::select! {
        res = child.wait() => wait_result(program, res),
        () = ctrl_c() => {
            // In a terminal the child gets the same SIGINT. Give it time to clean up.
            if tokio::time::timeout(INTERRUPT_GRACE, child.wait()).await.is_err() {
                // `kill` also waits for the child to exit.
                let _ = child.kill().await;
            }
            handle.shutdown().await;
            return ExitCode::from(EXIT_INTERRUPTED);
        }
        () = terminated.recv() => {
            // Only mockdog got the signal (a CI timeout or `kill`), so stop the command too.
            let _ = child.kill().await;
            handle.shutdown().await;
            return ExitCode::from(EXIT_TERMINATED);
        }
    };

    let summary = handle.summary();
    handle.shutdown().await;

    let Some(status) = status else {
        return ExitCode::FAILURE;
    };

    let problems = summary.problems();
    if !problems.is_empty() {
        eprintln!("mockdog: scenario verification failed:");
        for problem in problems {
            eprintln!("  - {problem}");
        }
        if !status.success() {
            eprintln!("mockdog: command exited with {status}");
        }
        return ExitCode::FAILURE;
    }

    if !status.success() {
        return child_exit_code(status);
    }

    ExitCode::SUCCESS
}

fn wait_result(program: &str, res: std::io::Result<ExitStatus>) -> Option<ExitStatus> {
    match res {
        Ok(status) => Some(status),
        Err(err) => {
            eprintln!("error: failed to wait for {program}: {err}");
            None
        }
    }
}

/// Maps the child status to our exit code. A child killed by signal N gives 128 + N, like a shell.
fn child_exit_code(status: ExitStatus) -> ExitCode {
    if let Some(code) = status.code() {
        return u8::try_from(code)
            .map(ExitCode::from)
            .unwrap_or(ExitCode::FAILURE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            eprintln!("mockdog: command exited with {status}");
            return u8::try_from(128 + signal)
                .map(ExitCode::from)
                .unwrap_or(ExitCode::FAILURE);
        }
    }
    ExitCode::FAILURE
}

fn load_and_validate(path: &Path) -> Result<mockdog_core::Scenario, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("error: failed to read {}: {err}", path.display()))?;
    let format = detect_format(path);
    parse_scenario(&raw, format).map_err(|err| match err {
        ParseScenarioError::Invalid(errs) => {
            let mut msg = format!("validation failed for {}:", path.display());
            for err in errs {
                msg.push_str(&format!("\n  - {err}"));
            }
            msg
        }
        other => format!("error: {other}"),
    })
}

fn detect_format(path: &Path) -> ScenarioFormat {
    match path.extension().and_then(|e| e.to_str()) {
        Some("json") => ScenarioFormat::Json,
        _ => ScenarioFormat::Toml,
    }
}
