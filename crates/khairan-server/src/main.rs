//! The binary an operator starts. It does nothing yet: the configuration file (#30) and the HTTP
//! service (#33) come next.

use std::process::ExitCode;

const USAGE: &str = "\
Usage: khairan-server <command>

Commands:
  version    Print the version of this server
  help       Print this help

This version serves nothing yet.";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Version,
    Help,
}

/// Reads the arguments that follow the program's name. An argument that is not known, or one too
/// many, is an error: a mistyped command must not look as if it had been obeyed.
fn parse(args: &[String]) -> Result<Command, String> {
    let [first, rest @ ..] = args else {
        return Err("a command is missing".into());
    };
    if let Some(extra) = rest.first() {
        return Err(format!("unexpected argument: {extra}"));
    }
    match first.as_str() {
        "version" | "--version" | "-V" => Ok(Command::Version),
        "help" | "--help" | "-h" => Ok(Command::Help),
        other => Err(format!("unknown command: {other}")),
    }
}

fn main() -> ExitCode {
    // An argument that is not UTF-8 matches no command: its lossy form is only shown.
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match parse(&args) {
        Ok(Command::Version) => println!("khairan-server {}", env!("CARGO_PKG_VERSION")),
        Ok(Command::Help) => println!("{USAGE}"),
        Err(reason) => {
            eprintln!("{reason}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn a_command_is_read_in_each_of_its_forms() {
        for form in ["version", "--version", "-V"] {
            assert_eq!(parse(&args(&[form])), Ok(Command::Version));
        }
        for form in ["help", "--help", "-h"] {
            assert_eq!(parse(&args(&[form])), Ok(Command::Help));
        }
    }

    #[test]
    fn a_missing_unknown_or_extra_argument_is_an_error() {
        assert_eq!(parse(&[]), Err("a command is missing".into()));
        assert_eq!(parse(&args(&["serve"])), Err("unknown command: serve".into()));
        assert_eq!(parse(&args(&["version", "now"])), Err("unexpected argument: now".into()));
    }
}
