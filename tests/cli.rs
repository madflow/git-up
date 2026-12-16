use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Repos {
    root: tempfile::TempDir,
    upstream: PathBuf,
    local: PathBuf,
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn command(program: &str, cwd: &Path, args: &[&str]) -> Output {
    Command::new(program)
        .current_dir(cwd)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.org")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.org")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}\n{}",
        stdout(&output),
        stderr(&output)
    );
    stdout(&output)
}

fn git(dir: &Path, args: &[&str]) -> String {
    ok(command("git", dir, args)).trim_end().to_owned()
}

fn up(dir: &Path, args: &[&str]) -> Output {
    command(env!("CARGO_BIN_EXE_git-up"), dir, args)
}

fn commit(dir: &Path, name: &str, contents: &str) -> String {
    fs::write(dir.join(name), contents).unwrap();
    git(dir, &["add", "--", name]);
    git(dir, &["commit", "-qm", contents]);
    git(dir, &["rev-parse", "HEAD"])
}

impl Repos {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let upstream = root.path().join("remote");
        let local = root.path().join("local");
        git(root.path(), &["init", "-q", "-b", "main", path(&upstream)]);
        git(
            &upstream,
            &["config", "receive.denyCurrentBranch", "ignore"],
        );
        commit(&upstream, "base", "base\n");
        git(root.path(), &["clone", "-q", path(&upstream), path(&local)]);
        Self {
            root,
            upstream,
            local,
        }
    }

    fn config(&self, key: &str, value: &str) {
        git(&self.local, &["config", &format!("git-up.{key}"), value]);
    }

    fn tracking(&self, branch: &str) {
        git(&self.local, &["branch", "--track", branch, "origin/main"]);
    }

    fn worktree(&self, branch: &str) -> PathBuf {
        self.tracking(branch);
        let tree = self.root.path().join("linked worktree");
        git(&self.local, &["worktree", "add", "-q", path(&tree), branch]);
        tree
    }
}

