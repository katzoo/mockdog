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
//! [`server::spawn`] runs the server on its own thread, so the test can run the CLI with
//! `std::process::Command`, which blocks. `mockdog` re-exports [`mockdog_core`], so one
//! dependency is enough.
//!
//! ```
//! use mockdog::mockdog_core::{ScenarioFormat, parse_scenario};
//!
//! let scenario = parse_scenario(
//!     "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"Done.\"\n",
//!     ScenarioFormat::Toml,
//! )?;
//! let server = mockdog::server::spawn(scenario)?;
//!
//! // Run the CLI here with its base URL set to `server.base_url()`.
//!
//! assert_eq!(server.problems(), ["expected 1 main turn(s) to be consumed, got 0"]);
//! server.stop();
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Tests that manage their own tokio runtime can use [`server::start_server`] instead. In
//! that case run the CLI with `tokio::process` or `spawn_blocking`. A call that blocks the
//! runtime's thread also stops the server: it cannot answer.

#![warn(missing_docs)]

pub use mockdog_core;

pub mod server;
