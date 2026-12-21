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
Tab uses them once they are in `~/.config/prsh/completions/`, after reloading the shell. Copy
the whole folder: a file is only loaded at the first Tab after its command, so those of programs
you don't have cost nothing. `-P` keeps the [links](#shared-files) as links, so a change to a
shared file reaches all the programs linked to it.
```bash
mkdir -p ~/.config/prsh/completions
cp -P completions/*.prsh ~/.config/prsh/completions/
```

Or only some of them, without `-P`, so that a link becomes a copy of its file:
`cp completions/git.prsh completions/cp.prsh ~/.config/prsh/completions/`.

### Everyday commands
| File | Completes |
|---|---|
| [ls](completions/ls.prsh) | options, and commands with their own options, read from `--help`: works for most programs, and [many are linked to it](#shared-files) (cp, grep, tar, wget, uv, loginctl...) |
| [find](completions/find.prsh) | tests and actions, the values of `-type` and `-user`, the command after `-exec` |
| [chown](completions/chown.prsh), [chgrp](completions/chgrp.prsh) | users, `user:group`, groups |
| [kill](completions/kill.prsh), [pkill](completions/pkill.prsh), [pgrep](completions/pgrep.prsh), [killall](completions/killall.prsh) | signals, your processes, running program names |
| [dd](completions/dd.prsh) | `if=`, `of=` and the other operands, files after `if=` and `of=`, the values of `status=` and `conv=` |
| [curl](completions/curl.prsh) | all its options (`curl --help all`), methods after `-X`, files after `-o` |
| [man](completions/man.prsh) | installed pages, of a section with `man 5` (read once, then kept) |
| [sudo](completions/sudo.prsh), [env](completions/env.prsh), [watch](completions/watch.prsh), [nohup](completions/nohup.prsh), [which](completions/which.prsh), [xargs](completions/xargs.prsh), [timeout](completions/timeout.prsh) | the command they run, completed as if typed alone (`prsh_complete`) |

### Network
| File | Completes |
|---|---|
| [ssh](completions/ssh.prsh) | hosts from `~/.ssh/config` and `known_hosts`, also after `user@` |
| [ping](completions/ping.prsh) | the same hosts and `/etc/hosts`, for traceroute, dig, mosh, sftp... too |
| [scp](completions/scp.prsh) | local files, `host:`, then the files on the host, listed with ssh, for rsync too |
| [ip](completions/ip.prsh) | objects (also shortened: `ip a`), commands, interfaces, namespaces |
| [nmcli](completions/nmcli.prsh) | everything, asked to nmcli itself: connections, devices, Wi-Fi networks |
| [bluetoothctl](completions/bluetoothctl.prsh) | commands, then known devices |

### System
| File | Completes |
|---|---|
| [systemctl](completions/systemctl.prsh) | commands, then units (`--user` too) |
| [journalctl](completions/journalctl.prsh) | units after `-u`, and options |
| [timedatectl](completions/timedatectl.prsh) | commands, time zones |
| [mount](completions/mount.prsh), [umount](completions/umount.prsh) | `/etc/fstab` and disks, labels, file system types and options; what is mounted |
| [modprobe](completions/modprobe.prsh) | kernel modules, or the loaded ones after `-r` and for rmmod |
| [su](completions/su.prsh), [chsh](completions/chsh.prsh), [usermod](completions/usermod.prsh) | users, shells, groups (also a list after `-aG`) |
| [id](completions/id.prsh) | users, for groups, passwd, userdel... too |
| [virsh](completions/virsh.prsh) | commands, then virtual machines, networks and storage pools |
| [ufw](completions/ufw.prsh) | commands, policies, application profiles |
| [nixos-rebuild](completions/nixos-rebuild.prsh) | actions and options |

### Packages
| File | Completes |
|---|---|
| [apt](completions/apt.prsh) | commands, available packages, installed ones after `remove` |
| [dnf](completions/dnf.prsh) | commands, packages from dnf's cache, installed ones after `remove` |
| [pacman](completions/pacman.prsh) | operations and their options, packages and groups, for yay and paru too |
| [flatpak](completions/flatpak.prsh), [snap](completions/snap.prsh) | commands, installed applications, remotes, services |
| [nix](completions/nix.prsh) | everything, asked to nix itself (`NIX_GET_COMPLETIONS`), flake outputs included |
| [pass](completions/pass.prsh) | commands and passwords |

### Development
| File | Completes |
|---|---|
| [git](completions/git.prsh) | commands and aliases, each command's options, branches, remotes, changed files |
| [python](completions/python.prsh) | modules after `-m` (and submodules after a dot), options |
| [pip](completions/pip.prsh) | commands, options, installed packages after `uninstall` and `show` |
| [cargo](completions/cargo.prsh) | commands, `+toolchain`, targets after `--bin`, `--test`..., packages after `-p` |
| [rustup](completions/rustup.prsh) | commands, toolchains, targets and components |
| [go](completions/go.prsh) | commands, tools, environment variables, help topics, build flags |
| [npm](completions/npm.prsh), [yarn](completions/yarn.prsh), [pnpm](completions/pnpm.prsh), [bun](completions/bun.prsh) | commands, and `package.json` scripts |
| [make](completions/make.prsh), [just](completions/just.prsh), [ninja](completions/ninja.prsh) | targets and recipes (with `-C` and `-f`), ninja's tools |
| [tmux](completions/tmux.prsh), [screen](completions/screen.prsh) | commands and their flags, sessions and windows |
| [code](completions/code.prsh) | options, installed extensions |
| [gpg](completions/gpg.prsh) | all options, keys by e-mail and id after `-r`, `-u`, `--edit-key`... |
| [openssl](completions/openssl.prsh) | commands, each command's options, files after `-in` and `-out` |
| [adb](completions/adb.prsh) | commands, devices after `-s`, the device's packages after `uninstall` |

### Programs that complete themselves
| File | Completes |
|---|---|
| [docker](completions/docker.prsh) | everything, asked to the program itself (`__complete`): works for any program written with Go's cobra library (gh, kubectl, helm, hugo...) |
| [terraform](completions/terraform.prsh) | everything, asked to terraform itself (`COMP_LINE`, as bash's `complete -C`), for tofu, vault, consul... too |
| [aws](completions/aws.prsh) | everything, asked to `aws_completer` |

### Shared files
These programs have no file of their own: theirs is a link to the one that completes them, as in
bash-completion. To give another program a file's completion, link it the same way
(`ln -s ls.prsh newprogram.prsh`) or copy the file under its name.

- [ls](completions/ls.prsh): awk, b2sum, base32, base64, basename, bat, blkid, bootctl, busctl, bzip2, cat, chmod, cmp, column, comm, coredumpctl, cp, csplit, cut, date, delta, deno, df, diff, dir, dmesg, du, expand, eza, fd, fdisk, file, findmnt, flock, fmt, fold, free, fzf, gcc, grep, gzip, head, hexdump, homectl, hostnamectl, htop, hyperfine, install, ionice, join, jq, less, ln, localectl, logger, loginctl, losetup, lsblk, lscpu, lsof, machinectl, md5sum, mkdir, mkfifo, mknod, mktemp, more, mv, networkctl, nl, node, notify-send, nsenter, numfmt, od, pandoc, paste, pr, ptx, readlink, realpath, renice, resolvectl, rg, rm, rmdir, ruff, sdiff, sed, seq, sha1sum, sha256sum, sha512sum, shellcheck, shred, shuf, sort, split, sqlite3, ss, starship, stat, strace, sync, systemd-analyze, tac, tail, tar, tee, touch, tr, tree, truncate, udevadm, uname, unexpand, uniq, unshare, unzip, userdbctl, uv, vdir, wc, wget, who, wipefs, xz, yt-dlp, zip, zoxide, zstd
- [docker](completions/docker.prsh): act, argocd, chezmoi, cosign, doctl, flux, gh, glab, hcloud, helm, hugo, k3d, kind, kubectl, kustomize, minikube, ollama, podman, rclone, restic, skopeo
- [terraform](completions/terraform.prsh): consul, nomad, packer, tofu, vault
- [ping](completions/ping.prsh): dig, host, mosh, mtr, nc, nslookup, sftp, ssh-copy-id, telnet, tracepath, traceroute, whois
- [scp](completions/scp.prsh): rsync
- [id](completions/id.prsh): chage, finger, groups, passwd, userdel
- [usermod](completions/usermod.prsh): useradd
- [modprobe](completions/modprobe.prsh): modinfo, rmmod
- [python](completions/python.prsh): python3
- [pip](completions/pip.prsh): pip3
- [code](completions/code.prsh): codium
- [apt](completions/apt.prsh): apt-cache, apt-get
- [dnf](completions/dnf.prsh): yum
- [pacman](completions/pacman.prsh): paru, yay
- [sudo](completions/sudo.prsh): doas
- [which](completions/which.prsh): whereis
