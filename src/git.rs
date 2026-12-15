use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::thread;

pub(crate) type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug)]
pub(crate) struct Failure {
    pub message: String,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    pub interrupted: bool,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            stdout: Vec::new(),
            stderr: Vec::new(),
            interrupted: false,
        }
    }

    pub fn io(context: &str, error: io::Error) -> Self {
        Self::new(format!("{context}: {error}"))
    }

    pub fn report(&self) {
        eprintln!("{}", crate::paint(&self.message, "31", true));
        if !self.stdout.is_empty() || !self.stderr.is_empty() {
            eprintln!("\nHere's what git said:\n");
            for bytes in [&self.stdout, &self.stderr] {
                if !bytes.is_empty() {
                    eprintln!("{}", String::from_utf8_lossy(bytes).trim_end());
                }
            }
        }
    }

    pub fn context(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Git {
    pub cwd: PathBuf,
    linked: bool,
    git_dir: Option<PathBuf>,
    work_tree: bool,
}

impl Git {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            linked: false,
            git_dir: None,
            work_tree: false,
        }
    }

    pub fn linked(cwd: PathBuf) -> Self {
        Self {
            linked: true,
            ..Self::new(cwd)
        }
    }

    pub fn environment(&self, command: &mut Command) {
        command.current_dir(&self.cwd);
        if self.linked {
            for name in [
                "GIT_DIR",
                "GIT_WORK_TREE",
                "GIT_COMMON_DIR",
                "GIT_INDEX_FILE",
            ] {
                command.env_remove(name);
            }
        }
        if let Some(path) = &self.git_dir {
            command.env("GIT_DIR", path);
        }
        if self.work_tree {
            command.env("GIT_WORK_TREE", &self.cwd);
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        self.environment(&mut command);
        command
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::inherit());
        command
    }

    pub fn discover(&self) -> Result<Self> {
        let output = self
            .command(&["rev-parse", "--show-toplevel"])
            .output()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    Failure::new("The git executable could not be found")
                } else {
                    Failure::io("Could not run git", error)
                }
            })?;
        if !output.status.success() {
            return Err(Failure::new("We don't seem to be in a git repository."));
        }
        let mut repo = Self::new(git_path(line_ending(&output.stdout)));
        // Moving to the repository root must not reinterpret a relative override.
        if std::env::var_os("GIT_DIR").is_some() {
            repo.git_dir = Some(git_path(line_ending(
                &self.run(&["rev-parse", "--absolute-git-dir"])?,
            )));
        }
        repo.work_tree = std::env::var_os("GIT_WORK_TREE").is_some();
        Ok(repo)
    }

    pub fn worktree_list(&self) -> Option<(Vec<u8>, u8)> {
        self.run(&["worktree", "list", "--porcelain", "-z"])
            .map(|output| (output, 0))
            .or_else(|_| {
                self.run(&["worktree", "list", "--porcelain"])
                    .map(|output| (output, b'\n'))
            })
            .ok()
    }

    pub fn primary_worktree(self) -> Self {
        // PyGitUp operates from the main worktree when invoked from a linked
        // one. A submodule or separate Git directory has no commondir file.
        if self.path("commondir").is_some_and(|path| path.is_file()) {
            if let Some((output, delimiter)) = self.worktree_list() {
                let mut fields = output.split(|&byte| byte == delimiter);
                if let Some(path) = fields
                    .next()
                    .and_then(|line| line.strip_prefix(b"worktree "))
                {
                    if fields.next() != Some(&b"bare"[..]) {
                        let main = Self::linked(git_path(path));
                        if main
                            .text(&["rev-parse", "--is-inside-work-tree"])
                            .as_deref()
                            .ok()
                            == Some("true")
                        {
                            return main;
                        }
                    }
                }
            }
        }
        self
    }

    pub fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let output = self
            .command(args)
            .output()
            .map_err(|error| Failure::io("Could not run git", error))?;
        check(args, output, false)
    }

    pub fn text(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(line_ending(&self.run(args)?)).into_owned())
    }

    pub fn config(&self, setting: &str) -> Option<String> {
        self.text(&["config", "--get", &format!("git-up.{setting}")])
            .ok()
            .filter(|value| !value.is_empty())
    }

    pub fn stream(&self, args: &[&str], quiet: bool, show_stderr: bool) -> Result<()> {
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Failure::io("Could not run git", error))?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        // Both pipes must be drained concurrently, including when output is hidden.
        let (status, stdout, stderr) = thread::scope(|scope| {
            let out = scope.spawn(|| pump(stdout, (!quiet).then(io::stdout)));
            let err = scope.spawn(|| pump(stderr, show_stderr.then(io::stderr)));
            (child.wait(), out.join().unwrap(), err.join().unwrap())
        });
        let status = status.map_err(|error| Failure::io("Could not wait for git", error))?;
        check(
            args,
            Output {
                status,
                stdout,
                stderr,
            },
            show_stderr,
        )
        .map(drop)
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let bytes = self.run(&["rev-parse", "--git-path", name]).ok()?;
        let path = git_path(line_ending(&bytes));
        Some(self.cwd.join(path))
    }

    pub fn active_branch(&self) -> Option<String> {
        self.text(&["symbolic-ref", "--quiet", "HEAD"])
            .ok()?
            .strip_prefix("refs/heads/")
            .map(str::to_owned)
    }
}

