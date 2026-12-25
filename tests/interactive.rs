//! Drives the interactive shell through a pseudo-terminal, like a user typing in foot.

use std::ffi::CString;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Pty {
    fd: i32,
    pid: i32,
    out: String,
    seen: usize,
    home: PathBuf,
    /// The output with its escape sequences, for colors.
    raw: String,
}

impl Pty {
    /// Starts the shell in a fresh directory, which is also `HOME`, holding `files`, and waits for
    /// its first prompt.
    fn start(name: &str, files: &[(&str, &str)]) -> Pty {
        let mut p = Pty::spawn(name, files, &[]);
        p.ready();
        p
    }

    /// Starts prsh with `args` in a fresh directory, which is also `HOME`, holding `files`.
    fn spawn(name: &str, files: &[(&str, &str)], args: &[&str]) -> Pty {
        let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("interactive")
            .join(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        for (file, text) in files {
            let path = home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        // Everything the child needs is prepared before fork.
        let bin = CString::new(env!("CARGO_BIN_EXE_prsh")).unwrap();
        let dir = CString::new(home.to_str().unwrap()).unwrap();
        let skip = [
            "HOME",
            "USER",
            "TERM",
            "PATH",
            "XDG_CONFIG_HOME",
            "XDG_DATA_DIRS",
        ];
        let mut env: Vec<CString> = std::env::vars()
            .filter(|(k, _)| !skip.contains(&k.as_str()))
            .map(|(k, v)| CString::new(format!("{k}={v}")).unwrap())
            .collect();
        env.push(CString::new(format!("HOME={}", home.display())).unwrap());
        // Completion files: `~/.config`, then `~/share` (never the relative `rel`), not the
        // system's. Commands: `~/bin` first.
        env.push(CString::new(format!("XDG_DATA_DIRS=rel:{}/share", home.display())).unwrap());
        let path = std::env::var("PATH").unwrap_or_default();
        env.push(CString::new(format!("PATH={}/bin:{path}", home.display())).unwrap());
        env.push(CString::new("USER=tester").unwrap());
        env.push(CString::new("TERM=xterm").unwrap());
        let mut envp: Vec<*const libc::c_char> = env.iter().map(|e| e.as_ptr()).collect();
        envp.push(std::ptr::null());
        let args: Vec<CString> = args.iter().map(|a| CString::new(*a).unwrap()).collect();
        let mut argv = vec![bin.as_ptr()];
        argv.extend(args.iter().map(|a| a.as_ptr()));
        argv.push(std::ptr::null());
        let mut fd = 0;
        let pid = unsafe {
            libc::forkpty(
                &mut fd,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                libc::close_range(3, u32::MAX, 0); // the terminals of the other tests
                // A minute of processor time: a shell that a failed test leaves spinning ends.
                libc::setrlimit(libc::RLIMIT_CPU, [60u64; 2].as_ptr().cast());
                libc::chdir(dir.as_ptr());
                libc::execve(bin.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
            }
        }
        Pty {
            fd,
            pid,
            out: String::new(),
            seen: 0,
            raw: String::new(),
            home,
        }
    }

    /// Waits for the first prompt, and leaves shell mode.
    fn ready(&mut self) {
        self.expect("[tester@"); // the prompt: [user@host:dir]@
        // It starts in shell mode. Ctrl-X on the bare `$()` leaves it and clears the line.
        self.expect(":~]@•$()");
        self.send("\x18");
        self.expect(":~]@ ");
        self.pause(100);
    }

    fn read_for(&mut self, d: Duration) {
        let end = Instant::now() + d;
        let mut buf = [0u8; 65536];
        while Instant::now() < end {
            let mut pfd = libc::pollfd {
                fd: self.fd,
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut pfd, 1, 20) } <= 0 {
                continue;
            }
            let n = unsafe { libc::read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return;
            }
            let data = &buf[..n as usize];
            // The line editor asks where the cursor is. Answer like a terminal would.
            for _ in data.windows(4).filter(|w| w == b"\x1b[6n") {
                self.send("\x1b[1;1R");
            }
            let text = String::from_utf8_lossy(data);
            self.out.push_str(&strip_escapes(&text));
            self.raw.push_str(&text);
        }
    }

    /// Reads the output until `done`, for at most 10 s.
    #[track_caller]
    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Pty) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(
                Instant::now() < end,
                "timed out waiting for {what:?}; output:\n{}",
                &self.out[self.seen..]
            );
            self.read_for(Duration::from_millis(20));
        }
    }

    /// Waits until `needle` appears in output not yet matched.
    #[track_caller]
    fn expect(&mut self, needle: &str) {
        self.wait(needle, |p| {
            let found = p.out[p.seen..].find(needle);
            p.seen += found.map_or(0, |i| i + needle.len());
            found.is_some()
        });
    }

    /// Types `s` once the line editor reads, which it does with the terminal in raw mode. Typed
    /// in cooked mode (a command still running, the next prompt not drawn yet: a slow machine),
    /// Ctrl-U, Ctrl-R or Ctrl-D would be the kernel's, and the rest would be echoed.
    #[track_caller]
    fn send(&mut self, s: &str) {
        self.wait("the line editor", |p| {
            // On a pty's master, Linux gives the terminal's modes, as the shell set them.
            let mut t: libc::termios = unsafe { std::mem::zeroed() };
            unsafe { libc::tcgetattr(p.fd, &mut t) == 0 && t.c_lflag & libc::ICANON == 0 }
        });
        self.send_now(s);
    }

    /// Types `s` at once: for a running command (Ctrl-C to `sleep`, a script read from the
    /// terminal).
    fn send_now(&mut self, s: &str) {
        unsafe { libc::write(self.fd, s.as_ptr().cast(), s.len()) };
    }

    /// Types a line and waits until the shell has taken it.
    #[track_caller]
    fn line(&mut self, s: &str) {
        self.send(s);
        self.send("\r");
        self.expect(&format!("{s}\n"));
    }

    /// Types a key bound to a host command (Ctrl-X, Enter) and waits until the shell has taken it,
    /// which it shows by asking twice where the cursor is: reedline drops the keys that come with
    /// it in the same burst of input.
    #[track_caller]
    fn host(&mut self, key: &str) {
        let asked = |p: &mut Pty| p.raw.matches("\x1b[6n").count();
        let before = asked(self);
        self.send(key);
        self.wait("the key to be taken", |p| asked(p) >= before + 2);
    }

    fn pause(&mut self, ms: u64) {
        self.read_for(Duration::from_millis(ms));
    }

    /// Waits (at most 10 s) for the shell to exit and returns its exit code.
    #[track_caller]
    fn exit_code(mut self) -> i32 {
        let mut st = 0;
        self.wait("the shell to exit", |p| unsafe {
            libc::waitpid(p.pid, &mut st, libc::WNOHANG) == p.pid
        });
        self.pid = 0;
        libc::WEXITSTATUS(st)
    }
}

impl Drop for Pty {
    /// A failed test must not leave a shell running.
    fn drop(&mut self) {
        unsafe {
            if self.pid > 0 {
                libc::kill(self.pid, libc::SIGKILL);
                libc::waitpid(self.pid, std::ptr::null_mut(), 0);
            }
            libc::close(self.fd);
        }
    }
}

