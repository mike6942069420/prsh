# Examples

## Scripts
Run one with `./basics.prsh` (they have a `#!/usr/bin/env prsh` line) or `prsh basics.prsh`.

| Script | What it shows |
|---|---|
| [tutor.prsh](tutor.prsh) | a tutorial in the interactive shell (`prsh -i tutor.prsh`): a lesson for each rule, each with a task it checks before the next |
| [basics.prsh](basics.prsh) | a tour of the rules: commands, `@`, pipes, `${NAME}`, and what each sign after the `$` gives |
| [errors.prsh](errors.prsh) | failures: as `ShellError`, as `True` or `False` with `$?`, with their output, errors and code with `$!` |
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
| [jobs.prsh](jobs.prsh) | background jobs: a server for a check, several at once with a progress line |
| [retry.prsh](retry.prsh) | runs a command until it succeeds, waiting longer each time |
| [notify.prsh](notify.prsh) | runs a command, then a desktop notification with its time |
| [sway-outputs.prsh](sway-outputs.prsh) | runs a command each time a monitor is plugged in or out, from sway's events as they come (`$\|(cmd)`) |
| [follow-log.prsh](follow-log.prsh) | a notification for each new journal line that matches, read as it comes (`$\|(cmd)`) |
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
| [ps](completions/ps.prsh) | process ids after `-p`, users after `-u`, program names after `-C`, fields after `-o` |
| [printenv](completions/printenv.prsh) | environment variables |
| [iconv](completions/iconv.prsh) | encodings after `-f` and `-t` |
| [dd](completions/dd.prsh) | `if=`, `of=` and the other operands, files after `if=` and `of=`, the values of `status=` and `conv=` |
| [curl](completions/curl.prsh) | all its options (`curl --help all`), methods after `-X`, files after `-o` |
| [man](completions/man.prsh) | installed pages, of a section with `man 5` (read once, then kept) |
| [sudo](completions/sudo.prsh), [env](completions/env.prsh), [watch](completions/watch.prsh), [nohup](completions/nohup.prsh), [which](completions/which.prsh), [xargs](completions/xargs.prsh), [timeout](completions/timeout.prsh) | the command they run, completed as if typed alone (`prsh_complete`) |

### Network
| File | Completes |
|---|---|
| [ssh](completions/ssh.prsh) | hosts from `~/.ssh/config` and `known_hosts`, also after `user@` |
| [ping](completions/ping.prsh) | the same hosts and `/etc/hosts`, and options from `--help`, for traceroute, dig, nmap, iperf3... too |
| [scp](completions/scp.prsh) | local files, `host:`, then the files on the host, listed with ssh, for rsync too |
| [ip](completions/ip.prsh) | objects (also shortened: `ip a`), commands, interfaces, namespaces |
| [nmcli](completions/nmcli.prsh) | everything, asked to nmcli itself: connections, devices, Wi-Fi networks |
| [bluetoothctl](completions/bluetoothctl.prsh) | commands, then known devices |
| [tcpdump](completions/tcpdump.prsh) | interfaces after `-i`, options, for iftop, nethogs, ifup... too |
| [wol](completions/wol.prsh) | hardware addresses of the machines seen (`ip neigh`), for ether-wake too |