#[test]
fn cli_help_version_usage_and_repository_errors() {
    let repos = Repos::new();
    assert!(ok(up(repos.root.path(), &["--help"])).contains("--no-f"));
    repos.config("updates.check", "false");
    assert_eq!(
        ok(up(&repos.local, &["-qV"])).trim_end(),
        concat!("GitUp version is: v", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(up(&repos.local, &["--unknown"]).status.code(), Some(2));
    assert_eq!(
        up(&repos.local, &["--branch-sort", "-committerdate"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(up(repos.root.path(), &[]).status.code(), Some(1));
    let untracked = up(&repos.upstream, &["-q"]);
    assert_eq!(untracked.status.code(), Some(1));
    assert!(stderr(&untracked).contains("tracking information"));
}

#[test]
fn current_and_unchecked_branches_fast_forward_from_a_subdirectory() {
    let repos = Repos::new();
    repos.tracking("aaa");
    let before = git(&repos.local, &["rev-parse", "HEAD"]);
    let incoming = commit(&repos.upstream, "remote", "incoming\n");
    let subdir = repos.local.join("subdir");
    fs::create_dir(&subdir).unwrap();
    assert_eq!(
        ok(up(&subdir, &["--no-f"])).matches("up to date").count(),
        2
    );
    repos.config("rebase.show-hashes", "true");
    let output = ok(up(&subdir, &[]));
    assert_eq!(
        output
            .matches(&format!(
                "fast-forwarding... {}..{}",
                &before[..7],
                &incoming[..7]
            ))
            .count(),
        2
    );
    assert_eq!(git(&repos.local, &["rev-parse", "aaa"]), incoming);
    assert_eq!(git(&repos.local, &["rev-parse", "HEAD"]), incoming);
    assert_eq!(git(&repos.local, &["branch", "--show-current"]), "main");
    assert_eq!(
        fs::read_to_string(repos.local.join("remote")).unwrap(),
        "incoming\n"
    );
}

#[test]
fn external_git_directory_and_detached_head() {
    let repos = Repos::new();
    let work = repos.root.path().join("external working tree");
    let metadata = repos.root.path().join("metadata");
    git(
        repos.root.path(),
        &[
            "clone",
            "-q",
            "--separate-git-dir",
            path(&metadata),
            path(&repos.upstream),
            path(&work),
        ],
    );
    let incoming = commit(&repos.upstream, "remote", "incoming\n");
    assert!(ok(up(&work, &[])).contains("fast-forwarding"));
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), incoming);
    git(&work, &["checkout", "--detach", "-q"]);
    let output = up(&work, &["--no-fetch"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("not currently on a branch"));
}

#[test]
fn diverged_rebase_restores_original_branch_and_dirty_files() {
    let repos = Repos::new();
    repos.tracking("topic");
    git(&repos.local, &["checkout", "-q", "topic"]);
    commit(&repos.local, "topic", "local commit\n");
    git(&repos.local, &["checkout", "-q", "main"]);
    fs::write(repos.local.join("base"), "dirty\n").unwrap();
    fs::write(repos.local.join("untracked"), "leave me\n").unwrap();
    let incoming = commit(&repos.upstream, "remote", "incoming\n");
    repos.config("rebase.auto", "false");
    assert!(ok(up(&repos.local, &[])).contains("topic  diverged"));
    repos.config("rebase.auto", "true");
    let output = ok(up(&repos.local, &["--no-fetch"]));
    for message in [
        "topic  rebasing",
        "stashing 1 change",
        "returning to main",
        "unstashing",
    ] {
        assert!(output.contains(message), "{output}");
    }
    assert_eq!(
        git(&repos.local, &["merge-base", "topic", "origin/main"]),
        incoming
    );
    assert_eq!(git(&repos.local, &["branch", "--show-current"]), "main");
    assert_eq!(
        fs::read_to_string(repos.local.join("base")).unwrap(),
        "dirty\n"
    );
    assert!(repos.local.join("untracked").exists());
    assert!(git(&repos.local, &["stash", "list"]).is_empty());
}

#[test]
fn local_tracking_sort_and_deleted_targets() {
    let repos = Repos::new();
    git(&repos.local, &["branch", "--track", "local/up", "main"]);
    git(&repos.local, &["config", "branch.sort", "-refname"]);
    let output = ok(up(&repos.local, &["--no-fetch"]));
    assert!(output.starts_with("local/up"));
    repos.config("branch.sort", "-refname");
    assert!(ok(up(&repos.local, &["--no-fetch"])).starts_with("main"));
    assert!(ok(up(&repos.local, &["--no-fetch", "--branch-sort=refname"])).starts_with("local/up"));
    let output = up(&repos.local, &["--branch-sort=bogus"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Failed to sort branches by 'bogus'."));
    git(&repos.local, &["remote", "remove", "origin"]);
    let oid = commit(&repos.local, "only-local", "local target\n");
    assert!(ok(up(&repos.local, &[])).contains("fast-forwarding"));
    assert_eq!(git(&repos.local, &["rev-parse", "local/up"]), oid);

    git(&repos.upstream, &["branch", "gone"]);
    git(
        &repos.local,
        &["remote", "add", "origin", path(&repos.upstream)],
    );
    git(&repos.local, &["fetch", "-q", "origin"]);
    git(&repos.local, &["branch", "--track", "gone", "origin/gone"]);
    git(&repos.upstream, &["branch", "-D", "gone"]);
    repos.config("fetch.prune", "false");
    assert!(!ok(up(&repos.local, &[])).contains("doesn't exist"));
    repos.config("fetch.prune", "true");
    assert!(ok(up(&repos.local, &[])).contains("error: remote branch doesn't exist"));
}

#[test]
fn fetch_scope_progress_and_errors() {
    let repos = Repos::new();
    let other = repos.root.path().join("other");
    git(
        repos.root.path(),
        &["clone", "-q", path(&repos.upstream), path(&other)],
    );
    git(&repos.local, &["remote", "add", "other", path(&other)]);
    let incoming = commit(&other, "remote2", "another remote\n");
    assert!(up(&repos.local, &[]).status.success());
    assert!(!command(
        "git",
        &repos.local,
        &["show-ref", "--verify", "refs/remotes/other/main"]
    )
    .status
    .success());
    repos.config("fetch.all", "true");
    repos.config("fetch.progress", "true");
    let output = up(&repos.local, &[]);
    assert!(output.status.success());
    assert!(stderr(&output).contains("other/main"));
    assert_eq!(git(&repos.local, &["rev-parse", "other/main"]), incoming);
    git(&other, &["branch", "branch-progress"]);
    let output = up(&repos.local, &["--quiet"]);
    assert!(stdout(&output).is_empty() && stderr(&output).is_empty());
    git(
        &repos.local,
        &["remote", "set-url", "other", "missing-remote"],
    );
    for args in [&[][..], &["--quiet"][..]] {
        let output = up(&repos.local, args);
        let errors = stderr(&output);
        assert_eq!(output.status.code(), Some(1));
        assert!(errors.contains("`git fetch` failed"), "{errors}");
        assert_eq!(
            errors
                .matches("does not appear to be a git repository")
                .count(),
            1,
            "{errors}"
        );
    }
}

#[test]
fn push_option_and_auto_push_all_with_tags() {
    let repos = Repos::new();
    let first = commit(&repos.local, "pushed", "manual push\n");
    assert!(ok(up(&repos.local, &[])).contains("ahead of upstream"));
    assert_ne!(git(&repos.upstream, &["rev-parse", "main"]), first);
    assert!(ok(up(&repos.local, &["-p"])).contains("pushing..."));
    assert_eq!(git(&repos.upstream, &["rev-parse", "main"]), first);
    git(&repos.local, &["branch", "extra"]);
    git(&repos.local, &["tag", "tag-one"]);
    repos.config("push.auto", "true");
    repos.config("push.all", "true");
    repos.config("push.tags", "true");
    ok(up(&repos.local, &[]));
    assert_eq!(git(&repos.upstream, &["rev-parse", "extra"]), first);
    assert_eq!(git(&repos.upstream, &["rev-parse", "tag-one"]), first);
}

#[test]
fn linked_worktree_fast_forward_rebase_and_skip_in_progress() {
    let repos = Repos::new();
    let tree = repos.worktree("topic");
    let first = commit(&repos.upstream, "remote", "incoming\n");
    fs::write(tree.join("base"), "worktree changes\n").unwrap();
    assert_eq!(
        ok(up(&repos.local, &[])).matches("fast-forwarding").count(),
        2
    );
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]), first);
    assert_eq!(
        fs::read_to_string(tree.join("base")).unwrap(),
        "worktree changes\n"
    );
    commit(&tree, "base", "linked commit\n");
    let second = commit(&repos.upstream, "second", "incoming again\n");
    assert!(ok(up(&tree, &[])).contains("topic  rebasing"));
    assert_eq!(git(&tree, &["merge-base", "HEAD", "origin/main"]), second);
    commit(&repos.upstream, "base", "conflict\n");
    git(&repos.local, &["fetch", "-q"]);
    assert!(!command("git", &tree, &["rebase", "origin/main"])
        .status
        .success());
    let output = ok(up(&repos.local, &["--no-fetch"]));
    assert!(output.contains("topic  operation in progress"), "{output}");
}

#[test]
fn untracked_overwrite_and_unstash_conflict_are_reported() {
    let repos = Repos::new();
    commit(&repos.upstream, "remote", "incoming\n");
    fs::write(repos.local.join("remote"), "untracked\n").unwrap();
    repos.config("rebase.conflict-resolver", "echo resolver-should-not-run");
    let output = up(&repos.local, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!stdout(&output).contains("resolver"));
    assert!(stderr(&output).contains("untracked working tree files"));
    assert_eq!(
        fs::read_to_string(repos.local.join("remote")).unwrap(),
        "untracked\n"
    );

    fs::remove_file(repos.local.join("remote")).unwrap();
    commit(&repos.upstream, "base", "changed upstream\n");
    fs::remove_file(repos.local.join("base")).unwrap();
    let output = up(&repos.local, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Unstashing failed!"));
    assert!(!git(&repos.local, &["stash", "list"]).is_empty());
}

#[cfg(unix)]
#[test]
fn log_hook_runs_before_updates_and_uses_positional_parameters() {
    let repos = Repos::new();
    let branch = "topic$(echo&ignored)";
    repos.tracking(branch);
    let before = git(&repos.local, &["rev-parse", "main"]);
    let after = commit(&repos.upstream, "remote", "incoming\n");
    repos.config("rebase.log-hook", "printf '%s %s\n' $1 $2 >> hooks; if [ \"$1\" = main ]; then git rev-parse \"$1\" \"$2\" >> hook-refs; fi");
    ok(up(&repos.local, &[]));
    let log = fs::read_to_string(repos.local.join("hooks")).unwrap();
    assert_eq!(
        log,
        "main origin/main\ntopic\\$(echo&ignored) origin/main\n"
    );
    assert_eq!(
        fs::read_to_string(repos.local.join("hook-refs")).unwrap(),
        format!("{before}\n{after}\n")
    );
}

#[cfg(windows)]
#[test]
fn windows_log_hook_passes_ref_names_as_data() {
    let repos = Repos::new();
    repos.tracking("topic&rem");
    commit(&repos.upstream, "remote", "incoming\n");
    repos.config("rebase.log-hook", "echo $1>>hooks; echo %2>>hooks");
    ok(up(&repos.local, &[]));
    let log = fs::read_to_string(repos.local.join("hooks")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["main", "origin/main", "topic&rem", "origin/main"]
    );
}

#[test]
fn rebase_arguments_are_passed_to_git() {
    let repos = Repos::new();
    commit(&repos.upstream, "remote", "incoming\n");
    repos.config("rebase.arguments", "--invalid-git-up-option");
    let output = up(&repos.local, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Failed to rebase origin/main onto main"));
    assert!(stderr(&output).contains("invalid-git-up-option"));
    repos.config("rebase.arguments", "--rebase-merges");
    assert!(ok(up(&repos.local, &["--no-fetch"])).contains("fast-forwarding"));
}

#[cfg(unix)]
#[test]
fn resolver_runs_in_the_affected_worktree_and_must_complete_the_rebase() {
    let repos = Repos::new();
    let tree = repos.worktree("topic");
    commit(&tree, "base", "local conflict\n");
    let upstream = commit(&repos.upstream, "base", "remote conflict\n");
    repos.config("rebase.conflict-resolver", "git rebase --abort");
    let output = up(&repos.local, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("topic does not contain origin/main"));
    repos.config("rebase.conflict-resolver", "printf '%s\n' \"$GITUP_BRANCH\" \"$GITUP_TARGET\" \"$GITUP_REPO_PATH\" > context; git checkout --theirs -- base && git add base && GIT_EDITOR=true git rebase --continue");
    let output = ok(up(&repos.local, &["--no-fetch"]));
    assert!(output.contains("conflict resolved"));
    assert_eq!(git(&tree, &["merge-base", "HEAD", "origin/main"]), upstream);
    let context = fs::read_to_string(tree.join("context")).unwrap();
    let lines: Vec<_> = context.lines().collect();
    assert_eq!(&lines[..2], &["topic", "origin/main"]);
    assert_eq!(
        Path::new(lines[2]).canonicalize().unwrap(),
        tree.canonicalize().unwrap()
    );
}
