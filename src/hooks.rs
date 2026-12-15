use std::io;
use std::process::{Command, ExitStatus, Stdio};

use crate::git::{interrupted, Failure, Git, Result};

fn stdout(command: &mut Command, quiet: bool) {
    if quiet {
        command.stdout(Stdio::null());
    }
}

pub(crate) fn resolve(
    git: &Git,
    script: &str,
    branch: &str,
    target: &str,
    quiet: bool,
) -> io::Result<ExitStatus> {
    let mut command = shell(script);
    git.environment(&mut command);
    command
        .env("GITUP_BRANCH", branch)
        .env("GITUP_TARGET", target)
        .env("GITUP_REPO_PATH", &git.cwd);
    stdout(&mut command, quiet);
    command.status()
}

#[cfg(not(windows))]
fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[cfg(windows)]
fn shell(script: &str) -> Command {
    use std::os::windows::process::CommandExt;

    let mut command = Command::new(std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into()));
    command
        .args(["/D", "/S", "/C"])
        .raw_arg(format!("\"{script}\""));
    command
}

pub(crate) fn log(git: &Git, script: &str, branch: &str, target: &str, quiet: bool) -> Result<()> {
    let status = log_status(git, script, branch, target, quiet)
        .map_err(|error| Failure::io("Could not run the log hook", error))?;
    if interrupted(status) {
        let mut failure = Failure::new("Interrupted");
        failure.interrupted = true;
        return Err(failure);
    }
    // PyGitUp ignores the log hook's ordinary exit status.
    Ok(())
}

#[cfg(not(windows))]
fn log_status(
    git: &Git,
    script: &str,
    branch: &str,
    target: &str,
    quiet: bool,
) -> io::Result<ExitStatus> {
    let escape = |name: &str| name.replace('$', "\\$").replace('\x60', "\\\x60");
    let mut command = shell(&format!("set -f; IFS=; {script}"));
    command.args(["git-up", &escape(branch), &escape(target)]);
    git.environment(&mut command);
    stdout(&mut command, quiet);
    command.status()
}

#[cfg(windows)]
fn log_status(
    git: &Git,
    script: &str,
    branch: &str,
    target: &str,
    quiet: bool,
) -> io::Result<ExitStatus> {
    use std::io::Write;

    let mut batch = tempfile::Builder::new()
        .prefix("GitUp.")
        .suffix(".bat")
        .tempfile()?;
    batch.write_all(b"@echo off\r\nsetlocal enabledelayedexpansion\r\n")?;
    batch.write_all(windows_batch_body(script).replace('\n', "\r\n").as_bytes())?;
    batch.write_all(b"\r\n")?;
    let path = batch.into_temp_path();

    // Delayed expansion treats the branch names as data, not cmd syntax.
    let mut command = shell("\"%GITUP_SCRIPT%\"");
    git.environment(&mut command);
    command
        .env("GITUP_SCRIPT", path.as_os_str())
        .env("GITUP_ARG1", branch)
        .env("GITUP_ARG2", target);
    stdout(&mut command, quiet);
    command.status()
}

#[cfg(any(windows, test))]
fn windows_batch_body(script: &str) -> String {
    let mut characters = script.chars().peekable();
    let mut result = String::new();
    while let Some(character) = characters.next() {
        match character {
            '$' | '%' if characters.peek().is_some_and(char::is_ascii_digit) => {
                result.push_str("!GITUP_ARG");
                while characters.peek().is_some_and(char::is_ascii_digit) {
                    result.push(characters.next().unwrap());
                }
                result.push('!');
            }
            '%' => result.push_str("%%"),
            '!' => result.push_str("^!"),
            ';' => {
                result.push('\n');
                characters.next_if_eq(&' ');
            }
            otherwise => result.push(otherwise),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::windows_batch_body;

    #[test]
    fn windows_batch_rewrites_parameters_and_formats() {
        assert_eq!(
            windows_batch_body("echo %1 $2; git log --pretty=format:\"%h!\""),
            "echo !GITUP_ARG1! !GITUP_ARG2!\ngit log --pretty=format:\"%%h^!\"",
        );
    }
}
