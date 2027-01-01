#![forbid(unsafe_code)]

//! The Kvist command-line interface.
//!
//! The binary owns process exit codes and standard-error output. This crate
//! owns command parsing, dispatch, and domain errors so those behaviors remain
//! testable without spawning a process.

#[cfg(not(target_os = "linux"))]
compile_error!("Kvist currently supports Linux only");

pub mod acquisition;
pub mod agent;
pub mod agn;
pub mod artifacts;
pub mod authoring;
pub mod bark;
pub mod cli;
pub mod component_documents;
pub mod config;
pub mod context;
mod contract_tests;
pub mod conversion_state;
pub mod convert;
pub mod discovery;
mod error;
pub(crate) mod file_io;
mod filesystem;
pub mod forma;
pub mod help;
pub mod import;
pub mod init;
pub(crate) mod interruptible_stdin;
mod krona;
pub mod language_vendoring;
pub mod language_verification;
pub mod live_verification;
pub mod logging;
mod markdown_structure;
pub mod model_settings;
pub mod observed_intent;
pub mod output_format;
pub mod presentation;
pub mod project_state;
pub mod prompt_input;
pub mod repair;
pub mod reverse_discovery;
pub mod run_reporting;
mod rust_readiness;
pub mod sandbox;
pub mod skott_embedded;
pub mod status;
pub mod status_diagnostics;
pub mod task_commands;
pub mod task_queue;
pub mod toolchain;
pub mod tree;
pub mod validate;
pub mod vcs;
pub mod vcs_commit;
pub mod vendor_command;
pub mod vendoring;
pub mod wizard;
mod workspace_feed;

use clap::Parser;
use std::io::{self, IsTerminal};

pub use error::{KvistError, RefinementReferral, Result};
pub use logging::{init_logging, init_test_logging};

/// Parses process arguments and dispatches the requested command.
pub fn run() -> Result<cli::CommandOutput> {
    logging::init_logging();
    let shell = std::env::var_os(bark::response::SHELL_RESPONSE).is_some_and(|value| value == "1");
    let response_error = |source| KvistError::JsonResponse {
        source: Box::new(source),
        shell,
    };
    match cli::Cli::try_parse() {
        // In the shell the response is wrapped as a JSON error record
        // for Bark to render; on the command line the same structured
        // error is printed, so callers can always parse what they get.
        // Every result — success or failure — is one compact JSON
        // line; the binary never renders Markdown or YAML.
        Ok(cli) if shell => cli::execute_for_shell(cli).map_err(response_error),
        Ok(cli)
            if cli.command.is_none()
                && !cli.json
                && cli.format.is_none()
                && io::stdin().is_terminal()
                && io::stdout().is_terminal() =>
        {
            krona::launch().map_err(response_error)
        }
        Ok(cli) => {
            // `--format` is accepted for Bark to parse and honour at
            // its own boundary; the CLI itself always emits JSON.
            let _ = cli.format;
            cli::execute(cli.command, cli.json).map_err(response_error)
        }
        Err(error) => {
            let error = KvistError::from(error);
            Err(response_error(error))
        }
    }
}
