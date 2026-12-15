use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};

use crate::git::{git_path, interrupted, Failure, Git, Result};
use crate::{hooks, paint, Options};

struct Branch {
    name: String,
    reference: String,
    upstream: String,
    target: String,
    remote: String,
}

impl Branch {
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split('\0');
        let reference = fields.next()?;
        let name = reference.strip_prefix("refs/heads/")?;
        let upstream = fields.next()?;
        if upstream.is_empty() {
            return None;
        }
        let remote = fields.next()?;
        let target = upstream
            .strip_prefix("refs/remotes/")
            .or_else(|| upstream.strip_prefix("refs/heads/"))
            .unwrap_or(upstream);
        Some(Self {
            name: name.into(),
            reference: reference.into(),
            upstream: upstream.into(),
            target: target.into(),
            remote: remote.into(),
        })
    }
}

struct Worktree {
    git: Git,
    busy: bool,
}

pub(crate) fn enabled(git: &Git, key: &str, default: bool) -> bool {
    git.config(key)
        .map_or(default, |value| !value.eq_ignore_ascii_case("false"))
}

pub(crate) fn run(invocation: &Git, options: &Options) -> Result<()> {
    let git = invocation.discover()?.primary_worktree();
    let format = "--format=%(refname)%00%(upstream)%00%(upstream:remotename)";
    let args = ["for-each-ref", "--sort=refname", format, "refs/heads/"];
    let mut branches: Vec<_> = git.text(&args)?.lines().filter_map(Branch::parse).collect();
    if branches.is_empty() {
        return Err(Failure::new(
            "Can't update your repo because it doesn't has any branches with tracking information.",
        ));
    }
    let mut unique = HashSet::new();
    let remotes: Vec<String> = branches
        .iter()
        .map(|branch| &branch.remote)
        .filter(|remote| !remote.is_empty() && *remote != "." && unique.insert((*remote).clone()))
        .cloned()
        .collect();

    if let Some(key) = options
        .sort
        .clone()
        .or_else(|| git.config("branch.sort"))
        .filter(|k| !k.is_empty())
    {
        let sorted = git
            .text(&[
                "for-each-ref",
                &format!("--sort={key}"),
                format,
                "refs/heads/",
            ])
            .map_err(|error| error.context(format!("Failed to sort branches by '{key}'.")))?;
        branches = sorted.lines().filter_map(Branch::parse).collect();
    }

    if !options.no_fetch {
        fetch(&git, &remotes, options.quiet)?;
    }

    let original = git.active_branch().ok_or_else(|| {
        Failure::new(
        "You're not currently on a branch. I'm exiting in case you're in the middle of something."
    )
    })?;
    let worktrees = worktrees(&git, &original);
    let width = branches
        .iter()
        .map(|branch| branch.name.chars().count())
        .max()
        .unwrap_or(0)
        + 1;
    let auto_rebase = enabled(&git, "rebase.auto", true);
    let show_hashes = enabled(&git, "rebase.show-hashes", false);
    let log_hook = git
        .config("rebase.log-hook")
        .filter(|cmd| !cmd.eq_ignore_ascii_case("false"));
    let resolver = git
        .config("rebase.conflict-resolver")
        .filter(|cmd| !cmd.eq_ignore_ascii_case("false"));
    let mut stash = Stash::default();
    for branch in &branches {
        if !options.quiet {
            let name = format!("{:<width$}", branch.name);
            let label = if branch.name == original {
                paint(&name, "1", false)
            } else {
                name
            };
            print!("{label} ");
            let _ = io::stdout().flush();
        }
        let upstream = match git.text(&[
            "rev-parse",
            "--verify",
            &format!("{}^{{commit}}", branch.upstream),
        ]) {
            Ok(oid) => oid,
            Err(error) if error.interrupted => return Err(error),
            Err(_) => {
                say(options.quiet, "error: remote branch doesn't exist", "31");
                continue;
            }
        };
        let worktree = worktrees.get(&branch.name);
        if worktree.is_some_and(|tree| tree.busy) {
            say(options.quiet, "operation in progress", "33");
            continue;
        }
        let local = git.text(&["rev-parse", "--verify", &branch.reference])?;
        if local == upstream {
            say(options.quiet, "up to date", "32");
            continue;
        }
        let base = git.text(&["merge-base", &local, &upstream])?;
        if base == upstream {
            say(options.quiet, "ahead of upstream", "36");
            continue;
        }
        let behind = base == local;
        if !behind && !auto_rebase {
            say(options.quiet, "diverged", "31");
            continue;
        }
        if !options.quiet {
            let action = if behind {
                "fast-forwarding..."
            } else {
                "rebasing"
            };
            print!("{}", paint(action, "33", false));
            if show_hashes {
                print!(" {base:.7}..{upstream:.7}");
            }
            println!();
        }

        if let Some(hook) = &log_hook {
            hooks::log(
                invocation,
                hook,
                &branch.name,
                &branch.target,
                options.quiet,
            )?;
        }
        let fast = behind && git.active_branch().as_deref() != Some(&branch.name);
        if let Some(tree) = worktree {
            let mut worktree_stash = Stash::default();
            worktree_stash.save(&tree.git, options.quiet)?;
            if fast {
                tree.git.run(&["merge", "--ff-only", &branch.upstream])?;
            } else {
                rebase(
                    &tree.git,
                    branch,
                    &upstream,
                    resolver.as_deref(),
                    options.quiet,
                )?;
            }
            worktree_stash.restore(&tree.git, options.quiet)?;
        } else if fast {
            git.run(&["update-ref", &branch.reference, &upstream, &local])?;
        } else {
            stash.save(&git, options.quiet)?;
            checkout(&git, &branch.name)?;
            rebase(&git, branch, &upstream, resolver.as_deref(), options.quiet)?;
        }
    }
    if git.active_branch().as_deref() != Some(&original) {
        say(options.quiet, &format!("returning to {original}"), "35");
        checkout(&git, &original)?;
    }
    // On failure leave any stash intact and let the user finish the operation.
    stash.restore(&git, options.quiet)?;

    if options.push || enabled(&git, "push.auto", false) {
        push(&git, &remotes, options.quiet)?;
    }
    Ok(())
}

