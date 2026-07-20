//! The single command-line entry point for reproducible AUD workflows.
//!
//! Keeping the dispatcher here, rather than introducing one binary per stage,
//! gives later commands one stable place to apply run provenance and exit-code
//! conventions.  It deliberately remains hand-rolled: every subcommand owns
//! its small option parser, so the crate needs no command-line dependency.

use std::process::ExitCode;

use aud::leverage::{render_report, run_stage_one};
use aud::mincost::{
    self, ARTIFACT_FILENAME, CliOptions, DEFAULT_ARTIFACT_DIRECTORY, load_base_complexity_artifact,
};

const USAGE: &str = "\
usage: aud <subcommand> [options]

Subcommands:
  mincost        Generate immutable exact base-complexity tables
  leverage-gate  Run the manual leverage/debt stop-go gate
  taskgen        Generate structured task streams (not yet implemented)
  manifest  Build benchmark manifests (not yet implemented)
  price     Price tasks under a search library (not yet implemented)
  mine      Mine abstractions from solved programs (not yet implemented)
  run       Run a continual-learning experiment (not yet implemented)
  analyze   Analyze completed experiment runs (not yet implemented)";

const FUTURE_SUBCOMMANDS: [&str; 6] = ["taskgen", "manifest", "price", "mine", "run", "analyze"];

fn main() -> ExitCode {
    dispatch(std::env::args().skip(1).collect())
}

fn dispatch(arguments: Vec<String>) -> ExitCode {
    let Some((subcommand, remaining)) = arguments.split_first() else {
        print_usage();
        return ExitCode::from(2);
    };

    match subcommand.as_str() {
        "--help" | "-h" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        "mincost" => run_mincost(remaining),
        "leverage-gate" => run_leverage_gate(remaining),
        command if FUTURE_SUBCOMMANDS.contains(&command) => {
            eprintln!("aud {command}: not yet implemented");
            ExitCode::FAILURE
        }
        command => {
            eprintln!("aud: unknown subcommand: {command}");
            print_usage_to_stderr();
            ExitCode::from(2)
        }
    }
}

fn run_mincost(arguments: &[String]) -> ExitCode {
    if arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        println!("{}", mincost::USAGE);
        return ExitCode::SUCCESS;
    }

    let options = match CliOptions::parse(arguments.iter().cloned()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("aud mincost: {error}");
            if !error.contains(mincost::USAGE) {
                eprintln!("\n{}", mincost::USAGE);
            }
            return ExitCode::from(2);
        }
    };

    match mincost::run_cli(&options) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("aud mincost: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_leverage_gate(arguments: &[String]) -> ExitCode {
    let mut output_path = None;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--help" | "-h" => {
                println!(
                    "usage: aud leverage-gate [--output PATH]\n\nRuns separate pilot and held-out pools; it never reads or writes benchmark manifests."
                );
                return ExitCode::SUCCESS;
            }
            "--output" => {
                let Some(path) = arguments.get(index + 1) else {
                    eprintln!("aud leverage-gate: --output requires a path");
                    return ExitCode::from(2);
                };
                output_path = Some(path);
                index += 1;
            }
            argument => {
                eprintln!("aud leverage-gate: unknown option {argument}");
                return ExitCode::from(2);
            }
        }
        index += 1;
    }
    let path = std::path::Path::new(DEFAULT_ARTIFACT_DIRECTORY).join(ARTIFACT_FILENAME);
    let tables = match load_base_complexity_artifact(&path) {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("aud leverage-gate: {error}");
            return ExitCode::FAILURE;
        }
    };
    let report = match run_stage_one(&tables) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("aud leverage-gate: {error}");
            return ExitCode::FAILURE;
        }
    };
    let text = render_report(&report);
    print!("{text}");
    if let Some(path) = output_path
        && let Err(error) = std::fs::write(path, text)
    {
        eprintln!("aud leverage-gate: could not write {}: {error}", path);
        return ExitCode::FAILURE;
    }
    if report.positive_transfer_passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn print_usage() {
    println!("{USAGE}");
}

fn print_usage_to_stderr() {
    eprintln!("{USAGE}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_subcommands_are_usage_errors() {
        assert_eq!(dispatch(vec!["badcmd".to_owned()]), ExitCode::from(2));
    }

    #[test]
    fn reserved_subcommands_are_not_usage_errors() {
        assert_eq!(dispatch(vec!["taskgen".to_owned()]), ExitCode::FAILURE);
    }

    #[test]
    fn mincost_help_succeeds_without_generating_artifacts() {
        assert_eq!(
            dispatch(vec!["mincost".to_owned(), "--help".to_owned()]),
            ExitCode::SUCCESS
        );
    }
}