### System
| File | Completes |
|---|---|
| [systemctl](completions/systemctl.prsh) | commands, then units (`--user` too) |
| [journalctl](completions/journalctl.prsh) | units after `-u`, and options |
| [service](completions/service.prsh) | services (systemd's and `/etc/init.d`), then actions, for invoke-rc.d and update-rc.d too |
| [crontab](completions/crontab.prsh) | users after `-u`, options |
| [timedatectl](completions/timedatectl.prsh) | commands, time zones |
| [mount](completions/mount.prsh), [umount](completions/umount.prsh) | `/etc/fstab` and disks, labels, file system types and options, and what is mounted for umount |
| [modprobe](completions/modprobe.prsh) | kernel modules, or the loaded ones after `-r` and for rmmod |
| [sysctl](completions/sysctl.prsh) | the kernel's settings (`net.ipv4.ip_forward`...) |
| [getconf](completions/getconf.prsh) | the system's settings (`PAGESIZE`...) |
| [getent](completions/getent.prsh) | databases, then their keys (users, hosts, services...) |
| [smartctl](completions/smartctl.prsh) | disks and partitions, options, for badblocks, tune2fs, hdparm, eject... too |
| [lvm](completions/lvm.prsh) | logical volumes, volume groups and physical volumes, for lvcreate, vgs, pvmove... |
| [cryptsetup](completions/cryptsetup.prsh) | actions, then open devices or disks, as each action takes |
| [su](completions/su.prsh), [chsh](completions/chsh.prsh), [usermod](completions/usermod.prsh) | users, shells, groups (also a list after `-aG`) |
| [id](completions/id.prsh) | users, for groups, passwd, userdel... too |
| [groupdel](completions/groupdel.prsh) | groups, and users after `-a` (gpasswd, groupmems), for groupmod and newgrp too |
| [lpr](completions/lpr.prsh) | printers after `-P`, and jobs for cancel and lprm |
| [xrandr](completions/xrandr.prsh) | outputs, the modes of the output, rotations |
| [xdg-mime](completions/xdg-mime.prsh) | commands, MIME types, applications, and xdg-settings' properties |
| [virsh](completions/virsh.prsh) | commands, then virtual machines, networks and storage pools |
| [ufw](completions/ufw.prsh) | commands, policies, application profiles |
| [nixos-rebuild](completions/nixos-rebuild.prsh) | actions and options |

### Packages
| File | Completes |
|---|---|
| [apt](completions/apt.prsh) | commands, available packages, installed ones after `remove` |
| [dnf](completions/dnf.prsh) | commands, packages from dnf's cache, installed ones after `remove` |
| [dpkg](completions/dpkg.prsh), [rpm](completions/rpm.prsh) | installed packages after the options that act on one, options |
| [update-alternatives](completions/update-alternatives.prsh) | actions, alternatives, then their choices after `--set` |
| [pacman](completions/pacman.prsh) | operations and their options, packages and groups, for yay and paru too |
| [flatpak](completions/flatpak.prsh), [snap](completions/snap.prsh) | commands, installed applications, remotes, services |
| [nix](completions/nix.prsh) | everything, asked to nix itself (`NIX_GET_COMPLETIONS`), flake outputs included |
| [pass](completions/pass.prsh) | commands and passwords |

### Development
| File | Completes |
|---|---|
| [git](completions/git.prsh) | commands and aliases, what each can do (`git stash pop`) and its options, branches, remotes, changed files |
| [python](completions/python.prsh) | modules after `-m` (and submodules after a dot), options, and modules for pydoc |
| [pkg-config](completions/pkg-config.prsh) | the packages it knows, options |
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
| [ansible](completions/ansible.prsh) | everything, asked to the program itself: works for any Python program that uses argcomplete (ansible-playbook, nox, conda...) |
| [flask](completions/flask.prsh) | everything, asked to the program itself: works for any Python program written with click (black, pipenv...) |
| [sops](completions/sops.prsh) | everything, asked to the program itself: works for any Go program written with urfave/cli (gopass...) |

### Shared files
These programs have no file of their own: theirs is a link to the one that completes them, as in
bash-completion. To give another program a file's completion, link it the same way
(`ln -s ls.prsh newprogram.prsh`) or copy the file under its name.

- [ls](completions/ls.prsh): 7z, 7za, 7zr, 7zz, 7zzs, a2x, aclocal, animate, ant, arch, asciidoc, aspell, autoconf, autoheader, automake, autoreconf, autoscan, autoupdate, avahi-browse, awk, b2sum, base32, base64, basename, bat, blkid, bombadil, bootctl, brave, brave-browser, bsdtar, bts, busctl, bzip2, c++, cal, carton, cat, cc, ccache, chmod, chpasswd, chrome, chromium, chromium-browser, chronyc, chrpath, cksum, clang, clang++, cmp, codex, column, comm, compare, composite, configure, conjure, convert, coredumpctl, cp, cpio, cppcheck, createdb, createuser, csplit, cut, date, deja-dup, delta, deno, desktop-file-validate, df, diesel, diff, dir, display, dmesg, dmypy, dnssec-keygen, dot, dpkg-deb, dpkg-source, dprint, dropdb, dropuser, du, ebtables, eog, evince, expand, eza, fd, fdisk, feh, file, file-roller, filefrag, findmnt, fio, firefox, firefox-esr, flake8, flamegraph, flock, fmt, fold, free, fsnotifywait, fsnotifywatch, fzf, g++, gcc, gdb, gfortran, glances, gm, gnatmake, gnome-screenshot, google-chrome, google-chrome-stable, gphoto2, grep, groupadd, grpck, gtar, gzip, hd, head, helium, hexdump, homectl, hostname, hostnamectl, htop, htpasswd, hunspell, hwclock, hyperfine, identify, idn, inotifywait, inotifywatch, insmod, install, interdiff, ionice, ip6tables, ipcalc, ipmitool, ipsec, iptables, ipv6calc, iscsiadm, isort, jar, jarsigner, java, javac, javadoc, jj, join, jpegoptim, jps, jq, jreleaser, jshint, kcov, keyring, koji, lbzip2, ldapadd, ldapcompare, ldapdelete, ldapmodify, ldapmodrdn, ldappasswd, ldapsearch, ldapwhoami, less, lintian, lintian-info, ln, localectl, logger, loginctl, look, losetup, lrzip, lsblk, lscpu, lsof, lsscsi, lsusb, lua, lua5.1, lua5.2, lua5.3, lua5.4, luac, luac5.1, luac5.2, luac5.3, luac5.4, lz4, lz4c, lzip, lzma, lzop, machinectl, mado, magick, mago, makepkg, mc, md5sum, mdadm, mdbook, minicom, mise, mkdir, mkfifo, mknod, mktemp, mock, mogrify, montage, more, mr, mutt, mv, mypy, mysql, mysqladmin, ncal, neomutt, networkctl, newusers, nl, node, notify-send, nproc, nsenter, nsupdate, numfmt, od, oggdec, optipng, pandoc, paste, patch, pbzip2, pdftoppm, pdftotext, perl, perlcritic, perldoc, perltidy, pigz, pitchfork, plzip, pngfix, pr, protoc, psql, ptx, puppet, pv, pwck, pwgen, pxz, py.test, pycodestyle, pydocstyle, pyflakes, pylint, pytest, qdbus, qemu, qemu-kvm, qemu-system-i386, qemu-system-x86_64, querybts, readlink, realpath, release-plz, renice, repomanage, reportbug, resolvectl, rfkill, rg, ri, rm, rmdir, rpmbuild, rtcwake, ruff, rumdl, rustic, sbcl, scrub, sdiff, sed, sentry-cli, seq, sha1sum, sha224sum, sha256sum, sha384sum, sha512sum, shasum, shellcheck, shred, shuf, slabtop, smbcacls, smbclient, smbcquotas, smbget, smbpasswd, smbtar, smbtree, sort, split, sqlite3, ss, starship, stat, strace, stream, strings, sudoedit, svn, svnadmin, svnlook, sync, syncthing, sysbench, systemd-analyze, tac, tail, tar, task, tee, tldr, tokio-console, touch, tox, tr, trash, trash-empty, trash-list, trash-put, trash-restore, tree, truncate, tsig-keygen, ty, udevadm, uname, unexpand, uniq, unrar, unshare, unzip, userdbctl, uv, uvx, valgrind, vdir, vigr, vipw, vmstat, wasmer, wasmer-headless, watchexec, wc, wget, who, wipefs, xev, xmllint, xmlwf, xmodmap, xrdb, xsltproc, xvfb-run, xxd, xz, xzdec, yt-dlp, zed, zip, zola, zopfli, zopflipng, zoxide, zstd
- [docker](completions/docker.prsh): act, alp, apko, arduino-cli, argo, argocd, atlas, atmos, buf, caddy, chamber, changie, chezmoi, cilium, cloudquery, clusterctl, cmctl, colima, conform, conftest, constellation, container-structure-test, copilot, cosign, crane, crc, ctlptl, cue, dagger, dapr, datree, deck, depot, devspace, diffoci, dive, dlv, doctl, driftctl, dyff, encore, esc, etcdctl, etcdutl, flux, furyctl, gardenctl, gcrane, gh, ghorg, gitleaks, gitsign, glab, glow, go-licenses, golangci-lint, gopherjs, goreleaser, grype, gup, hcloud, helm, helmfile, hostctl, hugo, ignite, imgpkg, incus, infracost, istioctl, k3d, k3sup, k6, k9s, kafkactl, kapp, kind, kn, ko, kompose, kool, kops, kratos, kube-capacity, kube-linter, kubeadm, kubebuilder, kubecm, kubectl, kubectl-argo-rollouts, kubectl-kuttl, kubelogin, kubemqctl, kubescape, kubesec, kubeshark, kubespy, kustomize, kyverno, lefthook, limactl, linkerd, mattermost, melange, metalctl, minikube, mmctl, mockery, multi-gitter, nerdctl, nfpm, notation, nova, oc, odo, okteto, ollama, op, opa, oras, ory, pluto, podman, popeye, pulumi, px, rclone, regal, regctl, restic, skaffold, skopeo, skupper, slsa-verifier, steampipe, stern, stripe, syft, talhelper, tanzu, tfctl, tilt, timoni, tkn, tkn-pac, trivy, upctl, vacuum, vela, velero, venom, virtctl, yq, ytt, zarf, zitadel
- [lvm](completions/lvm.prsh): lvchange, lvcreate, lvdisplay, lvextend, lvmdiskscan, lvreduce, lvremove, lvrename, lvresize, lvs, lvscan, pvchange, pvck, pvcreate, pvdisplay, pvmove, pvremove, pvresize, pvs, pvscan, vgcfgbackup, vgcfgrestore, vgchange, vgck, vgconvert, vgcreate, vgdisplay, vgexport, vgextend, vgimport, vgmerge, vgmknodes, vgreduce, vgremove, vgrename, vgs, vgscan, vgsplit
- [ping](completions/ping.prsh): arp, arping, dig, host, hping, hping3, iperf, iperf3, lftp, mosh, mtr, nc, ncftp, nmap, nslookup, ping4, ping6, rdesktop, sftp, ssh-copy-id, ssh-keyscan, telnet, tightvncviewer, tracepath, tracepath6, traceroute, vncviewer, whois
- [id](completions/id.prsh): chage, chfn, edquota, finger, fprintd-delete, fprintd-enroll, fprintd-list, fprintd-verify, groups, passwd, quota, setquota, userdel, write
- [python](completions/python.prsh): pydoc, pydoc3, pydoc3.13, pydoc3.14, pydoc3.15, pypy, pypy3, python3, python3.11, python3.12, python3.13, python3.14, python3.15
- [ansible](completions/ansible.prsh): airflow, ansible-config, ansible-console, ansible-doc, ansible-galaxy, ansible-inventory, ansible-playbook, ansible-pull, ansible-vault, conda, cz, nox, waydroid
- [tcpdump](completions/tcpdump.prsh): dhclient, ifdown, ifquery, ifstat, ifstatus, iftop, ifup, nethogs, nload, tshark
- [smartctl](completions/smartctl.prsh): badblocks, dumpe2fs, e2freefrag, e2fsck, e2label, eject, hdparm, resize2fs, tune2fs
- [terraform](completions/terraform.prsh): bao, consul, fx, nomad, packer, tofu, vault, xc
- [flask](completions/flask.prsh): black, blackd, httpx, pipenv
- [man](completions/man.prsh): apropos, info, pinfo, whatis
- [make](completions/make.prsh): bmake, colormake, gmake, gnumake
- [groupdel](completions/groupdel.prsh): gpasswd, groupmems, groupmod, newgrp
- [lpr](completions/lpr.prsh): cancel, lp, lpq, lprm
- [apt](completions/apt.prsh): apt-cache, apt-get, aptitude
- [sops](completions/sops.prsh): gopass, kata-runtime, todoist
- [scp](completions/scp.prsh): rsync, sshfs
- [modprobe](completions/modprobe.prsh): modinfo, rmmod
- [pacman](completions/pacman.prsh): paru, yay
- [sudo](completions/sudo.prsh): doas, setsid, sudo-rs
- [ssh](completions/ssh.prsh): autossh, slogin
- [kill](completions/kill.prsh): pwdx, reptyr
- [service](completions/service.prsh): invoke-rc.d, update-rc.d
- [dpkg](completions/dpkg.prsh): dpkg-query, dpkg-reconfigure
- [wol](completions/wol.prsh): ether-wake, etherwake
- [usermod](completions/usermod.prsh): useradd
- [pip](completions/pip.prsh): pip3
- [code](completions/code.prsh): codium
- [dnf](completions/dnf.prsh): yum
- [which](completions/which.prsh): whereis
- [curl](completions/curl.prsh): curlie
- [su](completions/su.prsh): runuser
- [pgrep](completions/pgrep.prsh): pidof
- [gpg](completions/gpg.prsh): gpg2
- [update-alternatives](completions/update-alternatives.prsh): alternatives
- [pkg-config](completions/pkg-config.prsh): pkgconf
- [xdg-mime](completions/xdg-mime.prsh): xdg-settings