fn say(quiet: bool, message: &str, color: &str) {
    if !quiet {
        println!("{}", paint(message, color, false));
    }
}

fn fetch(git: &Git, remotes: &[String], quiet: bool) -> Result<()> {
    let all = enabled(git, "fetch.all", false);
    if !all && remotes.is_empty() {
        return Ok(());
    }
    let mut args = vec!["fetch", "--multiple"];
    if enabled(git, "fetch.prune", true) {
        args.push("--prune");
    }
    if all {
        args.push("--all");
    } else {
        args.push("--");
        args.extend(remotes.iter().map(String::as_str));
    }
    git.stream(
        &args,
        quiet,
        !quiet && enabled(git, "fetch.progress", false),
    )
    .map_err(|error| error.context("`git fetch` failed"))
}

fn push(git: &Git, remotes: &[String], quiet: bool) -> Result<()> {
    say(quiet, "pushing...", "");
    let all = enabled(git, "push.all", false);
    let tags = enabled(git, "push.tags", false);
    if !all && remotes.is_empty() {
        return Ok(());
    }
    let send = |flag| {
        let mut args = vec!["push"];
        if let Some(flag) = flag {
            args.push(flag);
        }
        if !all && remotes.len() == 1 {
            args.extend(["--", &remotes[0]]);
        }
        git.stream(&args, quiet, false)
            .map_err(|error| error.context("`git push` failed"))
    };
    send(all.then_some("--all"))?;
    if tags {
        // Git rejects --all and --tags in a single invocation.
        send(Some("--tags"))?;
    }
    Ok(())
}

fn checkout(git: &Git, branch: &str) -> Result<()> {
    git.run(&["checkout", branch, "--"])
        .map(drop)
        .map_err(|error| error.context(format!("Failed to checkout {branch}")))
}

#[derive(Default)]
struct Stash {
    checked: bool,
    saved: bool,
}

impl Stash {
    fn save(&mut self, git: &Git, quiet: bool) -> Result<()> {
        if !self.checked {
            let status = ["status", "--porcelain", "--untracked-files=no"];
            let mut ignoring_submodules = status.to_vec();
            ignoring_submodules.push("--ignore-submodules=all");
            if !git.run(&ignoring_submodules)?.is_empty() {
                let output = git.text(&status)?;
                let count = output.lines().count();
                say(
                    quiet,
                    &format!(
                        "stashing {count} change{}",
                        if count == 1 { "" } else { "s" }
                    ),
                    "35",
                );
                git.run(&["stash"])
                    .map_err(|error| error.context("Stashing failed!"))?;
                self.saved = true;
            }
            self.checked = true;
        }
        Ok(())
    }

