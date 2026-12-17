//! Mock LLM server for tests of AI CLIs and their hooks.
//!
//! The `mockdog` binary wraps this library. Rust tests can start the server themselves and
//! check the scenario after the CLI exits. Turn off the default `cli` feature to skip the
//! binary and its dependencies:
//!
//! ```toml
//! [dev-dependencies]
//! mockdog = { version = "0.1", default-features = false }
//! ```
//!
//! [`mockdog_core`] is re-exported, so one dependency is enough.
//!
//! ```
//! use mockdog::mockdog_core::{ScenarioFormat, parse_scenario};
//! use mockdog::server::{start_server, verify_summary};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! let scenario = parse_scenario(
//!     "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"Done.\"\n",
//!     ScenarioFormat::Toml,
//! )
//! .unwrap();
//! let server = start_server("127.0.0.1", 0, scenario).await.unwrap();
//!
//! // Run the CLI here with its base URL set to `server.base_url()`.
//!
//! let problems = verify_summary(&server.summary());
//! assert_eq!(problems, ["expected 1 main turn(s) to be consumed, got 0"]);
//! server.shutdown().await;
//! # }
//! ```

#![warn(missing_docs)]

pub use mockdog_core;

pub mod server;
