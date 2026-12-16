# git-up (Rust)

A Rust port of [PyGitUp 2.6.1](https://github.com/msiemens/PyGitUp/tree/c5dcf112d719bc7e0048f8f5b45b8fa1662b4df7), the Python fork and port of the original [aanand/git-up](https://github.com/aanand/git-up/). `git up` fetches the remotes you track, then fast-forwards or rebases your local tracking branches. It uses your installed Git, including its credential helpers and repository configuration. No Python runtime is needed.

## When a Git alias is enough

If you only want to rebase your current branch onto its upstream and let Git temporarily stash local changes, this alias may be all you need:

```sh
git config --global alias.up 'pull --rebase --autostash'
```

The alias only updates the branch you’re on. This tool fetches the remotes your local branches track and updates **all** those branches, including branches checked out in linked worktrees. It reports each branch’s status and can run log hooks, invoke a configured conflict resolver, or push after a successful update.

## Install and run

Download the archive for your system from [GitHub Releases](https://github.com/madflow/git-up/releases). Extract it and put `git-up` (or `git-up.exe`) on your `PATH`. Git must also be on your `PATH`; Rust is not needed for prebuilt binaries.

| System | Archive |
| --- | --- |
| macOS 11+, Apple Silicon | `git-up-aarch64-apple-darwin.tar.gz` |
| Linux x86-64 (AMD64) | `git-up-x86_64-unknown-linux-gnu.tar.gz` |
| Windows x64 | `git-up-x86_64-pc-windows-msvc.zip` |
| Raspberry Pi OS 64-bit (`arm64`) | `git-up-aarch64-unknown-linux-gnu.tar.gz` |
| Raspberry Pi OS 32-bit (`armhf`), ARMv7 or newer | `git-up-armv7-unknown-linux-gnueabihf.tar.gz` |

Linux builds are linked against Ubuntu 22.04's glibc (2.35). Use Raspberry Pi OS Bookworm or newer. On a Pi, use `dpkg --print-architecture` to check the installed OS architecture: `uname -m` can report a 64-bit kernel even on a 32-bit OS. The original Pi 1, Zero, and Zero W use ARMv6 and aren't supported by these binaries.

The release includes `SHA256SUMS`; on Linux, put it next to the downloaded archive and run `sha256sum --ignore-missing -c SHA256SUMS` to verify it. The macOS binary is not Developer ID signed or notarized, and the Windows binary is not Authenticode signed.

To build from a checkout instead, use Rust 1.88+ and run `cargo install --path . --locked`. Then run `git up` from inside your repository.

| Option | Effect |
| --- | --- |
| `-h`, `--help` | Show help |
| `-V`, `--version` | Show the version and optionally check PyPI for a newer upstream release |
| `-q`, `--quiet` | Hide status output and fetch progress, but keep errors |
| `--no-fetch`, `--no-f` | Use existing tracking refs without fetching |
| `-p`, `--push` | Push after a successful update, overriding `git-up.push.auto=false` |
| `--branch-sort=KEY` | Override the configured branch order; use `=` for a key like `-committerdate` |

## Git configuration

Use `git config git-up.<key> <value>` to configure one repository, or add `--global` for all repositories.

| Key | Default | Effect |
| --- | --- | --- |
| `branch.sort` | alphabetical | Sort using a `git for-each-ref` field. Git's `branch.sort` is not used. |
| `fetch.prune` | `true` | Prune stale remote-tracking refs. |
| `fetch.all` | `false` | Fetch all remotes rather than just those with local tracking branches. |
| `fetch.progress` | `false` | Show Git's fetch output on stderr as it arrives. |
| `rebase.auto` | `true` | Rebase diverged branches. If false, report divergence without rebasing. |
| `rebase.show-hashes` | `false` | Show the abbreviated merge base and upstream commit. |
| `rebase.arguments` | unset | Pass one additional argument to `git rebase`, e.g. `--rebase-merges`. |
| `rebase.log-hook` | unset | Run a shell command before each update. It receives the branch and target as `$1` and `$2` (`%1` and `%2` also work on Windows). |
| `rebase.conflict-resolver` | unset | Run a shell command in the affected worktree when a rebase stops. |
| `push.auto` | `false` | Push after a successful update. |
| `push.all` | `false` | Push all local branches instead of using Git's default refspec. |
| `push.tags` | `false` | Also push tags. |
| `updates.check` | `true` | Check PyPI on `--version`. Normal runs do not contact PyPI. |

For example, to show incoming commits before each update on a POSIX shell:

```sh
git config git-up.rebase.log-hook 'git log --oneline "$1..$2"'
```

The conflict resolver receives `GITUP_BRANCH`, `GITUP_TARGET`, and `GITUP_REPO_PATH`. It must resolve the conflicts and finish the rebase (usually with `git rebase --continue`). Git-up verifies that the branch contains the target before continuing. Only configure shell commands you trust.

Tracked changes are stashed only when necessary. Untracked files are not stashed. If a rebase or stash pop fails, inspect `git status` and `git stash list` before recovering manually.

### Compatibility notes

This ports the command-line tool, not PyGitUp's Python classes. The Rust binary reports setup errors on stderr. `push.tags` uses a separate `git push --tags` rather than PyGitUp's invalid `--push` flag. When branches track multiple remotes, auto-push lets Git select the destination instead of interpreting additional remote names as refspecs. The version check compares against **upstream PyGitUp**; it does not install or update this binary.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests create disposable local repositories and do not require a Git server or internet access.

### Cutting a release

Update the version in `Cargo.toml` and `Cargo.lock` together and commit both. Tag that commit with the matching `vMAJOR.MINOR.PATCH` and push the tag. For example, with version `2.6.1`:

```sh
git tag -a v2.6.1 -m 'git-up v2.6.1'
git push origin v2.6.1
```

The **Release** workflow runs the test suite on all native targets and smoke-tests ARMv7 under QEMU. It publishes only after all five archives are built. To try the builds and download the workflow artifacts without publishing, run **Actions → Release → Run workflow**.

## License

This Rust port is licensed under the [MIT License](LICENSE), with copyright notices retained for [PyGitUp](https://github.com/msiemens/PyGitUp) and the original [git-up](https://github.com/aanand/git-up).