fn pump(mut source: impl Read, mut destination: Option<impl Write>) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut buffer = [0; 8192];
    let mut pending = 0;
    loop {
        let size = match source.read(&mut buffer[pending..]) {
            Ok(0) => break,
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let end = pending + size;
        captured.extend_from_slice(&buffer[pending..end]);
        pending = 0;
        if let Some(writer) = &mut destination {
            match write_utf8(writer, &buffer[..end]).and_then(|start| writer.flush().map(|_| start))
            {
                Ok(start) => {
                    pending = end - start;
                    buffer.copy_within(start..end, 0);
                }
                Err(_) => destination = None,
            }
        }
    }
    if let Some(writer) = &mut destination {
        if pending != 0 {
            let _ = writer
                .write_all("\u{fffd}".as_bytes())
                .and_then(|_| writer.flush());
        }
    }
    captured
}

// Like PyGitUp's incremental decoder, keep incomplete code points for the
// next read and replace invalid byte sequences instead of cutting output off.
fn write_utf8(writer: &mut impl Write, mut bytes: &[u8]) -> io::Result<usize> {
    let total = bytes.len();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(_) => {
                writer.write_all(bytes)?;
                return Ok(total);
            }
            Err(error) => {
                let valid = error.valid_up_to();
                writer.write_all(&bytes[..valid])?;
                bytes = &bytes[valid..];
                let Some(invalid) = error.error_len() else {
                    return Ok(total - bytes.len());
                };
                writer.write_all("\u{fffd}".as_bytes())?;
                bytes = &bytes[invalid..];
            }
        }
    }
}

fn check(args: &[&str], output: Output, shown_stderr: bool) -> Result<Vec<u8>> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    let status = output
        .status
        .code()
        .map_or_else(|| output.status.to_string(), |code| code.to_string());
    Err(Failure {
        message: format!("'git {}' returned exit status {status}", args.join(" ")),
        stdout: output.stdout,
        stderr: if shown_stderr {
            Vec::new()
        } else {
            output.stderr
        },
        interrupted: interrupted(output.status),
    })
}

pub(crate) fn interrupted(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if status.signal() == Some(2) {
            return true;
        }
    }
    status.code() == Some(130) || status.code() == Some(0xc000013a_u32 as i32)
}

pub(crate) fn line_ending(bytes: &[u8]) -> &[u8] {
    bytes
        .strip_suffix(b"\n")
        .map_or(bytes, |line| line.strip_suffix(b"\r").unwrap_or(line))
}

pub(crate) fn git_path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf()
    }
    #[cfg(not(unix))]
    {
        let raw = String::from_utf8_lossy(bytes);
        if raw.starts_with('/') && !raw.starts_with("//") {
            if let Ok(output) = Command::new("cygpath").args(["-m", raw.as_ref()]).output() {
                if output.status.success() {
                    return PathBuf::from(
                        String::from_utf8_lossy(line_ending(&output.stdout)).as_ref(),
                    );
                }
            }
        }
        PathBuf::from(raw.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_decodes_split_utf8_and_retains_raw_bytes() {
        let mut bytes = vec![b'x'; 8191];
        bytes.extend_from_slice("ü".as_bytes());
        bytes.extend_from_slice(b"\xff\xe2");
        let mut visible = Vec::new();
        assert_eq!(pump(&bytes[..], Some(&mut visible)), bytes);
        assert_eq!(visible, String::from_utf8_lossy(&bytes).as_bytes());
    }
}
