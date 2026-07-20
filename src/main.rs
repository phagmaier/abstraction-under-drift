//! The single command-line entry point for reproducible AUD workflows.
//!
//! Keeping the dispatcher here, rather than introducing one binary per stage,
//! gives later commands one stable place to apply run provenance and exit-code
//! conventions.  It deliberately remains hand-rolled: every subcommand owns
//! its small option parser, so the crate needs no command-line dependency.

use std::process::ExitCode;

use aud::mincost::{self, CliOptions};

const USAGE: &str = "\
usage: aud <subcommand> [options]

Subcommands:
  mincost   Generate immutable exact base-complexity tables
  taskgen   Generate structured task streams (not yet implemented)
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