    fn restore(&self, git: &Git, quiet: bool) -> Result<()> {
        if self.saved {
            say(quiet, "unstashing", "35");
            git.run(&["stash", "pop"])
                .map_err(|error| error.context("Unstashing failed!"))?;
        }
        Ok(())
    }
}

fn worktrees(git: &Git, current: &str) -> HashMap<String, Worktree> {
    let mut trees = HashMap::new();
    let Some((output, delimiter)) = git.worktree_list() else {
        return trees;
    };
    let mut other = None;
    for line in output.split(|&byte| byte == delimiter) {
        if let Some(path) = line.strip_prefix(b"worktree ") {
            other = Some(Git::linked(git_path(path)));
        } else if line.is_empty() {
            other = None;
        } else if let Some(tree) = other.as_ref() {
            if let Some(branch) = line.strip_prefix(b"branch refs/heads/") {
                let branch = String::from_utf8_lossy(branch);
                if branch != current {
                    let busy = ["CHERRY_PICK_HEAD", "MERGE_HEAD", "BISECT_LOG"]
                        .iter()
                        .any(|marker| tree.path(marker).is_some_and(|path| path.is_file()));
                    trees.insert(
                        branch.into_owned(),
                        Worktree {
                            git: tree.clone(),
                            busy,
                        },
                    );
                }
            } else if line == b"detached" {
                for name in ["rebase-merge/head-name", "rebase-apply/head-name"] {
                    if let Some(branch) = tree
                        .path(name)
                        .and_then(|path| fs::read_to_string(path).ok())
                    {
                        if let Some(branch) = branch.trim_end().strip_prefix("refs/heads/") {
                            trees.insert(
                                branch.into(),
                                Worktree {
                                    git: tree.clone(),
                                    busy: true,
                                },
                            );
                        }
                    }
                }
            }
        }
    }
    trees
}

fn rebase_in_progress(git: &Git) -> bool {
    ["rebase-merge", "rebase-apply"]
        .iter()
        .any(|name| git.path(name).is_some_and(|path| path.is_dir()))
}

fn rebase(
    git: &Git,
    branch: &Branch,
    upstream: &str,
    resolver: Option<&str>,
    quiet: bool,
) -> Result<()> {
    let mut args = vec!["rebase"];
    let extra = git.config("rebase.arguments");
    if let Some(extra) = &extra {
        args.push(extra);
    }
    args.push(&branch.upstream);
    let error = match git.run(&args) {
        Ok(_) => return Ok(()),
        // Preserve the upstream wording, which lists target before branch.
        Err(error) => error.context(format!(
            "Failed to rebase {} onto {}",
            branch.target, branch.name
        )),
    };
    let Some(resolver) = resolver.filter(|_| !error.interrupted && rebase_in_progress(git)) else {
        return Err(error);
    };
    say(quiet, "invoking conflict resolver...", "33");
    let unresolved = |reason: &str| {
        Failure::new(format!(
        "Failed to resolve rebase conflicts for {} onto {}.\n{reason}\nThe repo at {} may be left in a conflicted state.\nCheck `git status` and resolve manually.",
        branch.name, branch.target, git.cwd.display(),
    ))
    };
    let status = hooks::resolve(git, resolver, &branch.name, &branch.target, quiet)
        .map_err(|err| unresolved(&format!("Could not run the resolver: {err}.")))?;
    if !status.success() {
        let code = status
            .code()
            .map_or_else(|| status.to_string(), |code| code.to_string());
        let mut failure = unresolved(&format!("The resolver exited with status {code}."));
        failure.interrupted = interrupted(status);
        return Err(failure);
    }
    if git
        .run(&["merge-base", "--is-ancestor", upstream, &branch.reference])
        .is_err()
    {
        return Err(unresolved(&format!(
            "The resolver exited successfully, but {} does not contain {}.",
            branch.name, branch.target
        )));
    }
    if rebase_in_progress(git) {
        return Err(unresolved(
            "The resolver exited successfully, but the rebase is still in progress.",
        ));
    }
    say(quiet, "conflict resolved", "32");
    Ok(())
}
