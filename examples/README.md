# Examples

## Scripts
Run one with `./basics.prsh` (they have a `#!/usr/bin/env prsh` line) or `prsh basics.prsh`.

| Script | What it shows |
|---|---|
| [basics.prsh](basics.prsh) | a tour of the rules: commands, their values, `@`, lists, pipes, `${NAME}` |
| [errors.prsh](errors.prsh) | failures as `ShellError`: allowing them, their code, output and command |
| [env.prsh](env.prsh) | environment variables: read, set, add to, unset, for one command |
| [args.prsh](args.prsh) | `${0}`, `${1}`... and `argparse` |
| [backup.prsh](backup.prsh) | a dated `tar.gz` of a folder, keeping the newest 5 |
| [git-prune.prsh](git-prune.prsh) | deletes the branches merged into main (`--yes`) |
| [git-authors.prsh](git-authors.prsh) | commits per author, with a bar each |
| [pick-branch.prsh](pick-branch.prsh) | switches to a git branch picked with fzf |
| [todo.prsh](todo.prsh) | the TODO and FIXME comments, grouped by file |
| [disk-usage.prsh](disk-usage.prsh) | the biggest entries of a folder |
| [dedupe.prsh](dedupe.prsh) | identical files, by size then by sha256 |
| [rename.prsh](rename.prsh) | renames files with a regular expression (`--yes`) |
| [parallel.prsh](parallel.prsh) | commands in parallel from Python threads |
| [retry.prsh](retry.prsh) | runs a command until it succeeds, waiting longer each time |
| [notify.prsh](notify.prsh) | runs a command, then a desktop notification with its time |
| [watch-run.prsh](watch-run.prsh) | runs a command again when a file changes |
| [ip-addresses.prsh](ip-addresses.prsh) | the network interfaces, from `ip`'s JSON |
| [sysinfo.prsh](sysinfo.prsh) | a summary of the machine |
| [nix-closure.prsh](nix-closure.prsh) | the biggest store paths a Nix package depends on |
| [count-words.prsh](count-words.prsh) | a filter: the most common words on stdin |
| [use-module.prsh](use-module.prsh), [countlib.prsh](countlib.prsh) | a module written in prsh, and a script importing it |
| [prshrc.prsh](prshrc.prsh) | a `~/.prshrc`: helper commands and a prompt with the git branch |

## Completion files
Tab uses them once copied into `~/.config/prsh/completions/`, after reloading the shell:
```bash
mkdir -p ~/.config/prsh/completions
cp completions/git.prsh completions/sudo.prsh ~/.config/prsh/completions/
```

| File | Completes |
|---|---|
| [git](completions/git.prsh) | commands and aliases, each command's options, branches, remotes, changed files |
| [docker](completions/docker.prsh), [podman](completions/podman.prsh), [gh](completions/gh.prsh), [kubectl](completions/kubectl.prsh) | everything, asked to the program itself (`__complete`): works for any program written with Go's cobra |
| [nix](completions/nix.prsh) | everything, asked to nix itself (`NIX_GET_COMPLETIONS`), flake outputs included |
| [nixos-rebuild](completions/nixos-rebuild.prsh) | actions and options |
| [cargo](completions/cargo.prsh) | commands, `+toolchain`, targets after `--bin`, `--test`..., packages after `-p` |
| [make](completions/make.prsh) | the makefile's targets (with `-C` and `-f`) |
| [npm](completions/npm.prsh) | commands, and `package.json` scripts after `npm run` |
| [systemctl](completions/systemctl.prsh) | commands, then units (`--user` too) |
| [journalctl](completions/journalctl.prsh) | units after `-u`, and options |
| [ssh](completions/ssh.prsh) | hosts from `~/.ssh/config` and `known_hosts`, also after `user@` |
| [man](completions/man.prsh) | installed pages, of a section with `man 5` (read once, then kept) |
| [kill](completions/kill.prsh), [pkill](completions/pkill.prsh), [pgrep](completions/pgrep.prsh) | signals, your processes, running program names |
| [pass](completions/pass.prsh) | commands and passwords |
| [sudo](completions/sudo.prsh), [env](completions/env.prsh), [watch](completions/watch.prsh), [nohup](completions/nohup.prsh), [which](completions/which.prsh) | the command they run, completed as if typed alone (`prsh_complete`) |