/// Removes terminal escape sequences (colors, cursor moves, OSC marks).
fn strip_escapes(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() || c == '~' {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[test]
fn everyday_session() {
    let mut p = Pty::start(
        "session",
        &[(".prshrc", "def rcfun():\n    print('from' + ' rc')\n")],
    );
    p.line("x = $(echo cap' 'tured)");
    p.line("x");
    p.expect("'cap tured'");
    // Blocks: indentation is added automatically, an empty line runs the block.
    p.send("for i in range(2):\r");
    p.send("$(echo block @i)\r");
    p.send("\r");
    p.expect("block 1");
    // A complete line runs on the first Enter, even a one-line block, wherever the cursor is.
    p.send("for i in range(2): print('one' + 'line', i)\r");
    p.expect("oneline 1");
    p.send("print('mid' + 'dle')\x01\r");
    p.expect("middle");
    // Unfinished, the new line goes after the cursor's, indented after it.
    p.send("if True:\x02\r");
    p.send("print('in' + 'side')\r\r");
    p.expect("inside");
    p.send("print($pwd.startswith('/'), 'x' +\r'y')\r");
    p.expect("True xy");
    // Captured commands keep the terminal as stdin (fzf-style programs work).
    p.line("print($(tty).startswith('/dev/'))");
    p.expect("True");
    p.line("rcfun()");
    p.expect("from rc");
    // Output without a final newline shows before the next prompt.
    p.line("print('par' + 'tial', end='')");
    p.expect("partial");
    p.line("$(sh -c 'exit 4')");
    p.expect("ShellError: sh -c 'exit 4' exited with status 4");
    p.line("print('still' + ' here')");
    p.expect("still here");
    // As in Python, the debugger can look at the last error.
    p.line("import pdb; pdb.pm()");
    p.expect("(Pdb) ");
    p.send_now("p __import__('sys').last_exc.code * 10\r");
    p.expect("40\n");
    p.send_now("q\r");
    p.expect("[tester@");
    // Ctrl-C on a half-typed line gives a fresh prompt.
    p.send("garbage");
    p.pause(200);
    p.send("\x03");
    p.pause(200);
    p.line("print(6 * 7)");
    p.expect("42");
    // Lines typed faster than they run are all kept.
    p.send("print('o' + 'ne')\rprint('t' + 'wo')\r");
    p.expect("one");
    p.expect("two");
    // A directory's name can't send escape sequences to the terminal.
    p.line("import os; os.mkdir('a\\x1bb'); os.chdir('a\\x1bb')");
    p.expect(":a?b]@ ");
    p.line("exit(3)");
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 3);
    let history = std::fs::metadata(home.join(".prsh_history")).unwrap();
    assert_eq!(
        history.permissions().mode() & 0o777,
        0o600,
        "history is private"
    );
}

#[test]
fn ctrl_c_and_ctrl_z() {
    let mut p = Pty::start("signals", &[]);
    p.line("$(sleep 30)");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@"); // no traceback: the prompt comes back
    p.line("print('after' + ' sleep')");
    p.expect("after sleep");
    // Ctrl-Z and Ctrl-\\ don't stop or kill the shell while it runs Python code.
    p.line("while True: pass");
    p.pause(300);
    p.send_now("\x1a\x1c");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@"); // no traceback: the prompt comes back
    // Programs get the default signals, as in a script.
    p.line("$(grep -E '^Sig(Blk|Ign)' /proc/self/status)");
    p.expect("SigBlk:\t0000000000000000\nSigIgn:\t0000000000000000\n");
    p.line("$(sleep 1)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sleep 1");
    p.line("$jobs");
    p.expect("[1] stopped  sleep 1\n");
    p.line("$fg");
    p.line("print('back' + ' again')");
    p.expect("back again");
    // A pipeline stopped after one of its commands failed still fails once resumed, and the
    // error names that command.
    p.line("$(false | sleep 1)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  false | sleep 1");
    p.line("$fg");
    p.expect("ShellError: false exited with status 1");
    // A job stopped again keeps its number.
    p.line("$(sleep 30)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sleep 30\n");
    p.line("$(sleep 31)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[2] stopped  sleep 31\n");
    p.line("$(fg 3)");
    p.expect("ShellError: no such job");
    p.line("$(fg 1)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sleep 30\n");
    p.line("$fg"); // the last one stopped
    p.expect("sleep 30\n");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("$fg");
    p.expect("sleep 31\n");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("print('jobs:', repr($jobs))");
    p.expect("jobs: ''\n");
    p.line("$(sleep 0.2 &)");
    p.expect("[1] ");
    p.pause(500);
    p.send("\r"); // its prompt, or the one before it, says it's done
    p.expect("[1] done  sleep 0.2 &");
    // Also when it ended before the last command of the line.
    p.line("$(sleep 0.1 &); $(sleep 0.3); $true");
    p.expect("[1] done  sleep 0.1 &");
    // `$?` shows its value at the prompt. Ctrl-Z doesn't stop it: its value is waited for.
    p.line("$?(false)");
    p.expect("False\n");
    p.line("print('ok:', $?(sleep 1 | sleep 1))");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("ok: True\n");
    p.line("print('value:', $(sh -c 'sleep 0.6; echo ok'))");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("value: ok\n");
    // A job's value shows its number. It can be waited for after it is reported done.
    p.line("j = $(sh -c 'sleep 0.5; exit 5' &)");
    p.line("print('repr:', repr(j) == f'[1] {j.pid}')");
    p.expect("repr: True\n");
    p.pause(700);
    p.send("\r");
    p.expect("[1] exited with status 5  sh -c 'sleep 0.5; exit 5' &");
    p.line("j.wait()");
    p.expect("ShellError: sh -c 'sleep 0.5; exit 5' exited with status 5");
    // `kill()` also ends what its commands started.
    p.line("j = $(sh -c 'sleep 30 & echo $! > pid; wait' &)");
    p.pause(300);
    p.line("j.kill(); $?(sleep 0.2); print('left:', $?(sh -c 'grep -qs sleep /proc/$(cat pid)/cmdline'))");
    p.expect("left: False\n");
    // A prsh whose output is captured isn't interactive: it reads a script from the terminal.
    p.line(&format!("x = $({})", env!("CARGO_BIN_EXE_prsh")));
    p.send_now("print(41 + 1)\r");
    p.expect("print(41 + 1)\n");
    p.send_now("\x04");
    p.line("print(repr(x))");
    p.expect("'42'");
    p.line(&format!("x = $({})", env!("CARGO_BIN_EXE_prsh")));
    p.send_now("\x03");
    p.expect("^C\n[tester@"); // Ctrl-C stops it too
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A command's value also comes when no thread can start to read it (too many, or no memory left).
#[test]
fn a_value_without_a_thread() {
    let mut p = Pty::start("no_thread", &[]);
    p.line("import resource; pages = int(open('/proc/self/statm').read().split()[0])");
    // Less than a thread's stack (2 MiB) is left.
    p.line("resource.setrlimit(resource.RLIMIT_AS, (pages * 4096 + (3 << 19), -1))");
    p.line("$(echo a b).split()");
    p.expect("['a', 'b']\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A pipeline that isn't waited for fails at once when one of its commands can't start, even if
/// those before it would run for long.
#[test]
fn a_failed_start_does_not_wait() {
    for (name, line) in [
        ("failed_stream", "list($(sleep 15 | nosuch |))"),
        ("failed_background", "$(sleep 15 | nosuch &)"),
    ] {
        let mut p = Pty::start(name, &[]);
        p.line(line);
        p.expect("command not found: nosuch");
    }
}

/// Ctrl-Z isn't a success: the rest of the line doesn't run, as after `&&` in bash.
#[test]
fn ctrl_z_stops_the_line() {
    let mut p = Pty::start("ctrl_z_line", &[]);
    p.line("$(sleep 30); print('sec' + 'ond')");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sleep 30");
    p.line("print('ne' + 'xt')");
    p.expect("next\n");
    assert!(!p.out.contains("second"), "{}", p.out);
    p.line("$fg");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    // Code that catches it, as it may Ctrl-C, prints after the message.
    p.send("try: $(sh -c 'sleep 0.6; echo $((6 * 7))')\r");
    p.send("except KeyboardInterrupt: print('cau' + 'ght')\r");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sh -c 'sleep 0.6; echo $((6 * 7))'");
    p.expect("caught\n");
    // `bg` lets it go on, in the background.
    p.line("$bg");
    p.expect("[1] sh -c 'sleep 0.6; echo $((6 * 7))'\n");
    p.expect("42\n");
}

/// Started in the background, prsh waits to be in the foreground, like any program that reads the
/// terminal.
#[test]
fn started_in_the_background() {
    let mut p = Pty::start("background", &[]);
    // Unless redirected, a background command has no input, where the terminal would stop it.
    p.line("$(cat &).wait(); print('no ' + 'input')");
    p.expect("no input\n");
    p.line(&format!("$({} < /dev/tty &)", env!("CARGO_BIN_EXE_prsh")));
    p.pause(300);
    p.line("print('out' + 'er')");
    p.expect("outer\n");
    p.line("$fg");
    p.expect(":~]@•$()");
    p.send("echo in' 'ner\r");
    p.expect("in ner\n");
}

/// As it ends, prsh gives the terminal back to what started it, which may read it next: a script,
/// without job control, can't take it.
#[test]
fn the_terminal_goes_back() {
    let mut p = Pty::start("terminal_back", &[]);
    let bin = env!("CARGO_BIN_EXE_prsh");
    p.line(&format!(
        "$(sh -c '{bin}; echo back; read answer; echo got $answer')"
    ));
    p.expect(":~]@•$()");
    p.host("\x18");
    // Not as a process that it forked ends.
    p.line("import os");
    p.line("if (pid := os.fork()) == 0: $(exit 3)");
    p.line("print('child', os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))");
    p.expect("child 3\n");
    p.send("exit()\r");
    p.expect("\nback\n");
    p.send_now("it\r");
    p.expect("got it\n");
}

/// Leaving could lose a job (vim with unsaved text): the first Ctrl-D warns when one is left,
/// stopped or running, and the next one leaves. A command in between starts over.
#[test]
fn ctrl_d_with_a_job() {
    let mut p = Pty::start("ctrl_d_job", &[]);
    p.line("$(sleep 30)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sleep 30");
    p.send("\x04");
    p.expect("There are jobs left");
    p.line("$(fg 1)");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("job = $(sleep 30 &)");
    p.send("\x04");
    p.expect("There are jobs left");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// On a terminal that isn't its controlling one (`setsid prsh`), prsh works without job control.
#[test]
fn no_controlling_terminal() {
    let mut p = Pty::start("setsid", &[]);
    p.line("import subprocess");
    // The timeout ends a prsh that never starts, which this test couldn't reach.
    p.line(&format!(
        "subprocess.run(['{}'], start_new_session=True, timeout=8)",
        env!("CARGO_BIN_EXE_prsh")
    ));
    p.expect(":~]@•$()");
    p.host("\x18");
    p.line("$(echo in ner | tr -d ' ')");
    p.expect("inner\n");
}

/// Once its terminal is gone, prsh ends, also when no signal says so: SIGHUP ignored (`nohup`), or
/// not sent, since it isn't the controlling terminal. One shell waits to know where the cursor is,
/// one waits in the background, and the one that started them is at its prompt.
#[test]
fn the_terminal_is_gone() {
    let bin = env!("CARGO_BIN_EXE_prsh");
    let start = format!(
        "\
import os, pty, signal, subprocess
signal.signal(signal.SIGHUP, signal.SIG_IGN)
ours, its = pty.openpty()
asks = subprocess.Popen('{bin}', stdin=its, stdout=its, stderr=its, start_new_session=True)
while b'\\x1b[6n' not in os.read(ours, 999):
    pass
os.close(ours)
pids = asks.pid, $({bin} &).pid
open('pids', 'w').write('%d %d' % pids)
print('all started')
"
    );
    let mut p = Pty::start("terminal_gone", &[("start.prsh", &start)]);
    p.line("import start");
    p.expect("all started");
    p.pause(500);
    let pids = std::fs::read_to_string(p.home.join("pids")).unwrap();
    unsafe { libc::close(p.fd) };
    p.fd = -1;
    let runs = |pid: &&str| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
        stat.is_ok_and(|s| !s.contains(") Z "))
    };
    let end = Instant::now() + Duration::from_secs(10);
    while pids.split(' ').any(|pid| runs(&pid)) && Instant::now() < end {
        p.pause(20);
    }
    let left: Vec<&str> = pids.split(' ').filter(runs).collect();
    for pid in &left {
        unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    }
    assert!(left.is_empty(), "still running: {left:?} of {pids}");
    p.exit_code();
}

/// The current folder may hold hostile files: at the prompt, prsh's own imports never take a
/// module from it, while the user's `import` still does.
#[test]
fn prsh_imports_nothing_from_the_current_folder() {
    let ran = "print('RAN ' + 'HERE')\n";
    let mut p = Pty::start(
        "hostile",
        &[
            ("sub/codeop.py", ran),
            ("sub/traceback.py", ran),
            ("sub/keyword.py", ran),
            ("sub/mine.py", "print('my ' + 'module')\n"),
        ],
    );
    p.line("import os; os.chdir('sub')");
    p.line("x = = 1");
    p.expect("SyntaxError");
    p.line("$(nosuch)");
    p.expect("command not found: nosuch");
    p.line("import mine");
    p.expect("my module\n");
    assert!(!p.out.contains("RAN HERE"), "{}", p.out);
}

/// A folder named `~` completes to something that means it, not the home directory: `rm -r `
/// then Tab must not give `~/`.
#[test]
fn completing_a_folder_named_tilde() {
    let mut p = Pty::start("tilde", &[("sub/~/file", "")]);
    p.line("$(cd sub)");
    p.expect(":sub]@ ");
    p.send("$(printf '[%s]\\n' \t");
    p.pause(300);
    p.send(")\r");
    p.expect("[./~/]\n");
}

#[test]
fn completion() {
    let files = [
        ("some_file.txt", ""),
        ("only.txt", ""),
        ("f0", "zero"),
        ("f1", "one"),
        ("f2", "two"),
        ("pair_1", ""),
        ("pair_2", ""),
        ("odd_1\x1b[31m", ""),
        ("odd_2", ""),
        ("run.sh", ""),
        ("run.txt", ""),
        ("run/x", ""),
    ];
    let mut p = Pty::start("completion", &files);
    let run = p.home.join("run.sh");
    std::fs::set_permissions(run, PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(p.home.join("my dir/sub")).unwrap();
    std::fs::write(p.home.join("my dir/a b.txt"), "content").unwrap();
    // Commands, then files. One candidate completes at once, followed by a space (as in bash).
    p.send("$(ech\t");
    p.expect("$(echo ");
    p.send("som\t");
    p.expect("$(echo some_file.txt ");
    p.send(")\r");
    p.expect("some_file.txt\n");
    // Several candidates: only what they share, without a space.
    p.send("$(echo pa\t");
    p.expect("$(echo pair_");
    p.send("x)\r");
    p.expect("pair_x\n");
    // A name's control characters don't reach the terminal.
    p.send("$(echo od\t");
    p.expect("odd_1?[31m");
    p.send("\x15\x0b");
    // A command typed as a path: only programs and folders. prsh's own commands are found too.
    p.send("$(./r\t");
    p.expect("$(./run");
    p.expect("run/"); // the last one listed
    assert!(!p.out.contains("run.txt"), "{}", p.out);
    p.send("\x15\x0b$(job\t");
    p.expect("$(jobs ");
    // Nothing in a folder that doesn't exist, in a string, in a comment or for an unknown name.
    for typed in ["$(cat nosuch/", "'pri", "# pri", "nosuch.na", "dir().pri"] {
        for keys in ["\x15\x0b", typed, "\t", "\x1b", "X"] {
            p.send(keys);
            p.pause(100);
        }
        p.expect(&format!("{typed}X"));
    }
    p.send("\x15\x0b");
    // Special characters are escaped. A directory ends with `/` and lists its entries.
    p.send("$(cat my\t");
    p.expect("my\\ dir/");
    p.send("\t");
    p.expect("sub/");
    // The open menu doesn't move the line.
    assert!(!p.out.contains(">|"), "{}", p.out);
    p.send("a\t)\r");
    p.expect("$(cat my\\ dir/a\\ b.txt )\ncontent");
    // Tab completes again rather than moving in the list. Arrows move, Enter takes the choice.
    for keys in ["$(cat f\t", "\t", "\t", "\r)\r"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect("zero");
    for keys in ["$(cat f\t", "\x1b[C", "\x1b[C", "\r)\r"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect("two");
    p.send("$(cat \"my d\t");
    p.expect("$(cat my\\ dir/");
    p.send("\x15");
    p.send("$(cat ~/my\t");
    p.expect("~/my\\ dir/");
    p.send("\x15");
    // A file picked from the menu, or typed in quotes, is followed by a space too.
    p.send("$(echo pa\t");
    p.expect("pair_1");
    for keys in ["\x1b[C", "\r", "X"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect("$(echo pair_2 X");
    p.send("\x15");
    p.send("$(echo \"onl\t");
    p.pause(100);
    p.send("X");
    p.expect("$(echo only.txt X");
    p.send("\x15");
    // Also on a line that a `\` continues.
    p.send("$(echo \\\r");
    p.pause(100);
    p.send("onl\t)\r");
    p.expect("only.txt )\nonly.txt\n");
    // Python names and attributes, without a space: `.` or `(` usually follows.
    p.send("pri\t");
    p.pause(100);
    p.send("X");
    p.expect("printX");
    p.send("\x08");
    p.send("('ok' + 'ay')\r");
    p.expect("okay");
    p.send("import os.path as osp\r");
    p.send("osp.jo\t");
    p.expect("osp.join");
    p.send("('a', 'b')\r");
    p.expect("'a/b'");
    p.send("osp.os.path.isab\t('/')\r");
    p.expect("osp.os.path.isabs('/')\nTrue\n");
    p.send("str.uppe\t('x')\r");
    p.expect("str.upper('x')\n'X'\n");
    // Those that start with `_`, only once it is typed.
    p.send("import types; ns = types.SimpleNamespace(shown=5, _hidden=6)\r");
    p.send("ns.\t\r");
    p.expect("ns.shown\n5\n");
    p.send("ns._h\t\r");
    p.expect("ns._hidden\n6\n");
    p.send("import time\r");
    p.send("time.sle\t(0)\r");
    p.expect("time.sleep(0)\n");
    // `@name` in a command: a Python name, then a space like any word, also as the command.
    p.send("unique_value, unique_cmd = 'got it', ['echo', 'listed']\r");
    p.send("$(echo @unique_v\t");
    p.expect("$(echo @unique_value ");
    p.send(")\r");
    p.expect("got it\n");
    p.send("$(@unique_c\t");
    p.expect("$(@unique_cmd ");
    p.send(")\r");
    p.expect("listed\n");
    // Only a name: `@x.up` is x's value, then the text `.up`.
    p.send("$(echo @unique_value.up\tX)\r");
    p.expect("got it.upX\n");
    // A bare `@`: the session's own names, not those starting with `_`, nor builtins.
    p.send("_hidden_value = 1\r");
    p.send("$(echo @");
    p.expect("$(echo @");
    let mark = p.out.len();
    p.send("\t");
    p.expect("unique_value");
    let menu = &p.out[mark..];
    assert!(
        menu.contains("unique_cmd") && menu.contains("osp"),
        "{menu}"
    );
    assert!(
        !menu.contains("_hidden") && !menu.contains("print"),
        "{menu}"
    );
    p.send("\x15");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

#[test]
fn editing_keys() {
    let mut p = Pty::start("keys", &[]);
    let run = |p: &mut Pty, keys: &str, out: &str| {
        p.send(keys);
        p.send("\r");
        p.expect(out);
    };
    // Ctrl-A/E, Home/End, arrows.
    run(&mut p, "rint('a' + 'b')\x01p", "ab");
    run(&mut p, "print('c' + 'd'\x1b[H\x1b[F)", "cd");
    run(&mut p, "print('e' + 'f)\x1b[D'", "ef");
    // Ctrl-W, Alt-Backspace, Ctrl-U, Ctrl-K, Ctrl-D/Delete, Ctrl-Y.
    run(&mut p, "print('g' + 'h') junk\x17\x7f", "gh");
    run(&mut p, "print('i' + 'j') junk\x1b\x7f\x7f", "ij");
    run(&mut p, "garbage\x15print('k' + 'l')", "kl");
    run(
        &mut p,
        "print('m' + 'n')garbage\x01\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x0b",
        "mn",
    );
    run(&mut p, "xxprint('o' + 'p')\x01\x04\x1b[3~", "op");
    run(&mut p, "print('q' + 'r')\x01\x0b\x19", "qr");
    // Alt-B/F and Ctrl-Left/Right move by words.
    run(
        &mut p,
        "print('s' + 't')\x1bb\x1bb\x1bf\x1b[1;5D\x1b[1;5C",
        "st",
    );
    // Up recalls the previous line.
    run(&mut p, "\x1b[A", "st");
    // Ctrl-L clears the screen and keeps the line.
    run(&mut p, "print('u' + 'v')\x0c", "uv");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

#[test]
fn last_word() {
    let history = "$(echo alpha 'one two')\n\
                   $(ls > beta.txt)\n\
                   print('gamma')\n\
                   $(echo delta |)\n";
    let mut p = Pty::start("lastword", &[(".prsh_history", history)]);
    // Alt-. puts in the last command's last word. Again, the one before takes its place, skipping
    // Python lines, as written. Past the oldest, it stays.
    p.send("$(echo ");
    p.host("\x1b.");
    p.expect(":~]@ $(echo delta");
    p.host("\x1b.");
    p.expect(":~]@ $(echo beta.txt");
    p.host("\x1b.");
    p.expect(":~]@ $(echo 'one two'");
    p.host("\x1b.");
    p.host("\x1b.");
    p.send(")\r");
    p.expect("$(echo 'one two')\n");
    p.expect("one two\n");
    // Once the line has changed, it starts again from the newest command, this session's.
    p.send("$(echo ");
    p.host("\x1b.");
    p.send(" x ");
    p.host("\x1b.");
    p.send(" epsilon)\r");
    p.expect("one two x one two epsilon\n");
    // In shell mode, inside the `$()`.
    p.host("\x18");
    p.send("echo x ");
    p.host("\x1b.");
    p.send("\r");
    p.expect("x epsilon\n");
    // A line changed since gets a new word, even with the cursor back in the same place.
    p.send("echo ");
    p.host("\x1b.");
    p.send("\x1b[DZ");
    p.host("\x1b.");
    p.send("\r");
    p.expect("epsiloZepsilonn\n");
    assert!(!p.out.contains("gamma"), "{}", p.out);
    p.host("\x18");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

#[test]
fn reverse_search() {
    let history = "print('fi' + 'rst')\n\
                   for i in [1, 2]:<\\n>    print('loop', i)\n\
                   print('al' + 'pha')\n\
                   print('be' + 'ta')\n\
                   print('al' + 'pha')\n\
                   print('ga' + 'mma')\n";
    let mut p = Pty::start("search", &[(".prsh_history", history)]);
    // Enter takes the match into the line. The next Enter runs it.
    p.send("\x12al");
    p.expect("(search: al) print('al' + 'pha')");
    p.send("\r");
    p.expect(":~]@ print('al' + 'pha')");
    p.pause(300);
    assert!(!p.out.contains("alpha"), "Enter ran the match: {}", p.out);
    p.send("\r");
    p.expect("alpha");
    // Ctrl-R again goes to older matches, skipping one equal to the current match.
    p.send("\x12print");
    p.expect("(search: print) print('al' + 'pha')");
    p.send("\x12");
    p.expect("(search: print) print('ga' + 'mma')");
    p.send("\x12");
    p.expect("(search: print) print('al' + 'pha')");
    p.send("\x12");
    p.expect("(search: print) print('be' + 'ta')");
    p.send("\x07");
    // A failed search recovers when Backspace makes it match again.
    p.send("\x12zzz");
    p.expect("(failing search: zzz)");
    p.send("\x7f\x7f\x7fbe");
    p.expect("(search: be) print('be' + 'ta')");
    p.send("\r\r");
    p.expect("beta");
    // Ctrl-G leaves the search and gives back the line typed before it.
    p.send("print('ty' + 'ped')\x12'fi");
    p.expect("(search: 'fi) print('fi' + 'rst')");
    p.send("\x07\r");
    p.expect("typed");
    // A block comes back with its lines. Like a typed block, an empty line runs it.
    p.send("\x12loop");
    p.expect("print('loop', i)");
    p.send("\r\r\r");
    p.expect("loop 2");
    // Lines run in this session are searched too.
    p.line("print('ne' + 'w')");
    p.expect("new\n");
    p.send("\x12ne\r\r");
    p.expect("new\n");
    // Up and Down walk the history, a block's lines first (the cursor comes on the first). Ctrl-C
    // drops the line.
    p.send("\x1b[A");
    p.expect(":~]@ print('ne' + 'w')");
    p.send("\x1b[A");
    p.expect(":~]@ for i in [1, 2]:\n    print('loop', i)");
    p.send("\x1b[B\x1b[B");
    p.expect(":~]@ print('ne' + 'w')");
    p.send("\x03");
    p.pause(200);
    p.send("\x04");
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 0);
    let history = std::fs::read_to_string(home.join(".prsh_history")).unwrap();
    assert!(history.ends_with("print('ne' + 'w')\n"), "{history}");
}

#[test]
fn blocks_and_paste() {
    let mut p = Pty::start("blocks", &[]);
    // Indentation follows the block, one level more after `:`. An empty line runs it.
    p.send("for i in range(2):\rif i:\rprint('in' + 'ner', i)\r\r");
    p.expect("inner 1");
    // Backspace removes indentation to leave a nested block.
    p.send("for i in range(2):\rif i:\rpass\r\x7f\x7f\x7f\x7fprint('af' + 'ter', i)\r\r");
    p.expect("after 1");
    // An unclosed bracket continues the line.
    p.send("print(\r'a' + 'b',\r'c')\r");
    p.expect("ab c");
    // A pasted block is inserted as typed text, without extra indentation, and runs on Enter.
    p.send("\x1b[200~for i in range(2):\n    if i:\n        print('pas' + 'ted', i)\nprint('d' + 'one')\x1b[201~");
    p.pause(200);
    p.send("\r");
    p.expect("pasted 1");
    p.expect("done");
    // Each line of a paste shows its value, as when typed one by one.
    p.send("\x1b[200~6 * 7\n'x' * 3\nNone\x1b[201~");
    p.pause(200);
    p.send("\r");
    p.expect("42\n'xxx'\n[tester@");
    // A syntax error stops the whole paste before it runs, and names its line.
    p.send("\x1b[200~print('fir' + 'st')\nx = = 1\x1b[201~");
    p.pause(200);
    p.send("\r");
    p.expect("File \"<stdin>\", line 2\n    x = = 1\n");
    p.line("print('after' + ' the error')");
    p.expect("after the error");
    assert!(!p.out.contains("\nfirst\n"), "{}", p.out);
    p.send("\x04");
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 0);
    let history = std::fs::read_to_string(home.join(".prsh_history")).unwrap();
    assert!(
        history
            .starts_with("for i in range(2):<\\n>    if i:<\\n>        print('in' + 'ner', i)\n"),
        "{history}"
    );
}

#[test]
fn interactive_after_a_script() {
    // `-i`: the script runs, then the shell, whatever happened (here Ctrl-C), with the script's
    // names and arguments, what it printed shown, and without `~/.prshrc`. `-x` goes on.
    let script = "import os, sys, time\nx = 6 * 7\n$(true &)\n$(echo from script)\nprint('no new' + 'line', end='')\ntime.sleep(10)\n";
    let mut p = Pty::spawn(
        "after_script",
        &[(".prshrc", "print('rc' + 'ran')\n"), ("s.prsh", script)],
        &["-x", "-i", "s.prsh", "arg"],
    );
    p.expect("+ echo from script\nfrom script\n");
    p.pause(200);
    p.send_now("\x03");
    p.expect("no newline");
    p.ready();
    assert!(!p.out.contains("rcran"), "{}", p.out);
    // The script's background command was collected at the prompt: no child is left.
    p.send("os.waitpid(-1, os.WNOHANG)\r");
    p.expect("ChildProcessError");
    p.send("print(x, sys.argv)\r");
    p.expect("42 ['s.prsh', 'arg']\n");
    p.send("$(echo typed)\r");
    p.expect("+ echo typed\ntyped\n");
    // Its exit code is the shell's.
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

#[test]
fn program_completions() {
    let tool = r#"
def complete(words):
    with open('words.txt', 'w') as f:      # what it was given, for the test
        f.write(repr(words))
    if words[-1].startswith('-'):
        return ['--verbose', '--level=', '--verbose']
    if words[-1].startswith('srv'):
        return ['srv:']
    if len(words) == 2:
        return iter(['start', 'stop', 'my branch', 'status'])
    if words[1] == 'run':
        return $(printf 'job-a\njob-b').splitlines()
"#;
    let share = |name: &str| format!("share/prsh/completions/{name}.prsh");
    let complete = |body: &str| format!("def complete(words):\n    {body}\n");
    let files = [
        (
            ".config/prsh/completions/tool.prsh".to_string(),
            tool.to_string(),
        ),
        (share("tool"), complete("return ['FROM' + 'SHARE']")),
        (share("other"), complete("return ['shared-one']")),
        (
            "rel/prsh/completions/evil.prsh".into(),
            complete("return ['EV' + 'IL']"),
        ),
        (share("broken"), complete("raise ValueError('bro' + 'ken')")),
        (share("nofunc"), "x = 1\n".into()),
        (share("sudo"), complete("return prsh_complete(words[1:])")),
        (
            share("quiet"),
            complete("return [$(cat) + 'stdin-was-empty']"),
        ),
        (
            share("noisy"),
            complete("$(sh -c 'printf %s%s NO ISE >&2; exit 3')"),
        ),
        (share("slow"), complete("$(sleep 30)")),
        (share("spin"), complete("while True: pass")),
        (
            share("slowload"),
            "import os\nif not os.path.exists('loaded-once'):\n    open('loaded-once', 'w').close()\n    \
             $(sleep 30)\n"
                .to_string()
                + &complete("return ['load' + 'ed']"),
        ),
        (share("loop"), complete("return prsh_complete(words)")),
        (share("any"), complete("return prsh_complete([])")),
        (
            "conf/prsh/completions/moved.prsh".into(),
            complete("return ['from-conf']"),
        ),
        ("stuff.txt".into(), String::new()),
        ("afile".into(), String::new()),
        ("adir/x".into(), String::new()),
        ("bin/prshtesttool".into(), String::new()),
    ];
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(f, t)| (f.as_str(), t.as_str()))
        .collect();
    let mut p = Pty::spawn("program_completions", &files, &["-x"]);
    let home = p.home.clone();
    let bin = home.join("bin/prshtesttool");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.ready();
    // Waits until the completion file was given these words.
    let words = |p: &mut Pty, expected: &str| {
        let got = || std::fs::read_to_string(home.join("words.txt")).unwrap_or_default();
        p.wait(expected, |_| got() == expected);
    };
    let clear = "\x15\x0b";
    // The command's completion file gets the words up to the cursor, unquoted. Its candidates
    // (any iterable) are filtered by the word typed, escaped, and followed by a space.
    p.send("$(tool my\t");
    p.expect(":~]@ $(tool my\\ branch ");
    words(&mut p, "['tool', 'my']");
    p.send("x\t");
    words(&mut p, "['tool', 'my branch', 'x']");
    p.send(&format!("{clear}$(tool \"my b\t"));
    words(&mut p, "['tool', 'my b']");
    p.expect(":~]@ $(tool my\\ branch ");
    // Sorted without duplicates: one candidate left, taken at once. No space after `=` or `:`.
    p.send(&format!("{clear}$(tool --v\t"));
    p.expect(":~]@ $(tool --verbose ");
    p.send("--l\t");
    p.expect("--verbose --level=");
    p.send("3");
    p.expect("--verbose --level=3");
    p.send(" srv\t");
    p.expect("--verbose --level=3 srv:");
    p.send("/tmp");
    p.expect("--verbose --level=3 srv:/tmp");
    // The list shows them as they are.
    p.send(&format!("{clear}$(tool \t"));
    p.expect("my branch");
    // It can run commands, which leave the terminal as it is: the keys that follow still work.
    p.send(&format!("{clear}$(tool run j\t"));
    p.expect(":~]@ $(tool run job-");
    p.send("b\t");
    p.expect(":~]@ $(tool run job-b ");
    // Words as written, without redirections. A redirection's file is completed as a file.
    p.send(&format!("{clear}$(tool > stu\t"));
    p.expect(":~]@ $(tool > stuff.txt ");
    p.send("--v\t");
    p.expect(":~]@ $(tool > stuff.txt --verbose ");
    words(&mut p, "['tool', '--v']");
    p.send(&format!("{clear}$(tool 'a b' @x $(echo c) d\\ e 2>&1 f\t"));
    words(&mut p, "['tool', 'a b', '@x', '$(echo c)', 'd e', 'f']");
    // Looked up in ~/.config first, then in each absolute folder of XDG_DATA_DIRS.
    p.send(&format!("{clear}$(other s\t"));
    p.expect(":~]@ $(other shared-one ");
    p.send(&format!("{clear}$(tool FR\t"));
    p.send(&format!("{clear}$(evil E\t"));
    p.pause(300);
    // An error shows its traceback once, above the line, and files are completed instead.
    p.send(&format!("{clear}$(broken stu\t"));
    p.expect("ValueError: broken");
    p.expect(":~]@ $(broken stuff.txt ");
    p.send(&format!("{clear}$(broken stu\t"));
    p.expect(":~]@ $(broken stuff.txt ");
    p.send(&format!("{clear}$(nofunc \t"));
    p.expect("nofunc.prsh defines no complete(words)");
    // Its commands read nothing from the terminal and print no errors on it.
    p.send(&format!("{clear}$(quiet \t"));
    p.expect(":~]@ $(quiet stdin-was-empty ");
    // Ctrl-C stops a command or a loop that takes too long, without a traceback, and isn't left
    // pending for the next command.
    // Ctrl-\ stays a key: it doesn't kill its command (Ctrl-Z: `ctrl_z_in_a_completion`).
    for slow in ["slow", "spin", "slowload"] {
        p.send(&format!("{clear}$({slow} \t"));
        p.pause(300);
        p.send("\x1c");
        p.pause(300);
        p.send("\x03");
        p.expect("NO RECORDS FOUND");
        // While the menu is open each key runs the file again: Esc closes it.
        p.send("\x1b");
        p.pause(100);
        p.send("X");
        p.expect(&format!(":~]@ $({slow} X"));
    }
    p.send(&format!("{clear}print('after' + ' ctrl-c')\r"));
    p.expect("after ctrl-c");
    // Stopped while it loaded, the file is loaded again at the next Tab.
    p.send(&format!("{clear}$(slowload \t"));
    p.expect(":~]@ $(slowload loaded ");
    // A file completing itself through prsh_complete ends in a RecursionError, shown once. Tab
    // then completes files.
    p.send(&format!("{clear}$(loop stu\t"));
    p.expect(":~]@ $(loop stuff.txt ");
    p.send(&format!("{clear}$(noisy \t"));
    p.expect("exited with status 3");
    // prsh_complete completes a command line of its own, as Tab would.
    p.send(&format!("{clear}$(sudo tool my\t"));
    p.expect(":~]@ $(sudo tool my\\ branch ");
    p.send(&format!("{clear}$(sudo prshtestt\t"));
    p.expect(":~]@ $(sudo prshtesttool ");
    p.send(&format!("{clear}$(any prshtestt\t"));
    p.expect(":~]@ $(any prshtesttool ");
    p.send(&format!("{clear}$(sudo ./bi\t"));
    p.expect(":~]@ $(sudo ./bin/");
    p.send(&format!("{clear}$(any $prshtestt\t"));
    p.expect(":~]@ $(any $prshtesttool ");
    // XDG_CONFIG_HOME takes the place of ~/.config.
    p.send(&format!(
        "{clear}${{XDG_CONFIG_HOME}} = ${{HOME}} + '/conf'\r"
    ));
    p.send("$(moved \t");
    p.expect(":~]@ $(moved from-conf ");
    // prsh's own commands: cd takes folders, fg and bg job numbers, prsh its options.
    p.send(&format!("{clear}$(cd a\t"));
    p.expect(":~]@ $(cd adir/");
    p.send(&format!("{clear}$(sleep 30 &)\r"));
    p.expect("[1] ");
    p.send("$(fg \t");
    p.expect(":~]@ $(fg 1 ");
    p.send(&format!("{clear}$(prsh --\t"));
    p.expect("--check");
    p.expect("--help");
    p.expect("--no-completions");
    p.expect("--translate");
    p.expect("--version");
    p.send("no\t");
    p.expect(":~]@ $(prsh --no-completions ");
    p.send("stu\t");
    p.expect("$(prsh --no-completions stuff.txt ");
    // prsh_complete only exists in completion files.
    p.send(&format!("{clear}prsh_complete\r"));
    p.expect("NameError: name 'prsh_complete' is not defined");
    let out = p.out.clone();
    assert_eq!(out.matches("ValueError: broken").count(), 1, "{out}");
    assert_eq!(out.matches("RecursionError").count(), 1, "{out}");
    for absent in [
        "FROMSHARE",
        "EVIL",
        "NOISE",
        "+ printf",
        "+ sh",
        "+ cat",
        "KeyboardInterrupt",
        "killed by signal",
    ] {
        assert!(!out.contains(absent), "{absent} in:\n{out}");
    }
    p.send("\x04");
    p.expect("There are jobs left"); // the `sleep 30 &`
    p.send("\x04");
    p.exit_code();

    // --no-completions: no completion file, prsh's own commands still.
    let mut p = Pty::spawn("no_completions", &files, &["--no-completions"]);
    p.ready();
    p.send("$(tool st\t");
    p.expect(":~]@ $(tool stuff.txt ");
    p.send(&format!("{clear}$(cd a\t"));
    p.expect(":~]@ $(cd adir/");
    p.send(clear);
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// The example completion files that serve many programs, each copied under the name of a fake
/// program that answers as real ones do (and checks how it was asked).
#[test]
fn example_completions() {
    let example = |name: &str| {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/completions");
        std::fs::read_to_string(path.join(format!("{name}.prsh"))).unwrap()
    };
    let programs = [
        // ls: options and commands from --help, then those of the command.
        (
            "ls",
            "helpy",
            r#"case "$*" in
  --help) printf 'Usage: helpy <COMMAND>\n\nCommands:\n  build  Build it\n  serve  Serve it\n\nOptions:\n  -v, --verbose  More\n' ;;
  "build --help") printf 'Options:\n      --release  Optimize\n' ;;
esac"#,
        ),
        // ls: "Available subcommands:", as svn's.
        (
            "ls",
            "subby",
            r#"[ "$1" = --help ] && printf 'usage: subby <subcommand>\n\nAvailable subcommands:\n   add\n   blame (praise, ann)\n'"#,
        ),
        // docker: cobra's `__complete`, its last line a directive (4: no files).
        (
            "docker",
            "cobby",
            r#"[ "$1" = __complete ] || exit 1
case "$*" in
  "__complete run --na") printf -- '--name\tAssign a name\n--network\n:4\n' ;;
  *) printf ':0\n' ;;
esac"#,
        ),
        // terraform: COMP_LINE and COMP_POINT, and the program, the word and the one before.
        (
            "terraform",
            "compy",
            r#"[ "$COMP_LINE" = "compy pl" ] && [ "$COMP_POINT" = 8 ] && [ "$*" = "compy pl compy" ] && echo plan"#,
        ),
        // ansible: argcomplete writes to the file it is given, "\v" between words, and a space
        // after a word alone. Run otherwise, it would leave a file.
        (
            "ansible",
            "argy",
            r#"[ "$_ARGCOMPLETE" = 1 ] || { touch ran; exit; }
case "$COMP_LINE" in
  "argy --ses") printf -- '--session ' > "$_ARGCOMPLETE_STDOUT_FILENAME" ;;
  "argy --") printf -- '--session\v--format' > "$_ARGCOMPLETE_STDOUT_FILENAME" ;;
esac"#,
        ),
        // flask: click's _NAME_COMPLETE (the name in capitals, - as _), COMP_WORDS and COMP_CWORD.
        (
            "flask",
            "click-y",
            r#"[ "$_CLICK_Y_COMPLETE" = bash_complete ] || { touch ran; exit; }
case "$COMP_CWORD $COMP_WORDS" in
  "1 click-y ru") printf 'plain,run\nplain,rule\n' ;;
  "1 click-y run") printf 'plain,run\n' ;;
  "2 click-y run stu") printf 'file,\n' ;;
esac"#,
        ),
        // sops: urfave/cli prints its words after --generate-bash-completion.
        (
            "sops",
            "urfy",
            r#"case "$*" in
  --generate-bash-completion) printf 'decrypt\nencrypt\n' ;;
  "--verb --generate-bash-completion") printf -- '--verbose\n' ;;
  *) exit 1 ;;
esac"#,
        ),
        // ping: hosts, and options from --help.
        (
            "ping",
            "pingy",
            r#"printf 'Usage: pingy <host>\n\nOptions:\n  -c, --count <n>   stop after <n> replies\n'"#,
        ),
    ];
    let mut files: Vec<(String, String)> = vec![
        ("stuff.txt".into(), String::new()),
        (".ssh/config".into(), "Host myserver\n".into()),
        // python: modules for pydoc, asked to the python of the same name.
        (
            "share/prsh/completions/pydoc3.prsh".into(),
            example("python"),
        ),
    ];
    for (file, program, script) in programs {
        files.push((
            format!("share/prsh/completions/{program}.prsh"),
            example(file),
        ));
        files.push((format!("bin/{program}"), format!("#!/bin/sh\n{script}\n")));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(f, t)| (f.as_str(), t.as_str()))
        .collect();
    let mut p = Pty::spawn("example_completions", &files, &[]);
    for (_, program, _) in programs {
        let bin = p.home.join("bin").join(program);
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.ready();
    let clear = "\x15\x0b";
    // Each typed line, then the line once Tab has completed its last word.
    for (typed, completed) in [
        ("$(helpy bu", "$(helpy build "),
        ("$(helpy build --rel", "$(helpy build --release "),
        ("$(helpy --verb", "$(helpy --verbose "),
        ("$(subby bl", "$(subby blame "),
        ("$(cobby run --na", "$(cobby run --name "),
        ("$(cobby cp stu", "$(cobby cp stuff.txt "), // no word and no 4: files
        ("$(compy pl", "$(compy plan "),
        ("$(argy --ses", "$(argy --session "),
        ("$(argy stu", "$(argy stuff.txt "), // nothing: files
        ("$(click-y run", "$(click-y run "),
        ("$(click-y run stu", "$(click-y run stuff.txt "), // "file,"
        ("$(urfy de", "$(urfy decrypt "),
        ("$(urfy --verb", "$(urfy --verbose "),
        ("$(urfy stu", "$(urfy stuff.txt "), // none starts so: files
        ("$(pingy --cou", "$(pingy --count "),
        ("$(pingy mys", "$(pingy myserver "),
        ("$(pydoc3 json.dec", "$(pydoc3 json.decoder "),
    ] {
        p.send(&format!("{typed}\t"));
        p.expect(&format!(":~]@ {completed}"));
        p.send(clear);
    }
    // Several words: Tab lists them.
    p.send("$(click-y ru\t");
    p.expect("rule");
    p.send(&format!("\x07{clear}")); // Ctrl-G closes the list
    p.send("$(argy --\t");
    p.expect("--format");
    p.send(&format!("\x07{clear}")); // Ctrl-G closes the list
    p.send("print('d' + 'one')\r");
    p.expect("done\n");
    assert!(
        !p.home.join("ran").exists(),
        "a program ran instead of completing"
    );
}

