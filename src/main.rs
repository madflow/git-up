mod git;
mod hooks;
mod update;
mod version;

use std::io::{self, IsTerminal};
use std::process::ExitCode;

use git::Git;

const USAGE: &str = "usage: git-up [-h] [-V] [-q] [--no-fetch] [-p] [--branch-sort KEY]";
const HELP: &str = "\
A nicer `git pull`.

options:
  -h, --help          show this help message and exit
  -V, --version       Show version (and if there is a newer version).
  -q, --quiet         Be quiet, only print error messages.
  --no-fetch, --no-f  Don't try to fetch from origin.
  -p, --push          Push the changes after pulling successfully.
  --branch-sort KEY   Sort branches by a git-for-each-ref field, e.g.
                      '-committerdate'.";

#[derive(Default, Debug)]
struct Options {
    help: bool,
    version: bool,
    quiet: bool,
    no_fetch: bool,
    push: bool,
    sort: Option<String>,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut unknown = Vec::new();
        const LONG: &[&str] = &[
            "help",
            "version",
            "quiet",
            "no-fetch",
            "no-f",
            "push",
            "branch-sort",
        ];
        while let Some(argument) = args.next() {
            if let Some(long) = argument.strip_prefix("--").filter(|arg| !arg.is_empty()) {
                let (name, value) = long
                    .split_once('=')
                    .map_or((long, None), |(name, val)| (name, Some(val)));
                let resolved = if LONG.contains(&name) {
                    name
                } else {
                    let matches: Vec<_> = LONG
                        .iter()
                        .copied()
                        .filter(|option| option.starts_with(name))
                        .collect();
                    match matches.as_slice() {
                        [name] => *name,
                        [] => {
                            unknown.push(argument);
                            continue;
                        }
                        choices => {
                            return Err(format!(
                                "ambiguous option: --{name} could match --{}",
                                choices.join(", --")
                            ))
                        }
                    }
                };
                if resolved == "branch-sort" {
                    let value = match value {
                        Some(value) => value.into(),
                        None => args
                            .next()
                            .filter(|arg| !arg.starts_with('-') || arg == "-")
                            .ok_or("argument --branch-sort: expected one argument")?,
                    };
                    options.sort = Some(value);
                    continue;
                }
                if let Some(value) = value {
                    return Err(format!(
                        "argument --{resolved}: ignored explicit argument '{value}'"
                    ));
                }
                match resolved {
                    "help" => {
                        options.help = true;
                        break;
                    }
                    "version" => options.version = true,
                    "quiet" => options.quiet = true,
                    "no-fetch" | "no-f" => options.no_fetch = true,
                    "push" => options.push = true,
                    _ => unreachable!(),
                }
            } else if let Some(short) = argument
                .strip_prefix('-')
                .filter(|arg| !arg.is_empty() && *arg != "-")
            {
                if !short.starts_with(['h', 'V', 'q', 'p']) {
                    unknown.push(argument);
                    continue;
                }
                for flag in short.chars() {
                    match flag {
                        'h' => options.help = true,
                        'V' => options.version = true,
                        'q' => options.quiet = true,
                        'p' => options.push = true,
                        other => return Err(format!("unrecognized argument: -{other}")),
                    }
                }
                if options.help {
                    break;
                }
            } else {
                let end = argument == "--";
                unknown.push(argument);
                if end {
                    unknown.extend(args);
                    break;
                }
            }
        }
        if !options.help && !unknown.is_empty() {
            return Err(format!("unrecognized arguments: {}", unknown.join(" ")));
        }
        Ok(options)
    }
}

fn paint(text: &str, code: &str, stderr: bool) -> String {
    let terminal = if stderr {
        io::stderr().is_terminal()
    } else {
        io::stdout().is_terminal()
    };
    let allowed = std::env::var_os("NO_COLOR").is_none()
        && (std::env::var_os("FORCE_COLOR").is_some()
            || terminal && std::env::var("TERM").as_deref() != Ok("dumb"));
    if !code.is_empty() && allowed {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.into()
    }
}

fn main() -> ExitCode {
    let arguments = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned());
    let options = match Options::parse(arguments) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{USAGE}\ngit-up: error: {error}");
            return ExitCode::from(2);
        }
    };
    if options.help {
        println!("{USAGE}\n\n{HELP}");
        return ExitCode::SUCCESS;
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            eprintln!("Could not find the working directory: {error}");
            return ExitCode::FAILURE;
        }
    };
    let git = Git::new(cwd);
    if options.version {
        version::show(&git);
        return ExitCode::SUCCESS;
    }
    match update::run(&git, &options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.interrupted => ExitCode::from(130),
        Err(error) => {
            error.report();
            ExitCode::FAILURE
        }
    }
}
