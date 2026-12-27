//! The binary an operator starts. It reads and checks the configuration; `serve` stops there until
//! the storage is wired to the HTTP service (#32).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use khairan_server::config::{self, Config, SECRET_VARIABLE};
use khairan_server::http::panic_report;

const USAGE: &str = "\
Usage: khairan-server <command>

Commands:
  serve --config <file>         Start the server
  check-config --config <file>  Read the configuration and report what is wrong, starting nothing
  version                       Print the version of this server
  help                          Print this help

This version serves nothing yet: its storage is not wired.";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Serve(PathBuf),
    CheckConfig(PathBuf),
    Version,
    Help,
}

/// Reads the arguments that follow the program's name. An argument that is not known, or one too
/// many, is an error: a mistyped command must not look as if it had been obeyed.
fn parse(args: &[OsString]) -> Result<Command, String> {
    let [first, rest @ ..] = args else {
        return Err("a command is missing".into());
    };
    // An argument that is not UTF-8 matches no command and no option: its lossy form is only shown.
    let (command, rest) = match first.to_str() {
        Some(name @ ("serve" | "check-config")) => {
            let [option, file, rest @ ..] = rest else {
                return Err(format!("{name} needs --config <file>"));
            };
            if option != "--config" {
                return Err(format!("unexpected argument: {}", option.to_string_lossy()));
            }
            let file = PathBuf::from(file);
            (if name == "serve" { Command::Serve(file) } else { Command::CheckConfig(file) }, rest)
        }
        Some("version" | "--version" | "-V") => (Command::Version, rest),
        Some("help" | "--help" | "-h") => (Command::Help, rest),
        _ => return Err(format!("unknown command: {}", first.to_string_lossy())),
    };
    match rest.first() {
        Some(extra) => Err(format!("unexpected argument: {}", extra.to_string_lossy())),
        None => Ok(command),
    }
}

/// The configuration, or every problem it has, printed.
fn load(file: PathBuf) -> Option<Config> {
    // A relative file is one typed on the command line, unlike the paths written inside it.
    let file = std::path::absolute(&file).unwrap_or(file);
    config::load(&file, std::env::var_os(SECRET_VARIABLE))
        .map_err(|problems| problems.iter().for_each(|problem| eprintln!("{problem}")))
        .ok()
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|panic| eprintln!("{}", panic_report(panic))));
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse(&args) {
        Ok(Command::Version) => println!("khairan-server {}", env!("CARGO_PKG_VERSION")),
        Ok(Command::Help) => println!("{USAGE}"),
        Ok(Command::CheckConfig(file)) => match load(file) {
            Some(_) => println!("the configuration is valid"),
            None => return ExitCode::FAILURE,
        },
        Ok(Command::Serve(file)) => {
            if load(file).is_some() {
                eprintln!("the configuration is valid, but this version cannot serve: its storage is not wired yet");
            }
            return ExitCode::FAILURE;
        }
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

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_command_is_read_in_each_of_its_forms() {
        for form in ["version", "--version", "-V"] {
            assert_eq!(parse(&args(&[form])), Ok(Command::Version));
        }
        for form in ["help", "--help", "-h"] {
            assert_eq!(parse(&args(&[form])), Ok(Command::Help));
        }
        assert_eq!(parse(&args(&["serve", "--config", "a.toml"])), Ok(Command::Serve("a.toml".into())));
        let check = parse(&args(&["check-config", "--config", "a.toml"]));
        assert_eq!(check, Ok(Command::CheckConfig("a.toml".into())));
    }

    #[test]
    fn a_missing_unknown_or_extra_argument_is_an_error() {
        assert_eq!(parse(&[]), Err("a command is missing".into()));
        assert_eq!(parse(&args(&["start"])), Err("unknown command: start".into()));
        assert_eq!(parse(&args(&["version", "now"])), Err("unexpected argument: now".into()));
        assert_eq!(parse(&args(&["serve"])), Err("serve needs --config <file>".into()));
        assert_eq!(parse(&args(&["serve", "--config"])), Err("serve needs --config <file>".into()));
        assert_eq!(parse(&args(&["serve", "--conf", "a"])), Err("unexpected argument: --conf".into()));
        assert_eq!(parse(&args(&["serve", "--config", "a", "b"])), Err("unexpected argument: b".into()));
    }
}