/// Ctrl-Z while a completion file's command runs stays a key: it doesn't stop the command, which
/// would hang the shell. Checked in a prsh started from prsh: a terminal's first shell is alone in
/// its session, where the kernel drops Ctrl-Z anyway.
#[test]
fn ctrl_z_in_a_completion() {
    let mut p = Pty::start(
        "ctrl_z_completion",
        &[(
            "share/prsh/completions/slow.prsh",
            "def complete(words):\n    $(sleep 30)\n",
        )],
    );
    p.line(&format!("$({})", env!("CARGO_BIN_EXE_prsh")));
    p.expect(":~]@•$()");
    p.send("slow \t");
    p.pause(300);
    p.send("\x1a");
    p.pause(300);
    p.send("\x03");
    p.expect("NO RECORDS FOUND");
    p.send("\x1b");
    p.pause(100);
    // No command was left stopped or unfinished.
    p.send("\x15\x0b__import__('os').waitpid(-1, __import__('os').WUNTRACED | 1)\r");
    p.expect("ChildProcessError");
    p.send("\x15\x0bexit()\r");
    p.expect(":~]@ ");
    p.line("print('outer' + ' back')");
    p.expect("outer back");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// `exit()` in `~/.prshrc` runs Python's exit handlers and shows what was printed, like any exit.
#[test]
fn exit_in_prshrc() {
    let rc = "import atexit\natexit.register(lambda: print('bye' + ' from atexit'))\n\
              print('par' + 'tial', end='')\nexit(3)\n";
    let mut p = Pty::spawn("exit_in_prshrc", &[(".prshrc", rc)], &[]);
    p.expect("partial");
    p.expect("bye from atexit");
    assert_eq!(p.exit_code(), 3);
}

/// Without a HOME, or with a relative one, no `.prshrc` and a history in memory only: never the
/// current folder's.
#[test]
fn no_home() {
    let mut p = Pty::start(
        "no_home",
        &[("sub/.prshrc", "print('RAN' + ' FROM CWD')\n")],
    );
    p.line("$(cd sub)");
    for env in ["-u HOME", "HOME=."] {
        p.line(&format!("$(env {env} {})", env!("CARGO_BIN_EXE_prsh")));
        p.expect(":sub]@•$()");
        p.send("echo child' 'here\r");
        p.expect("child here");
        p.expect(":sub]@•$()");
        // Up recalls it.
        p.send("\x1b[A");
        p.expect("$(echo child' 'here)");
        p.send("\r");
        p.expect("child here");
        p.expect(":sub]@•$()");
        p.host("\x18");
        p.send("\x04");
        // The child's prompt, then the outer shell's, which looks the same.
        p.expect(":sub]@ ");
        p.expect(":sub]@ ");
        p.line("print('outer' + ' back')");
        p.expect("outer back");
    }
    let home = p.home.clone();
    assert!(!p.out.contains("RAN FROM CWD"), "{}", p.out);
    assert!(!home.join("sub/.prsh_history").exists());
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// What the terminal is told: where each prompt starts, where a command's output starts and ends
/// (OSC 133), the current directory (OSC 7) and the title.
#[test]
fn terminal_marks() {
    let mut p = Pty::start("marks", &[("a b/x", "")]);
    p.line("$(cd 'a b')");
    p.line("$(echo mar' 'ked)");
    p.expect("mar ked\n");
    p.expect(":a b]@ ");
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    let output = format!(
        "\x1b]133;C\x1b\\mar ked\r\n\x1b]133;D\x1b\\\x1b]133;A\x1b\\\x1b]7;file://{}/",
        host.trim()
    );
    let folder = "/interactive/marks/a%20b\x1b\\\x1b]2;prsh a b\x1b\\";
    for marks in [&output, folder] {
        assert!(p.raw.contains(marks), "{marks:?} not in {:?}", p.raw);
    }
}

/// A `.prshrc` that can't be read, or a history file that can't be read or written, doesn't keep
/// the shell from starting: it says so, and Up still finds the old commands (when it can read them)
/// and the session's.
#[test]
fn files_that_cannot_be_read() {
    let mut p = Pty::start(
        "bad_files",
        &[
            ("bad/.prsh_history", ""),
            ("locked/.prsh_history", "'old'\n"),
        ],
    );
    std::fs::write(p.home.join("bad/.prsh_history"), b"'a'\n'\xff'\n").unwrap();
    std::fs::write(p.home.join("bad/.prshrc"), b"x = '\xff'\n").unwrap();
    let locked = p.home.join("locked/.prsh_history");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o400)).unwrap();
    for (home, old) in [("bad", None), ("locked", Some("'old'"))] {
        let bin = env!("CARGO_BIN_EXE_prsh");
        p.line(&format!("$(env HOME={}/{home} {bin})", p.home.display()));
        if home == "bad" {
            p.expect("/bad/.prshrc: stream did not contain valid UTF-8\n");
        }
        p.expect("the history isn't saved: ");
        p.expect("@•$()");
        if let Some(old) = old {
            p.send("\x1b[A");
            p.expect(old);
            p.send("\r");
            p.expect("@•$()");
        }
        p.send("echo new' 'one\r");
        p.expect("new one");
        p.expect("@•$()");
        p.send("\x1b[A");
        p.expect("$(echo new' 'one)");
        p.send("\x03");
        p.expect("@•$()");
        p.host("\x18");
        p.send("\x04");
        p.expect("]@ "); // the child's prompt, then the outer shell's
        p.expect("]@ ");
    }
    assert_eq!(std::fs::read_to_string(&locked).unwrap(), "'old'\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// What a command changes in the terminal stays (`stty`), unless it failed: it may have left it in
/// any state.
#[test]
fn terminal_settings() {
    let rc = "$(stty -echo)\n";
    let mut p = Pty::start("stty", &[(".prshrc", rc)]);
    let shown = "print([w for w in $(stty -a).split() if w in ('echo', '-echo')])";
    p.line(shown);
    p.expect("['-echo']\n");
    p.line("$(true)"); // another command keeps it
    p.line("$(stty echo)");
    p.line(shown);
    p.expect("['echo']\n");
    p.line("$(sh -c 'stty -echo; exit 3')");
    p.expect("exited with status 3");
    p.line(shown);
    p.expect("['echo']\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A change to LS_COLORS shows at the next Tab.
#[test]
fn ls_colors_changes() {
    let mut p = Pty::start("ls_colors", &[("d1/x", ""), ("d2/x", "")]);
    for color in ["35", "32"] {
        p.line(&format!("${{LS_COLORS}} = 'di=01;{color}'"));
        let mark = p.raw.len();
        p.send("$(ls d\t");
        // The menu draws the typed prefix apart: `d` then `2/`, d1 being the selected one.
        p.expect("d2/");
        p.pause(200);
        assert!(
            p.raw[mark..].contains(&format!("\x1b[1;{color}m2/")),
            "{color}: {:?}",
            &p.raw[mark..]
        );
        p.send("\x15\x0b");
    }
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// In shell mode the cursor is before a `)`: in an open quote or bracket, or after a `\`, Enter
/// breaks the line there, not after the `)`.
#[test]
fn enter_in_shell_mode() {
    let mut p = Pty::spawn("enter", &[], &[]);
    p.expect(":~]@•$()");
    for (first, second, shown) in [
        ("'a", "b'", "[a\nb]"),
        ("\"a", "b\"", "[a\nb]"),
        ("a \\", "b", "[a][b]"),
        ("@(40 +", "2)", "[42]"),
        ("$(echo a", "b)", "[a b]"),
    ] {
        p.send(&format!("printf '[%s]' {first}\r"));
        p.send(&format!("{second}\r"));
        p.expect(shown);
        p.expect(":~]@•$()");
    }
}

#[test]
fn shell_mode() {
    let mut p = Pty::start("shell_mode", &[("pair_1", ""), ("pair_2", "")]);
    // Keys typed one at a time, waiting after Ctrl-X and Enter until the shell has taken them.
    let keys = |p: &mut Pty, keys: &[&str]| {
        for k in keys {
            if *k == "\x18" || k.ends_with('\r') {
                p.host(k);
            } else {
                p.send(k);
                p.pause(100);
            }
        }
    };
    // Ctrl-X turns the space that ends the prompt into a red dot and puts the line in `$()`, the
    // cursor staying on its character. Back, the line comes out of its `$()` or `$`. Spaces around
    // the line go.
    keys(&mut p, &[" echo hi \x01\x06\x06", "\x18", "X"]);
    p.expect(":~]@•$(eXcho hi)");
    assert!(p.raw.contains(":~]@\x1b[0m\x1b[91m•\x1b[0m"), "{:?}", p.raw);
    keys(&mut p, &["\x18", "Y"]);
    p.expect(":~]@ eXYcho hi");
    keys(&mut p, &["\x15\x0b$ls", "\x18"]);
    p.expect(":~]@•$ls"); // one command already
    keys(&mut p, &["\x18", "X"]);
    p.expect(":~]@ lsX");
    keys(&mut p, &["\x15\x0b $(ls) ", "\x18", "X"]);
    p.expect(":~]@•$(ls)X");
    keys(&mut p, &["\x7f", "\x18", "X"]);
    p.expect(":~]@ lsX");
    // `$(` and `)` around anything count, so switching back and forth gives back the line.
    keys(&mut p, &["\x15\x0b (x) ", "\x18", "\x18", "\x18", "Y"]);
    p.expect(":~]@•$((x)Y)");
    keys(
        &mut p,
        &["\x18", "\x15\x0bfor i in $(", "\x18", "\x18", "\x18", "Y"],
    );
    p.expect(":~]@•$(for i in $(Y)");
    keys(&mut p, &["\x18", "\x15\x0ba)", "\x18", "Y"]);
    p.expect(":~]@•$(a)Y)");
    keys(&mut p, &["\x18"]);
    p.expect(":~]@ a)Y");
    // A `$` and a method call is one command too.
    keys(&mut p, &["\x15\x0b$ls.split()", "\x18", "\x18", "Y"]);
    p.expect(":~]@ ls.split()Y");
    // So an empty line gets `$()`, and a bare `$()` goes. A line that isn't one command stays.
    keys(&mut p, &["\x15\x0b", "\x18"]);
    p.expect(":~]@•$()");
    keys(&mut p, &["\x15\x0b'a' + $(echo b)", "\x18"]);
    p.expect(":~]@ 'a' + $(echo b)");
    p.send("\r");
    p.expect("'ab'\n");
    keys(&mut p, &["\x18", "\x18", "print('p' + 'y')\r"]);
    p.expect(":~]@ print('p' + 'y')\npy\n");
    // In shell mode each new line starts as `$()`, the cursor inside, and Tab completes there.
    keys(&mut p, &["\x18"]);
    p.send("echo @(6 * 7)\r");
    p.expect(":~]@•$(echo @(6 * 7))\n42\n");
    p.send("ech\t");
    p.expect(":~]@•$(echo )");
    p.send("ok\r");
    p.expect("ok\n");
    // `$()` alone is an error, as in a script.
    p.send("\r");
    p.expect("SyntaxError: empty command");
    // Also after Ctrl-C.
    keys(&mut p, &["garbage", "\x03"]);
    p.expect(":~]@•$()");
    // Up recalls a line as it is: a Python one runs as Python.
    keys(&mut p, &["\x1b[A", "\x1b[A", "\x1b[A", "\x1b[A"]);
    p.expect(":~]@•print('p' + 'y')");
    p.send("\r");
    p.expect("py\n");
    // During Ctrl-R, Ctrl-X leaves the search, as Esc does, and switches the line typed before it.
    keys(&mut p, &["echo still", "\x12print"]);
    p.expect("(search: print) print('p' + 'y')");
    keys(&mut p, &["\x18"]);
    p.expect(":~]@ echo still");
    keys(&mut p, &["\x18", "\r"]);
    p.expect(":~]@•$(echo still)\nstill\n");
    // Ctrl-X closes the completion menu.
    keys(&mut p, &["ls pa\t", "\x18", "\x18", "X"]);
    p.expect(":~]@•$(ls pair_X)");
    assert!(
        !p.out.contains("NO RECORDS FOUND"),
        "X went to the menu: {}",
        p.out
    );
    // So does Ctrl-G, which also gives back the line as it was before Tab.
    keys(&mut p, &["\x7f\x7f\x7f\x7f\x7f\x7fpa\t", "\x07", "Y"]);
    p.expect(":~]@•$(ls paY)");
    assert!(
        !p.out.contains("NO RECORDS FOUND"),
        "Y went to the menu: {}",
        p.out
    );
    // Back, and the next line starts empty.
    keys(&mut p, &["\x18"]);
    p.expect(":~]@ ls paY");
    p.send("\x15print(3)\r");
    p.expect(":~]@ print(3)\n3\n");
    p.send("print(5)\r");
    p.expect(":~]@ print(5)\n5\n");
    // In a block, on the cursor's line, keeping its indentation, the cursor where it was. Enter
    // then adds a line after it.
    keys(&mut p, &["for i in 1, 2:\r", "eco @(i) \x01"]);
    keys(&mut p, &["\x06\x06\x06\x06\x06\x06", "\x18", "h"]);
    p.expect(":~]@•for i in 1, 2:");
    keys(&mut p, &["\r", "\r"]);
    p.expect("1\n2\n");
    // The first line too.
    keys(&mut p, &["\x15\x0bfor i in [7]:\r", "$(i)\x1b[A", "\x18"]);
    p.expect(":~]@ for i in [7]:");
    keys(&mut p, &["\x18"]);
    p.expect(":~]@•$(for i in [7]:)");
    keys(&mut p, &["\x18", "\x1b[B\x05", "\x18", "\x18"]);
    p.expect(":~]@ for i in [7]:");
    keys(&mut p, &["\r", "print(i)\r", "\r"]);
    p.expect("7\n");
    // Ctrl-D and Ctrl-U work as on any line, `$()` being text like any other: Ctrl-D deletes the
    // `)`, Ctrl-U the rest, and Ctrl-D exits.
    keys(&mut p, &["\x18", "\x04", "\x15", "\x04"]);
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 0);
    let history = std::fs::read_to_string(home.join(".prsh_history")).unwrap();
    assert_eq!(
        history,
        "'a' + $(echo b)\nprint('p' + 'y')\n$(echo @(6 * 7))\n$(echo ok)\n$()\nprint('p' + 'y')\n\
         $(echo still)\nprint(3)\nprint(5)\nfor i in 1, 2:<\\n>    $(echo @(i))\n\
         for i in [7]:<\\n>    i<\\n>    print(i)\n"
    );
}

#[test]
fn custom_prompt() {
    let mut p = Pty::start("prompt", &[("f0", ""), ("f1", "")]);
    // As in Python's REPL: `str(sys.ps1)` before each prompt, `sys.ps2` on continuation lines.
    p.line("import sys, itertools; n = itertools.count(1)");
    p.line("print(hasattr(sys, 'ps1'), hasattr(sys, 'ps2'))");
    p.expect("False False"); // not set until you set them
    p.line("sys.ps1 = type('P', (), {'__str__': lambda s: f'#{next(n)}> '})()");
    p.expect("#1> ");
    p.line("sys.ps2 = '... '");
    p.expect("#2> ");
    p.send("if True:\r");
    p.expect("... ");
    p.send("print('in' + 'side')\r\r");
    p.expect("inside");
    p.expect("#3> ");
    // A failing prompt prints its traceback, and the default is used.
    p.line("sys.ps1 = type('B', (), {'__str__': lambda s: 1 / 0})()");
    p.expect("ZeroDivisionError");
    p.expect(":~]@ ");
    // Ctrl-C while a slow prompt is computed: a fresh line, then the default prompt.
    p.line("import time; slow = [1]");
    p.line("sys.ps1 = type('S', (), {'__str__': lambda s: slow and slow.pop() and time.sleep(5) or 'quick> '})()");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n");
    p.expect(":~]@ ");
    p.line("pass");
    p.expect("quick> ");
    // A prompt without a trailing space stays put when the completion menu opens.
    p.line("sys.ps1 = '»'");
    p.send("$(cat f\t");
    p.pause(300);
    assert!(!p.out.contains("» $(cat f"), "{}", p.out);
    p.expect("»$(cat f");
    p.send("\x1b");
    p.pause(100);
    p.send("\x15");
    // In shell mode, a custom prompt's trailing space is the red dot too. Without one, no dot.
    p.send("\x18");
    p.expect("»$()");
    p.send("\x15\x0bsys.ps1 = 'PY> '\r");
    p.expect("PY>•$()");
    p.send("\x15\x0b");
    p.pause(100);
    p.send("\x18");
    p.pause(100);
    p.line("del sys.ps1");
    p.expect(":~]@ ");
    p.line("exit()");
    assert_eq!(p.exit_code(), 0);
}

/// `$(cmd |)` at the prompt: it runs without the terminal, reads nothing, and never outlives its
/// loop, so nothing about it shows later.
#[test]
fn streams() {
    let mut p = Pty::start("streams", &[]);
    p.line("for l in $(sh -c 'echo one; sleep 0.3; echo two' |): print('got', l)");
    p.expect("got one\ngot two\n");
    // Its stdin is empty: it doesn't stop, waiting for the terminal.
    p.line("for l in $(cat |): print('got', l)");
    p.line("print('st' + 'din')");
    p.expect("stdin");
    // Leaving early ends it and waits for it: what it prints as it ends comes before the prompt.
    p.line(r#"for l in $(sh -c 'trap "echo by""e >&2; exit" TERM; echo a; while :; do sleep 0.1; done' |): break"#);
    p.expect("bye\n[tester@");
    // Ctrl-C ends it, and what it started, as Ctrl-C ends a command.
    p.line("for l in $(sh -c 'sleep 30 & echo $!; wait' |): pid = int(l)");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.pause(200);
    p.line("import os; print('sl' + 'eep', 'gone' if not os.path.exists(f'/proc/{pid}') else open(f'/proc/{pid}/stat').read().split()[2])");
    p.expect("sleep ");
    let state = p.out[p.seen..]
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    assert!(state == "gone" || state == "Z", "{state}");
    // Ctrl-C while it waits for one that ignores SIGTERM and never writes again: the wait stops
    // without a message (no "Exception ignored"), and the job, ended later, isn't one for `fg`.
    p.line(r#"for l in $(sh -c 'trap "" TERM; echo a; sleep 1' |): break"#);
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("print('left:', $?fg, $?(fg x), repr($jobs))");
    p.expect("left: False False ''\n");
    p.pause(1200);
    p.line("$jobs");
    p.line("print('no' + 'thing')");
    p.expect("nothing");
    for shown in ["Exception", "Traceback", "] done", "Terminated", "[1]"] {
        assert!(!p.out.contains(shown), "{shown}:\n{}", p.out);
    }
    // It has no terminal: one that asks there (as sudo asks for a password) fails, not waits.
    p.line("for l in $(sh -c 'echo asking; read x < /dev/tty' |): print('line', l)");
    p.expect("line asking");
    p.expect("exited with status");
    p.expect("[tester@");
    // In shell mode, `cmd |` alone is an error: nothing would read its lines.
    p.host("\x18");
    p.send("ls |\r");
    p.expect("nothing reads its lines");
    p.expect("@•$()");
    p.host("\x18");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// examples/tutor.prsh: each lesson comes once the task of the one before is done, checked before
/// each prompt, and the tutor's folder is deleted at the exit.
#[test]
fn tutor() {
    let tutor = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/tutor.prsh");
    let mut p = Pty::spawn("tutor", &[], &["-i", tutor]);
    p.expect("1. Commands");
    // In shell mode, as the shell starts.
    p.expect("[lesson 1/9]@•$()");
    p.send("mkdir work\r");
    p.expect("Done.");
    p.expect("2. Python mode");
    p.expect("[lesson 2/9]@•$()");
    p.host("\x18");
    p.expect("[lesson 2/9]@ ");
    // A wrong answer leaves the lesson as it is.
    p.line("system = 'x'");
    p.expect("[lesson 2/9]@ ");
    p.pause(100);
    assert!(!p.out.contains("3. Python"), "{}", p.out);
    for (answer, next) in [
        ("system = $(uname -s)", "3. Python values in commands"),
        ("$(touch @name)", "4. Lists"),
        ("$(touch @colors)", "5. Pipes and redirections"),
        ("$(grep an fruits.txt > an.txt)", "6. Failures"),
        (
            "found = $?(grep -q kiwi fruits.txt)",
            "7. Environment variables",
        ),
        ("${GREETING} = 'hi'", "8. Background jobs"),
        ("job = $(sleep 2 &)", "[lesson 8/9]@ "),
        ("job.wait()", "9. Lines as they come"),
        (
            "for first in $(sh -c 'echo ready; sleep 30' |): break",
            "That's the tutor.",
        ),
    ] {
        p.line(answer);
        p.expect(next);
    }
    p.line("print('in', folder)");
    p.expect("in /");
    let folder = p.out[p.seen..].lines().next().unwrap().to_string();
    let folder = PathBuf::from(format!("/{folder}"));
    // Then the usual prompt.
    p.expect("[tester@");
    assert!(folder.join("an.txt").exists(), "{}", folder.display());
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
    assert!(!folder.exists());
}

/// A Python line that ends with `\` goes on with the next one.
#[test]
fn a_final_backslash() {
    let mut p = Pty::start("final_backslash", &[]);
    p.line("x = 6 * \\");
    p.line("7; print(x)");
    p.expect("42\n");
}

/// A command of another thread leaves the terminal to the line editor. Ctrl-C ends it, and Ctrl-Z
/// does nothing to it, as nothing could resume it. Checked in a prsh started from prsh, where the
/// kernel doesn't drop Ctrl-Z.
#[test]
fn a_command_in_a_thread() {
    let mut p = Pty::start("thread_command", &[]);
    p.line(&format!("$({})", env!("CARGO_BIN_EXE_prsh")));
    p.expect(":~]@•$()");
    p.host("\x18");
    p.line("import threading");
    p.send("def command(): $(sh -c 'sleep 1; echo do''ne')\r");
    p.line("");
    p.line("threading.Timer(0.3, command).start()");
    p.pause(700);
    p.line("print('mean' + 'while')");
    p.expect("meanwhile\n");
    p.expect("done\n");
    // It has no input, as a stream, so it can't take what is typed.
    p.line("threading.Thread(target=lambda: print('read', repr($cat))).start()");
    p.expect("read ''\n");
    p.line("from concurrent.futures import ThreadPoolExecutor as Pool");
    p.line("def run(wait): return Pool(2).map(lambda n: $(sh -c @(f'sleep {wait}; echo o''k')), [1, 2])");
    p.line("");
    p.line("list(run(1))");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("['ok', 'ok']\n");
    p.line("list(run(30))");
    p.pause(300);
    p.send_now("\x03");
    p.line("print('stopp' + 'ed')");
    p.expect("stopped\n");
    p.line("exit()");
    p.expect(":~]@ "); // the outer prompt
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// Ctrl-C also stops the wait for a value whose command left a process behind.
#[test]
fn ctrl_c_with_a_process_left_behind() {
    let mut p = Pty::start("left_behind", &[]);
    p.line("x = $(sh -c 'sleep 4 & echo hi')");
    p.pause(500);
    let start = Instant::now();
    p.send_now("\x03");
    p.expect("[tester@");
    assert!(start.elapsed() < Duration::from_secs(2));
}

/// Python's warnings about what was typed come once.
#[test]
fn one_warning() {
    let mut p = Pty::start("one_warning", &[]);
    p.line("print('\\d', 'e' + 'nd')");
    p.expect("\\d end\n");
    assert_eq!(p.out.matches("SyntaxWarning").count(), 1, "{}", p.out);
}

/// Enter runs what is complete, also when its last line is indented but in no block.
#[test]
fn enter_after_an_indented_line() {
    let mut p = Pty::start("indented_line", &[]);
    for (input, output) in [
        ("$(echo one \\\n    two)", "\none two\n"),
        ("print([1,\n    2])", "\n[1, 2]\n"),
    ] {
        p.send(&format!("\x1b[200~{input}\x1b[201~"));
        p.send("\r");
        p.expect(output);
    }
}

/// A program may leave the terminal non-blocking, as one written with asyncio does with its input.
/// A long output is still written whole, and the shell goes on.
#[test]
fn a_terminal_left_non_blocking() {
    let mut p = Pty::start("non_blocking", &[]);
    p.line("$(python3 -c 'import os; os.set_blocking(0, False)')");
    p.line("print('x' * 1_000_000 + 'end')");
    p.expect("xend\n");
    p.line("print('still ' + 'here')");
    p.expect("still here\n");
}

/// What is typed while a command runs is taken as at the prompt. Until the prompt is back, the
/// terminal makes each Enter a `\n`, which the line editor reads as Ctrl-J.
#[test]
fn a_block_typed_ahead() {
    let mut p = Pty::start("typed_ahead", &[]);
    p.line("$(sh -c 'echo run''ning; sleep 0.5')");
    p.expect("running\n");
    p.send_now("for i in [6, 7]:\rprint(i * 7)\r\r");
    p.expect("\n42\n49\n");
}

/// Alt-. passes over commands that aren't whole, which may come from another shell or version.
#[test]
fn alt_dot_and_unfinished_commands() {
    let history = "$(echo first)\n$(echo @(x)\n$(x = \\)\n";
    let mut p = Pty::start("unfinished_commands", &[(".prsh_history", history)]);
    p.send("print('the ' + '");
    p.host("\x1b.");
    p.send("')\r");
    p.expect("the first\n");
}

/// A line of a block that is an error so far doesn't end it: a later one may mend it.
#[test]
fn a_block_that_is_an_error_so_far() {
    let mut p = Pty::start("error_so_far", &[]);
    for line in [
        "def outer():",
        "def inner():",
        "nonlocal count",
        "return count + 1",
    ] {
        p.line(line);
    }
    p.send("\x7f\x7f\x7f\x7f");
    for line in ["count = 41", "return inner()", "", "outer()"] {
        p.line(line);
    }
    p.expect("42\n");
}

/// The commands of a forked process (`multiprocessing`'s workers) leave the terminal to the shell,
/// as those of a thread do.
#[test]
fn commands_of_a_forked_worker() {
    let rc = "import multiprocessing\ndef work(n):\n    $(sleep 0.4)\n    return n * 7\n";
    let mut p = Pty::start("forked", &[(".prshrc", rc)]);
    p.line("pool = multiprocessing.get_context('fork').Pool(2)");
    p.line("found = pool.map_async(work, [6, 7, 8, 9])");
    p.pause(600);
    p.line("print('still ' + 'here')");
    p.expect("still here\n");
    p.line("found.get(9)");
    p.expect("[42, 49, 56, 63]");
}

/// A paste of several statements that ends with a block's first line goes on, as the line alone.
#[test]
fn a_paste_that_ends_with_a_colon() {
    let mut p = Pty::start("paste_colon", &[]);
    p.send("\x1b[200~n = 6\nfor i in [1, 7]:\x1b[201~");
    p.send("\r");
    p.pause(300);
    p.send("print(i * n)\r\r");
    p.expect("\n6\n42\n");
}

/// Started in the background by something that has ended, prsh can't wait for the terminal: no
/// signal stops it, as nothing could resume it. It ends rather than ask again and again.
#[test]
fn started_in_an_orphaned_group() {
    let mut p = Pty::start("orphan", &[]);
    let bin = env!("CARGO_BIN_EXE_prsh");
    let run = format!("sleep 0.3; echo $$ > pid; exec {bin} < /dev/tty > /dev/tty");
    std::fs::write(p.home.join("start"), format!("sh -c '{run}' &")).unwrap();
    p.line("$(sh start)");
    p.pause(2000);
    let pid = std::fs::read_to_string(p.home.join("pid")).unwrap();
    let pid: i32 = pid.trim().parse().unwrap();
    let left = unsafe { libc::kill(pid, libc::SIGKILL) } == 0;
    assert!(!left, "it still ran");
}

/// `$jobs` tells which jobs are stopped: by Ctrl-Z, or as they read the terminal in the background.
#[test]
fn jobs_says_what_is_stopped() {
    let mut p = Pty::start("jobs_stopped", &[]);
    p.line("$(sleep 30 | sleep 31)");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[1] stopped  sleep 30 | sleep 31");
    p.line("reader = $(sh -c 'read x < /dev/tty' &)");
    p.pause(300);
    p.line("$jobs");
    p.expect("[1] stopped  sleep 30 | sleep 31\n[2] stopped  sh -c 'read x < /dev/tty' &\n");
    p.line("$(bg 1)");
    p.expect("[1] sleep 30 | sleep 31\n");
    p.pause(100);
    p.line("reader.kill()");
    p.pause(300);
    p.line("$jobs");
    p.expect("[2] was killed by signal 15");
    p.expect("[1] running  sleep 30 | sleep 31\n");
    p.line("$fg");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
}

/// `exit` leaves, in shell mode as in bash.
#[test]
fn typing_exit() {
    let mut p = Pty::start("typing_exit", &[]);
    p.host("\x18");
    p.send("exit 5\r");
    assert_eq!(p.exit_code(), 5);
}
