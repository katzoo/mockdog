use clap::{Parser, Subcommand};
use mockdog::server::start_server;
use mockdog_core::{RedactionConfig, ScenarioFormat, parse_scenario, validate_scenario};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Init { path } => cmd_init(&path),
        Commands::Validate { path } => cmd_validate(&path),
        Commands::Serve {
            path,
            host,
            port,
            print_port,
        } => cmd_serve(&path, &host, port, print_port).await,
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

async fn cmd_serve(path: &Path, host: &str, port: u16, print_port: bool) -> ExitCode {
    let scenario = match load_and_validate(path) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    let handle = match start_server(host, port, scenario, RedactionConfig::default()).await {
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

    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("warning: ctrl-c listener failed: {err}");
    }
    handle.shutdown().await;
    ExitCode::SUCCESS
}

fn load_and_validate(path: &Path) -> Result<mockdog_core::Scenario, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("error: failed to read {}: {err}", path.display()))?;
    let format = detect_format(path);
    let scenario = parse_scenario(&raw, format).map_err(|err| format!("error: {err}"))?;
    if let Err(errs) = validate_scenario(&scenario) {
        let mut msg = format!("validation failed for {}:", path.display());
        for err in errs {
            msg.push_str(&format!("\n  - {err}"));
        }
        return Err(msg);
    }
    Ok(scenario)
}

fn detect_format(path: &Path) -> ScenarioFormat {
    match path.extension().and_then(|e| e.to_str()) {
        Some("json") => ScenarioFormat::Json,
        _ => ScenarioFormat::Toml,
    }
}
