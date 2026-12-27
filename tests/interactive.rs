//! Drives the interactive shell through a pseudo-terminal, like a user typing in foot.

use std::ffi::CString;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Pty {
    fd: i32,
    pid: i32,
    /// The text that came. The line editor only sends what changed in its lines: they are here
    /// whole, from the screen, each time that it has drawn.
    out: String,
    seen: usize,
    home: PathBuf,
    /// The output with its escape sequences, for colors.
    raw: String,
    /// The end of `raw` that isn't in `out` yet.
    rest: String,
    screen: vt100::Parser,
    /// The line of the screen where the prompt starts, while the line editor has the terminal.
    prompt: Option<u16>,
}

/// What ends a part of the output: the line editor has drawn (it shows the cursor), or asks where
/// the cursor is, a prompt starts, a command starts.
const DRAWN: &str = "\x1b[?25h";
const ASKS: &str = "\x1b[6n";
const PROMPT: &str = "\x1b]133;A\x1b\\";
const RUNS: &str = "\x1b]133;C\x1b\\";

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
            rest: String::new(),
            screen: vt100::Parser::new(2000.try_into().unwrap(), vt100::Parser::DEFAULT_COLS, 0),
            prompt: None,
            home,
        }
    }

    /// Waits for the first prompt, `[user@host:dir] `, and the `$ ` that prsh types after it.
    fn ready(&mut self) {
        self.expect("[tester@");
        self.expect(":~] $ ");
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
            let text = String::from_utf8_lossy(&buf[..n as usize]);
            self.raw.push_str(&text);
            self.rest.push_str(&text);
            while self.show() {}
        }
    }

    /// Adds the next part of `rest` to `out`, if it is whole.
    fn show(&mut self) -> bool {
        let ends = [DRAWN, ASKS, PROMPT, RUNS].map(|end| Some(self.rest.find(end)? + end.len()));
        let end = match ends.into_iter().flatten().min() {
            Some(end) => end,
            // The line editor is drawing: it has hidden the cursor.
            None if self.prompt.is_some() && self.rest.contains("\x1b[?25l") => return false,
            None => self.rest.len(), // a command's output, as it comes
        };
        let part: String = self.rest.drain(..end).collect();
        self.screen.process(part.as_bytes());
        let screen = self.screen.screen();
        let (row, column) = screen.cursor_position();
        if part.contains("\x1b[2J") {
            self.prompt = self.prompt.and(Some(0)); // Ctrl-L
        }
        match self.prompt {
            Some(start) if part.ends_with(DRAWN) => {
                let lines = screen.contents_between(start, 0, 1999, 80);
                let lines = lines.trim_end_matches('\n');
                let below = usize::from(row.saturating_sub(start))
                    .saturating_sub(lines.matches('\n').count());
                self.out += &format!("{lines}{}", "\n".repeat(below));
            }
            _ => self.out += &strip_escapes(&part),
        }
        if part.ends_with(ASKS) {
            self.send_now(&format!("\x1b[{};{}R", row + 1, column + 1));
        } else if part.ends_with(PROMPT) {
            self.prompt = Some(row + u16::from(column > 0));
        } else if part.ends_with(RUNS) {
            self.prompt = None;
        }
        !self.rest.is_empty()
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

    /// Types Python: Ctrl-U first, which deletes the `$ ` that prsh typed.
    #[track_caller]
    fn python(&mut self, s: &str) {
        self.send(&format!("\x15{s}"));
    }

    /// Types `s` at once: for a running command (Ctrl-C to `sleep`, a script read from the
    /// terminal).
    fn send_now(&mut self, s: &str) {
        unsafe { libc::write(self.fd, s.as_ptr().cast(), s.len()) };
    }

    /// Types a line of Python and waits until the shell has taken it.
    #[track_caller]
    fn line(&mut self, s: &str) {
        self.python(s);
        self.send("\r");
        self.expect(&format!("{s}\n"));
    }

    /// Types a command, after the `$ `, and waits until the shell has taken it.
    #[track_caller]
    fn run(&mut self, command: &str) {
        self.send(command);
        self.send("\r");
        self.expect(&format!("$ {command}\n"));
    }

    /// Types `s`, then waits for the prompt that comes after it.
    #[track_caller]
    fn next_prompt(&mut self, s: &str) {
        let start = self.raw.len();
        self.send(s);
        self.wait("a prompt", |p| p.raw[start..].contains(PROMPT));
    }

    /// Waits for the state of a job, as in `[1] 4242 stopped  sleep 30`. Returns its pid.
    #[track_caller]
    fn job(&mut self, number: usize, state: &str) -> u32 {
        let from = self.seen;
        self.expect(state);
        let before = self.out[from..self.seen - state.len()].trim_end();
        let (_, pid) = before.rsplit_once(&format!("[{number}] ")).unwrap();
        pid.parse().expect(before)
    }

    fn pause(&mut self, ms: u64) {
        self.read_for(Duration::from_millis(ms));
    }

    /// Gives the window a size, and the line editor the time to see it: it waits 0.1 s for more.
    fn resize(&mut self, rows: u16, columns: u16) {
        let screen = [rows, columns].map(|n| n.max(1).try_into().unwrap());
        self.screen.screen_mut().set_size(screen[0], screen[1]);
        let size = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe { libc::ioctl(self.fd, libc::TIOCSWINSZ, &size) };
        self.pause(250);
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
    p.python("for i in range(2):\r");
    p.send("$ echo block @i\r");
    p.send("\r");
    p.expect("block 1");
    // A complete line runs on the first Enter, even a one-line block, wherever the cursor is.
    p.python("for i in range(2): print('one' + 'line', i)\r");
    p.expect("oneline 1");
    p.python("print('mid' + 'dle')\x1b[D\x1b[D\r");
    p.expect("middle");
    // Unfinished, the new line goes after the cursor's, indented after it.
    p.python("if True:\x02\r");
    p.send("print('in' + 'side')\r\r");
    p.expect("inside");
    p.python("print($pwd.startswith('/'), 'x' +\r'y')\r");
    p.expect("True xy");
    // Captured commands keep the terminal as stdin (fzf-style programs work).
    p.line("print($(tty).startswith('/dev/'))");
    p.expect("True");
    p.line("rcfun()");
    p.expect("from rc");
    // Output without a final newline shows before the next prompt.
    p.line("print('par' + 'tial', end='')");
    p.expect("partial");
    p.run("sh -c 'exit 4'");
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
    p.send("echo o''ne\recho t''wo\r");
    p.expect("one");
    p.expect("two");
    // A directory's name can't send escape sequences to the terminal.
    p.line("import os; os.mkdir('a\\x1bb'); os.chdir('a\\x1bb')");
    p.expect(":a?b] $ ");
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
    p.run("sleep 30");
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
    p.run("grep -E '^Sig(Blk|Ign)' /proc/self/status");
    p.expect("SigBlk:\t0000000000000000\nSigIgn:\t0000000000000000\n");
    p.run("sleep 1");
    p.pause(300);
    p.send_now("\x1a");
    let pid = p.job(1, "stopped  sleep 1");
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    assert!(stat.contains("(sleep) T"), "{stat}");
    p.run("jobs");
    assert_eq!(p.job(1, "stopped  sleep 1\n"), pid);
    p.run("fg %1"); // or `fg 1`, or `fg`
    p.line("print('back' + ' again')");
    p.expect("back again");
    // A pipeline stopped after one of its commands failed still fails once resumed, and the
    // error names that command.
    p.run("false | sleep 1");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  false | sleep 1");
    p.run("fg");
    p.expect("ShellError: false exited with status 1");
    // A job stopped again keeps its number.
    p.run("sleep 30");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sleep 30\n");
    p.run("sleep 31");
    p.pause(300);
    p.send_now("\x1a");
    p.job(2, "stopped  sleep 31\n");
    p.run("fg 3");
    p.expect("ShellError: no such job");
    p.run("fg 1");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sleep 30\n");
    p.run("fg"); // the last one stopped
    p.expect("sleep 30\n");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.run("fg");
    p.expect("sleep 31\n");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("print('jobs:', repr($(jobs)))");
    p.expect("jobs: ''\n");
    p.line("$& sleep 0.2");
    p.expect("[1] ");
    p.pause(500);
    p.send("\r"); // its prompt, or the one before it, says it's done
    p.expect("[1] done  sleep 0.2\n");
    // Also when it ended before the last command of the line.
    p.line("$&(sleep 0.1); $(sleep 0.3); $true");
    p.expect("[1] done  sleep 0.1\n");
    // `$?` shows its value at the prompt. Ctrl-Z doesn't stop a command whose output Python reads.
    p.line("$? false");
    p.expect("False\n");
    p.line("print('value:', $(sh -c 'sleep 0.6; echo ok'))");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("value: ok\n");
    // A job's value shows its number. It can be waited for after it is reported done.
    p.line("j = $&(sh -c 'sleep 0.5; exit 5')");
    p.line("print('repr:', repr(j) == f'[1] {j.pid}')");
    p.expect("repr: True\n");
    p.pause(700);
    p.send("\r");
    p.expect("[1] exited with status 5  sh -c 'sleep 0.5; exit 5'\n");
    p.line("j.wait()");
    p.expect("ShellError: sh -c 'sleep 0.5; exit 5' exited with status 5");
    // `kill()` also ends what its commands started.
    p.line("j = $&(sh -c 'sleep 30 & echo $! > pid; wait')");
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
    // So does a command whose errors are read too. It is a KeyboardInterrupt, not a result.
    p.line("r = $! sleep 30");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("print('r' in globals())");
    p.expect("False\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A command's value also comes when no other thread can start (too many, or no memory left).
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
        ("failed_stream", "list($|(sleep 15 | nosuch))"),
        ("failed_background", "$&(sleep 15 | nosuch)"),
    ] {
        let mut p = Pty::start(name, &[]);
        p.line(line);
        p.expect("command not found: nosuch");
    }
}

/// A program may stop itself on Ctrl-Z, as `fzf` did with its whole group. When Python reads its
/// output, it goes on at once: nothing else could resume it.
#[test]
fn a_value_from_a_program_that_stops_itself() {
    let mut p = Pty::start("stops_itself", &[]);
    p.line("print('value:', $(sh -c 'kill -STOP 0; echo o''k'))");
    p.expect("value: ok\n");
}

/// Ctrl-Z stops a command that gives `True` or `False`, as `if cmd` in bash. Undone, it would hang
/// the shell: a pager stops a moment after the command that started it, and nothing would wake it.
#[test]
fn ctrl_z_in_a_pager() {
    let pager = "
import os, signal, time
def stop(*_):
    time.sleep(0.2)  # `less` tidies the terminal first
    os.kill(os.getpid(), signal.SIGSTOP)
signal.signal(signal.SIGTSTP, stop)
print('sho' + 'wn', flush=True)
input()
";
    let mut p = Pty::start("pager", &[("pager.py", pager)]);
    p.line("$?(sh -c 'python3 pager.py; echo af''ter')");
    p.expect("shown\n");
    p.send_now("\x1a");
    p.job(1, "stopped  sh -c");
    p.pause(400);
    p.run("fg");
    p.send_now("\r");
    p.expect("after\n");
}

/// Ctrl-Z isn't a success: the rest of the line doesn't run, as after `&&` in bash.
#[test]
fn ctrl_z_stops_the_line() {
    let mut p = Pty::start("ctrl_z_line", &[]);
    p.line("$(sleep 30); print('sec' + 'ond')");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sleep 30");
    p.line("print('ne' + 'xt')");
    p.expect("next\n");
    assert!(!p.out.contains("second"), "{}", p.out);
    p.run("fg");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    // Code that catches it, as it may Ctrl-C, prints after the message.
    p.python("try: $(sh -c 'sleep 2; echo $((6 * 7))')\r");
    p.send("except KeyboardInterrupt: print('cau' + 'ght')\r");
    p.expect("'ght')\n"); // taken
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sh -c 'sleep 2; echo $((6 * 7))'");
    p.expect("caught\n");
    // `bg` lets it go on, in the background.
    p.run("bg");
    p.expect("[1] sh -c 'sleep 2; echo $((6 * 7))'\n");
    p.expect("42\n");
}

/// Started in the background, prsh waits to be in the foreground, like any program that reads the
/// terminal.
#[test]
fn started_in_the_background() {
    let mut p = Pty::start("background", &[]);
    // Unless redirected, a background command has no input, where the terminal would stop it.
    p.line("$&(cat).wait(); print('no ' + 'input')");
    p.expect("no input\n");
    p.line(&format!("$&({} < /dev/tty)", env!("CARGO_BIN_EXE_prsh")));
    p.pause(300);
    p.line("print('out' + 'er')");
    p.expect("outer\n");
    p.run("fg");
    p.expect(":~] $ ");
    p.send("echo in' 'ner\r");
    p.expect("in ner\n");
}

/// As it ends, prsh gives the terminal back to what started it, which may read it next: a script,
/// without job control, can't take it.
#[test]
fn the_terminal_goes_back() {
    // The script leaves a process in the group of that `sh`, which must not end with it.
    let script = "import subprocess; subprocess.Popen(['sleep', '30'])";
    let files = [("editor", EDITOR), ("s.prsh", script)];
    let mut p = Pty::start("terminal_back", &files);
    let bin = env!("CARGO_BIN_EXE_prsh");
    p.run(&format!(
        "sh -c '{bin} -i s.prsh; echo back; read answer; echo got $answer'"
    ));
    p.ready();
    // Not as a process that it forked ends.
    p.line("import os");
    p.line("if (pid := os.fork()) == 0: $(exit 3)");
    p.line("print('child', os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))");
    p.expect("child 3\n");
    // Nor to a stopped program, or one in the background, which has it only to set it back as it
    // ends.
    p.line("$& sh editor < /dev/tty > log");
    p.wait("the first one", |p| {
        p.home.join("log").metadata().is_ok_and(|log| log.len() > 0)
    });
    p.run("sh editor");
    p.expect("opens\n");
    p.send_now("\x1a");
    p.job(2, "stopped  sh editor\n");
    p.send("exit\r");
    p.expect("closes\nback\n");
    let log = std::fs::read_to_string(p.home.join("log")).unwrap();
    assert_eq!(log, "opens\ncloses\n");
    p.send_now("it\r");
    p.expect("got it\n");
}

/// As an editor does, it sets the terminal back when SIGTERM ends it. (`sh` may say on stderr that its
/// `sleep` ended too.)
const EDITOR: &str = "\
exec 2> /dev/null
trap 'stty sane; echo closes; exit' TERM
echo $$ > editor.pid
echo opens
while :; do sleep 0.1; done
";

/// A script in the background never takes the terminal from the shell, even for what it ends.
#[test]
fn a_script_in_the_background_takes_no_terminal() {
    let script = "import subprocess, time\nsubprocess.Popen(['sh', 'editor'])\ntime.sleep(0.5)";
    let files = [("s.prsh", script), ("editor", EDITOR)];
    let mut p = Pty::start("background_end", &files);
    let bin = env!("CARGO_BIN_EXE_prsh");
    p.line(&format!("job = $&({bin} s.prsh < /dev/tty)"));
    p.expect("opens\n");
    let stopped = |p: &Pty| {
        let pid = std::fs::read_to_string(p.home.join("editor.pid")).unwrap_or_default();
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
        stat.is_ok_and(|s| s.contains(") T "))
    };
    p.wait("the editor to stop", |p| {
        p.pause(20);
        stopped(p)
    });
    p.pause(200);
    p.send("echo in' 'ner\r");
    p.expect("in ner\n");
}

/// What a background job prints while a line is typed stays on the screen, as in bash.
#[test]
fn the_output_of_a_job_stays() {
    let mut p = Pty::start("job_output", &[]);
    p.line("job = $&(sh -c 'until [ -e go ]; do sleep 0.01; done; printf \"%s\\n\" one two')");
    p.send("echo typed");
    p.expect("$ echo typed");
    std::fs::write(p.home.join("go"), "").unwrap();
    p.expect("one\ntwo\n");
    p.send(" o''n\r");
    p.expect("typed on\n");
    let screen = p.screen.screen().contents();
    assert!(screen.contains("one\ntwo\n"), "{screen}");
}

/// Leaving could lose a job (vim with unsaved text): the first Ctrl-D warns when one is left,
/// stopped or running, and the next one leaves. A command in between starts over.
#[test]
fn ctrl_d_with_a_job() {
    let mut p = Pty::start("ctrl_d_job", &[]);
    p.run("sleep 30");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sleep 30");
    p.send("\x04");
    p.expect("There are jobs left");
    p.run("fg 1");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("job = $&(sleep 30)");
    p.send("\x04");
    p.expect("There are jobs left");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// The line editor draws on stderr. With that in a file, prsh reads the terminal as a script, as
/// bash does.
#[test]
fn errors_in_a_file() {
    let mut p = Pty::start("errors_in_a_file", &[]);
    p.run(&format!("{} 2> errors", env!("CARGO_BIN_EXE_prsh")));
    p.pause(300);
    p.send_now("print('ty' + 'ped')\n\x04");
    p.expect("typed\n");
    let errors = std::fs::read_to_string(p.home.join("errors")).unwrap();
    assert_eq!(errors, "");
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
    p.ready();
    p.run("echo in ner | tr -d ' '");
    p.expect("inner\n");
}

/// Once its terminal is gone, prsh ends, also when no signal says so: SIGHUP ignored (`nohup`), or
/// not sent, since it isn't the controlling terminal. One shell waits to know where the cursor is
/// (the line editor asks at the first key after a pause), one waits in the background, and the one
/// that started them is at its prompt.
#[test]
fn the_terminal_is_gone() {
    let bin = env!("CARGO_BIN_EXE_prsh");
    let start = format!(
        "\
import os, pty, signal, subprocess, time
signal.signal(signal.SIGHUP, signal.SIG_IGN)
ours, its = pty.openpty()
asks = subprocess.Popen('{bin}', stdin=its, stdout=its, stderr=its, start_new_session=True)
while b'$ ' not in os.read(ours, 999):
    pass
time.sleep(1.1)
os.write(ours, b'x')
while b'\\x1b[6n' not in os.read(ours, 999):
    pass
os.close(ours)
pids = asks.pid, $&({bin}).pid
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
    let end = Instant::now() + Duration::from_secs(10);
    while pids.split(' ').any(runs) && Instant::now() < end {
        p.pause(20);
    }
    let left: Vec<&str> = pids.split(' ').filter(|pid| runs(pid)).collect();
    for pid in &left {
        unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    }
    assert!(left.is_empty(), "still running: {left:?} of {pids}");
    p.exit_code();
}

/// The same while a command runs, with something to say of a job at the next prompt.
#[test]
fn the_terminal_is_gone_during_a_command() {
    let rc = "import signal\nsignal.signal(signal.SIGHUP, signal.SIG_IGN)\n";
    let mut p = Pty::start("gone_during_a_command", &[(".prshrc", rc)]);
    p.line("$& sleep 0.3");
    p.run("sh -c 'echo wai''ts; sleep 1'");
    p.expect("waits\n");
    unsafe { libc::close(p.fd) };
    p.fd = -1;
    assert_eq!(p.exit_code(), 1);
}

/// Whether a process still runs.
fn runs(pid: &str) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
    stat.is_ok_and(|s| !s.contains(") Z "))
}

/// The jobs end with the shell, stopped or not, and what they started too, when its window is
/// closed or it is left. What `setsid -f` starts stays.
#[test]
fn jobs_end_with_the_window() {
    for closed in [true, false] {
        let mut p = Pty::start("jobs_end", &[("editor", EDITOR)]);
        p.line("$& sh -c 'sleep 30 & echo $! > child; echo $$ > job; wait'");
        p.run("setsid -f sh -c 'echo $$ > stays; exec sleep 30'");
        p.run("sh editor");
        p.expect("opens\n");
        p.send_now("\x1a");
        p.job(2, "stopped  sh editor\n");
        let mut pids = [const { String::new() }; 4];
        p.wait("the pids", |p| {
            let read = |name| std::fs::read_to_string(p.home.join(name)).unwrap_or_default();
            pids = ["job", "child", "editor.pid", "stays"].map(read);
            pids.iter().all(|pid| pid.ends_with('\n'))
        });
        if closed {
            unsafe { libc::close(p.fd) };
            p.fd = -1;
        } else {
            p.run("exit");
            p.expect("prsh: background jobs that end with it: 2 (");
        }
        p.exit_code();
        let left = pids.each_ref().map(|pid| runs(pid));
        for pid in &pids {
            unsafe { libc::kill(pid.trim().parse().unwrap(), libc::SIGKILL) };
        }
        assert_eq!(left, [false, false, false, true], "window closed: {closed}");
    }
}

/// A script's background job has no terminal: one that asks there fails, and Ctrl-C reaches only
/// the script, which may go on.
#[test]
fn a_job_of_a_script_has_no_terminal() {
    let script = "\
try: $&(sh -c 'read x < /dev/tty').wait()
except ShellError as e: print('fails')
job = $& sleep 30
try: $ sh -c 'echo wai''ts; exec sleep 30'
except KeyboardInterrupt: print('goes on:', job.running)
";
    let mut p = Pty::spawn("script_job", &[("s.prsh", script)], &["s.prsh"]);
    p.expect("fails\n");
    p.expect("waits\n");
    p.send_now("\x03");
    p.expect("goes on: True\n");
    assert_eq!(p.exit_code(), 0);
}

/// A command whose stdin is a file still gets the terminal before it starts. Else one that sets the
/// terminal up (`less < file`) can be stopped, nearly always with a single processor.
#[test]
fn a_redirected_command_gets_the_terminal() {
    let rc = "\
import os
os.sched_setaffinity(0, {min(os.sched_getaffinity(0))})
def try_it():
    for i in range(20): $ sh -c 'stty -echo echo < /dev/tty' < /dev/null
    print('all ' + 'ran')
";
    let mut p = Pty::start("redirected", &[(".prshrc", rc)]);
    p.line("try_it()");
    p.expect("all ran\n");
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
    p.run("nosuch");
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
    p.run("cd sub");
    p.expect(":sub] $ ");
    p.send("printf '[%s]\\n' \t");
    p.pause(300);
    p.send("\r");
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
        ("bin/prshtest-a", ""),
        ("bin/prshtest_b", ""),
    ];
    let mut p = Pty::start("completion", &files);
    for program in ["run.sh", "bin/prshtest-a", "bin/prshtest_b"] {
        std::fs::set_permissions(p.home.join(program), PermissionsExt::from_mode(0o755)).unwrap();
    }
    std::fs::create_dir_all(p.home.join("my dir/sub")).unwrap();
    std::fs::write(p.home.join("my dir/a b.txt"), "content").unwrap();
    std::fs::create_dir(p.home.join("9")).unwrap();
    for i in 1..10 {
        std::fs::write(p.home.join(format!("9/{i}")), "").unwrap();
    }
    let clear = "\x15\x0b";
    // Commands, then files. One candidate completes at once, followed by a space (as in bash).
    p.send("ech\t");
    p.expect(":~] $ echo ");
    p.send("som\t");
    p.expect(":~] $ echo some_file.txt ");
    p.send("\r");
    p.expect("some_file.txt\n");
    // Several candidates: only what they share, without a space.
    p.send("echo pa\t");
    p.expect(":~] $ echo pair_");
    p.send("x\r");
    p.expect("pair_x\n");
    // In Python code too, in brackets or up to the end of the line.
    p.python("x = $(echo onl\t");
    p.expect(":~] x = $(echo only.txt ");
    p.send("); x\r");
    p.expect("'only.txt'\n");
    p.python("x = $* echo onl\t");
    p.expect(":~] x = $* echo only.txt ");
    // Right after a `$` or its sign, only the commands that such a name can be, without a space:
    // Python follows.
    for sign in ["", "?", "*"] {
        p.send(&format!("{clear}x = ${sign}prshtes\t"));
        p.expect(&format!(":~] x = ${sign}prshtest_b"));
        p.send("X");
        p.expect(&format!(":~] x = ${sign}prshtest_bX"));
    }
    p.send(&format!("{clear}$ prshtes\t"));
    p.expect("prshtest-a");
    // A name's control characters don't reach the terminal.
    p.send(&format!("{clear}$ echo od\t"));
    p.expect("odd_1?[31m");
    // A command typed as a path: only programs and folders. prsh's own commands are found too.
    p.send(&format!("{clear}$ ./r\t"));
    p.expect(":~] $ ./run");
    p.expect("run/"); // the last one listed
    assert!(!p.out.contains("run.txt"), "{}", p.out);
    p.send(&format!("{clear}$ job\t"));
    p.expect(":~] $ jobs ");
    // Nothing in a folder that doesn't exist, in a string, in a comment or for an unknown name.
    for typed in ["$ cat nosuch/", "'pri", "# pri", "nosuch.na", "dir().pri"] {
        for keys in [clear, typed, "\t", "\x1b", "X"] {
            p.send(keys);
            p.pause(100);
        }
        p.expect(&format!("{typed}X"));
    }
    // Special characters are escaped. A directory ends with `/` and lists its entries.
    p.send(&format!("{clear}$ cat my\t"));
    p.expect("my\\ dir/");
    p.send("\t");
    p.expect("sub/");
    // `..` is a folder too.
    p.send("..\t");
    p.expect(":~] $ cat my\\ dir/../");
    p.send("\x7f\x7f\x7f");
    // The open menu doesn't move the line.
    assert!(!p.out.contains(">|"), "{}", p.out);
    p.send("a\t\r");
    p.expect(":~] $ cat my\\ dir/a\\ b.txt\ncontent");
    // Tab completes again rather than moving in the list. Arrows move, Enter takes the choice.
    for keys in ["cat f\t", "\t", "\t", "\r\r"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect("zero");
    for keys in ["cat f\t", "\x1b[C", "\x1b[C", "\r\r"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect("two");
    // Nine choices are on three rows, of four at most.
    let (up, down) = ("\x1b[A", "\x1b[B");
    for keys in ["echo 9/\t", down, "\x0e", up, down, "\x10", "\x0e", "\r\r"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect("\n9/9\n");
    p.send("cat \"my d\t");
    p.expect(":~] $ cat my\\ dir/");
    p.send(&format!("{clear}$ cat ~/my\t"));
    p.expect("~/my\\ dir/");
    // A file picked from the menu, or typed in quotes, is followed by a space too.
    p.send(&format!("{clear}$ echo pa\t"));
    p.expect("pair_1");
    for keys in ["\x1b[C", "\r", "X"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect(":~] $ echo pair_2 X");
    p.send(&format!("{clear}$ echo \"onl\t"));
    p.pause(100);
    p.send("X");
    p.expect(":~] $ echo only.txt X");
    // Ctrl-G closes the menu, and gives back the line as it was before Tab.
    p.send(&format!("{clear}$ ls pa\t"));
    p.expect("pair_1");
    p.send("\x07");
    p.pause(100);
    p.send("Y");
    p.expect(":~] $ ls paY");
    // Also on a line that a `\` continues.
    p.send(&format!("{clear}$ echo \\\r"));
    p.pause(100);
    p.send("onl\t\r");
    p.expect("only.txt\nonly.txt\n");
    // Python names and attributes, without a space: `.` or `(` usually follows.
    p.python("pri\t");
    p.pause(100);
    p.send("X");
    p.expect("printX");
    p.send("\x08");
    p.send("('ok' + 'ay')\r");
    p.expect("okay");
    p.line("import os.path as osp");
    p.python("osp.jo\t");
    p.expect("osp.join");
    p.send("('a', 'b')\r");
    p.expect("'a/b'");
    p.python("osp.os.path.isab\t('/')\r");
    p.expect("osp.os.path.isabs('/')\nTrue\n");
    p.python("str.uppe\t('x')\r");
    p.expect("str.upper('x')\n'X'\n");
    // Names of any language: this one has vowel signs, which aren't alphanumeric to Rust.
    p.line("नमस्ते = 'na' + 'maste'");
    p.python("नमस्\t\r");
    p.expect("namaste'\n");
    // Those that start with `_`, only once it is typed.
    p.line("import types; ns = types.SimpleNamespace(shown=5, _hidden=6)");
    p.python("ns.\t\r");
    p.expect("ns.shown\n5\n");
    p.python("ns._h\t\r");
    p.expect("ns._hidden\n6\n");
    p.line("import time");
    p.python("time.sle\t(0)\r");
    p.expect("time.sleep(0)\n");
    // `@name` in a command: a Python name, then a space like any word, also as the command.
    p.line("unique_value, unique_cmd = 'got it', ['echo', 'listed']");
    p.send("echo @unique_v\t");
    p.expect(":~] $ echo @unique_value ");
    p.send("\r");
    p.expect("got it\n");
    p.send("@unique_c\t");
    p.expect(":~] $ @unique_cmd ");
    p.send("\r");
    p.expect("listed\n");
    // Only a name: `@x.up` is x's value, then the text `.up`.
    p.send("echo @unique_value.up\tX\r");
    p.expect("got it.upX\n");
    // A bare `@`: the session's own names, not those starting with `_`, nor builtins.
    p.line("_hidden_value = 1");
    p.send("echo @");
    p.expect(":~] $ echo @");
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
    p.send(clear);
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// The list is for the word that Tab completes. Typing past that word closes it, and Enter then
/// runs the line rather than taking a choice.
#[test]
fn the_list_closes_after_its_word() {
    let files = ["f-1", "f-10", "f-2", "out.txt"].map(|name| (name, name));
    let mut p = Pty::start("list_closes", &files);
    for keys in ["cp f\t", "1", " ", "o", "u", "\r"] {
        p.send(keys);
        p.pause(100);
    }
    p.expect(":~] $ cp f-1 ou\n[tester@");
    let read = |name: &str| std::fs::read_to_string(p.home.join(name)).unwrap();
    assert_eq!((&*read("ou"), &*read("out.txt")), ("f-1", "out.txt"));
}

#[test]
fn editing_keys() {
    let mut p = Pty::start("keys", &[]);
    // All at once, as over a slow connection: no key is lost.
    let run = |p: &mut Pty, keys: &str, out: &str| {
        p.send(&format!("{keys}\r"));
        p.expect(out);
    };
    // Ctrl-A/E, Home/End, arrows. The line starts after its `$ `.
    run(&mut p, "cho a''b\x01e", "\nab\n");
    run(&mut p, "cho c''d\x1b[He\x1b[Fe", "\ncde\n");
    run(&mut p, "echo e''g\x1b[Df", "\nefg\n");
    // Once more: before the `$ `, for Python to use the command. Then after it again.
    run(&mut p, "echo i''n\x01\x01x = ", "] x = $ echo i''n\n");
    p.line("x");
    p.expect("'in'\n");
    run(&mut p, "cho k''l\x01\x01\x01e", "\nkl\n");
    // A line without a `$ ` has only one start, a block's line too.
    run(&mut p, "\x15rint(2 * 3)\x01p", "\n6\n");
    // In a block, a command's `$ ` comes after the indentation.
    run(&mut p, "\x15for i in [7]:\r$ cho m''n\x01e\r", "\nmn\n");
    // Ctrl-U cuts to the start of its line, not the lines above.
    let block = "\x15for i in [7]:\rjunk\x15  print(i * 8)\r\r";
    run(&mut p, block, "\n56\n");
    let block = "\x15for i in [7]:\rjunk\x01\x0b print(i * 6)\r";
    run(&mut p, block, "\n42\n");
    // Ctrl-W cuts up to a space, Alt-Backspace only the last part of a path. Ctrl-U, Ctrl-K,
    // Ctrl-D/Delete, Ctrl-Y.
    run(&mut p, "echo g''h junk/junk\x17", "\ngh\n");
    run(&mut p, "echo i''j k/junk\x1b\x7f", "\nij k/\n");
    run(&mut p, "echo k''l m/no\x1b\x7f\x01\x05\x19", "\nkl m/no\n");
    run(&mut p, "garbage\x15$ echo k''l", "\nkl\n");
    let right = "\x1b[C".repeat(9);
    run(&mut p, &format!("echo m''nX\x01{right}\x0b"), "\nmn\n");
    run(&mut p, "xxecho o''p\x01\x04\x1b[3~", "\nop\n");
    run(&mut p, "echo q''r\x01\x0b\x19", "\nqr\n");
    // Alt-B/F and Ctrl-Left/Right move by words.
    let words = "echo s t\x1bb\x1bb\x1bfu\x1b[1;5D\x1b[1;5Cv";
    run(&mut p, words, "\nsuv t\n");
    // Ctrl-Z undoes, and the cursor goes back too. Ctrl-G redoes.
    run(&mut p, "echo w''x\x15\x1a", "\nwx\n");
    run(&mut p, "echo y''z\x1b[200~junk\x1b[201~\x01\x1a", "\nyz\n"); // a move is no edit
    run(&mut p, "cho y''z\x01\x1b[200~junk\x1b[201~\x1ae", "\nyz\n");
    // Ctrl-Z goes back to the `$ ` that prsh typed, not further.
    run(&mut p, "\x1aecho a''b", "\nab\n");
    run(&mut p, "x y\x17\x1a\x1a\x1a\x1aecho c''d", "\ncd\n");
    run(&mut p, "junk\x15\x1a\x07$ echo r''s", "\nrs\n");
    // Up recalls the previous line.
    run(&mut p, "\x1b[A", "\nrs\n");
    // Ctrl-L clears the screen and keeps the line.
    run(&mut p, "echo u''v\x0c", "\nuv\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

#[test]
fn last_word() {
    let history = "$ echo alpha 'one two'\n\
                   $(ls > beta.txt)\n\
                   print('gamma')\n\
                   $(echo delta |)\n"; // as in prsh 0.12: the word before the error
    let mut p = Pty::start("lastword", &[(".prsh_history", history)]);
    // Alt-. puts in the last command's last word. Again, the one before takes its place, skipping
    // lines without a command, as written. Past the oldest, it stays.
    p.send("echo ");
    p.send("\x1b.");
    p.expect(":~] $ echo delta");
    p.send("\x1b.");
    p.expect(":~] $ echo beta.txt");
    p.send("\x1b.");
    p.expect(":~] $ echo 'one two'");
    p.send("\x1b.");
    p.send("\x1b.");
    p.send("\r");
    p.expect("$ echo 'one two'\n");
    p.expect("one two\n");
    // Once the line has changed, it starts again from the newest command, this session's.
    p.send("echo ");
    p.send("\x1b.");
    p.send(" x ");
    p.send("\x1b.");
    p.send(" epsilon\r");
    p.expect("one two x one two epsilon\n");
    // In Python too.
    p.python("print('");
    p.send("\x1b.");
    p.send("')\r");
    p.expect("epsilon\n");
    // A line changed since gets a new word, even with the cursor back in the same place.
    p.send("echo ");
    p.send("\x1b.");
    p.send("\x1b[DZ");
    p.send("\x1b.");
    p.send("\r");
    p.expect("epsiloZepsilonn\n");
    // So does one where only the cursor moved.
    p.run("echo zeta");
    p.send("echo \x1b.\x1b[D\x1b.\r");
    p.expect("\nzetzetaa\n");
    // A command without arguments is its own last word.
    p.line("x = $pwd.upper()");
    p.send("echo ");
    p.send("\x1b.");
    p.expect(":~] $ echo pwd");
    p.send("\x15");
    assert!(!p.out.contains("gamma"), "{}", p.out);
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
                   $ echo ga''mma\n";
    let mut p = Pty::start("search", &[(".prsh_history", history)]);
    // Enter takes the match into the line, in place of the `$ `. The next Enter runs it.
    p.send("\x12al");
    p.expect("(search: al) print('al' + 'pha')");
    p.send("\r");
    p.expect(":~] print('al' + 'pha')");
    p.pause(300);
    assert!(!p.out.contains("alpha"), "Enter ran the match: {}", p.out);
    p.send("\r");
    p.expect("alpha");
    p.send("\x12ga'\r");
    p.expect(":~] $ echo ga''mma");
    p.send("\r");
    p.expect("\ngamma\n");
    // Ctrl-R again goes to older matches, skipping one equal to the current match.
    let (alpha, gamma) = ("print('al' + 'pha')", "$ echo ga''mma");
    p.send("\x12a'");
    p.expect(&format!("(search: a') {gamma}"));
    for older in [alpha, gamma, alpha, "print('be' + 'ta')"] {
        p.send("\x12");
        p.expect(&format!("(search: a') {older}"));
    }
    p.send("\x07");
    // A failed search recovers when Backspace makes it match again.
    p.send("\x12zzz");
    p.expect("(failing search: zzz)");
    p.send("\x7f\x08\x7fbe");
    p.expect("(search: be) print('be' + 'ta')");
    p.send("\r\r");
    p.expect("beta");
    // Ctrl-G leaves the search and gives back the line typed before it.
    p.python("print('ty' + 'ped')\x12'fi");
    p.expect("(search: 'fi) print('fi' + 'rst')");
    p.send("\x07\r");
    p.expect("typed");
    // A block comes back with its lines. Like a typed block, an empty line runs it.
    p.send("\x12loop");
    p.expect("print('loop', i)");
    p.send("\r\r\r");
    p.expect("loop 2");
    // Lines run in this session are searched too.
    p.run("echo ne''w");
    p.expect("new\n");
    p.send("\x12ne\r\r");
    p.expect("new\n");
    // They are in the file at once, not only when the shell ends.
    let history = std::fs::read_to_string(p.home.join(".prsh_history")).unwrap();
    assert!(history.ends_with("$ echo ne''w\n"), "{history}");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// Up and Down go through every line, whatever is typed, as in bash, and through a block's lines. A
/// line runs as it did.
#[test]
fn history() {
    // Newest first. The last is from prsh 0.12.
    let all = [
        "print('tw' + 'o')",
        "$ echo fi''ve",
        "for i in [3]:\n    $ echo th''ree",
        "$ echo o''ne",
        "$(echo fo''ur)",
    ];
    let entry = |line: &&str| line.replace('\n', "<\\n>") + "\n";
    let file: String = all.iter().rev().map(entry).collect();
    let mut p = Pty::start("history", &[(".prsh_history", &file)]);
    // Ctrl-P and Ctrl-N do as Up and Down, which come back to what was typed.
    for (up, down) in [("\x1b[A", "\x1b[B"), ("\x10", "\x0e")] {
        for (keys, typed) in [("", "$ "), ("\x15", ""), ("echo o", "$ echo o")] {
            p.send(keys);
            for line in all {
                p.send(up);
                p.expect(&format!(":~] {line}"));
            }
            p.send(up); // no older one
            for line in all.iter().rev().skip(1) {
                p.send(down);
                p.expect(&format!(":~] {line}"));
            }
            p.send(down);
            p.send("X");
            p.expect(&format!(":~] {typed}X"));
            p.send("\x15$ ");
        }
    }
    let up = |lines| "\x1b[A".repeat(lines);
    // Back down on a block, Up goes to its other lines, then on to the older ones.
    p.send(&(up(4) + "\x1b[B" + &up(2) + "X"));
    p.expect(":~] $ echo o''neX");
    p.send(&(up(5) + "\r"));
    p.expect("\nfour\n");
    p.send(&(up(4) + "\x1b[B\r\r")); // an empty line after the block's last one
    p.expect("\nthree\n");
    p.send(&(up(3) + "\r"));
    p.expect("\ntwo\n");
    // In a block being typed, to its other lines first.
    p.python("for i in [4]:\r");
    p.send("print(i * 2)\x1b[A\x05\x7f\x7f, 5]:\x1b[B\x05\r\r");
    p.expect("\n8\n10\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// An empty line runs a block above its other lines too, where it isn't kept: Up leaves the cursor
/// on the first line. In a string, it is one line more.
#[test]
fn a_recalled_block_runs_again() {
    let block = "for i in [3, 4]:<\\n>    print(i * 7)\n";
    let mut p = Pty::start("recalled_block", &[(".prsh_history", block)]);
    for _ in 0..2 {
        p.send("\x1b[A\r\r");
        p.expect("\n21\n28\n[tester@");
    }
    let history = std::fs::read_to_string(p.home.join(".prsh_history")).unwrap();
    assert_eq!(history, block);
    p.send("\x1b[A\rprint(i)\r\r");
    p.expect("\n3\n21\n4\n28\n");
    p.python("for i in [1]:\rs = '''a\r\rb'''\rprint([s])\x1b[A\x1b[A\r\x1b[1;5F\r\r");
    p.expect("\n['a\\n    \\n    \\n    b']\n");
}

/// One press of Up or Down is one line, also after a move or an edit, as in bash. A line that was
/// edited stays so until Enter.
#[test]
fn history_while_editing() {
    let history = "$ echo one\n$ echo two\n$ echo three\n";
    let mut p = Pty::start("history_editing", &[(".prsh_history", history)]);
    let page = ["\x1b[5~", "\x1b[6~"];
    for (up, down) in [("\x1b[A", "\x1b[B"), ("\x10", "\x0e")] {
        // `^` is Up, `v` Down, `<` Left, `{` Page Up, `}` Page Down. X shows the cursor.
        for (keys, line) in [
            ("^<^", "$ echo twoX"),
            ("^y^<^", "$ echo oneX"),
            ("^^<v", "$ echo threeX"),
            ("^y^v", "$ echo threeyX"),
            ("yz^^yvv", "$ yzX"),
            ("yz<v", "$ yXz"), // already the newest
            ("^^^<^", "$ echo onXe"),
            ("yz{", "$ echo oneX"),
            ("yz{v", "$ echo twoX"),
            ("yz^{<}", "$ yzX"),
            ("yz\x1b[1;2D^", "$ echo threeX"), // with text selected
            // Ctrl-Z goes back to the line from before, and Up goes on from there.
            ("yz^\x1a", "$ yzX"),
            ("yz^\x1a^", "$ echo threeX"),
            ("^^y^\x1a\x1a^", "$ echo oneX"),
            // Tab finds nothing: no menu is left open to take the arrows.
            ("nosuch \t^", "$ echo threeX"),
        ] {
            let keys = keys
                .replace('^', up)
                .replace('v', down)
                .replace('<', "\x1b[D");
            let keys = keys.replace('{', page[0]).replace('}', page[1]);
            p.send(&format!("{keys}X"));
            p.expect(&format!(":~] {line}"));
            p.send("\x03");
            p.expect("\n[tester@");
        }
    }
    // After Enter, it starts again from the newest line, and the edited ones are as they were.
    p.send("^^y\r".replace('^', "\x1b[A").as_str());
    p.expect("\ntwoy\n");
    p.send(&("\x1b[A".repeat(3) + "X"));
    p.expect(":~] $ echo twoX");
    p.send("\x15\x04");
    assert_eq!(p.exit_code(), 0);
}

/// In Ctrl-R's search, any other key takes the line found, then does its work, as in bash. Up and
/// Down go on from that line.
#[test]
fn keys_in_a_search() {
    let history = "$ echo one\n$ echo two\n$ echo three\n$ echo four\n";
    let mut p = Pty::start("search_keys", &[(".prsh_history", history)]);
    let (up, down) = ("\x1b[A", "\x1b[B");
    // X shows the cursor.
    for (keys, line) in [
        (up, "$ echo oneX"),
        ("\x10", "$ echo oneX"),
        (down, "$ echo threeX"),
        ("\x0e", "$ echo threeX"),
        ("\x1b[5~", "$ echo oneX"),
        ("\x1b[6~", "$ yzX"),
        ("\x1b[D", "$ echo twXo"),
        ("\x01", "$ Xecho two"),
        ("\x1b[H", "$ Xecho two"),
        ("\x1bb", "$ echo Xtwo"),
        ("\x17", "$ echo X"),
        ("\x1b.", "$ echo twofourX"),
        // Enter only takes the line. Then Up and Down go on from it too, and an edit stays.
        ("\r", "$ echo twoX"),
        (&format!("\r{up}"), "$ echo oneX"),
        (&format!("\r5{up}"), "$ echo oneX"),
        (&format!("\r5{up}{down}"), "$ echo two5X"),
        (&format!("\n{down}{down}{down}"), "$ yzX"),
        // Ctrl-Z gives back what was typed, and Ctrl-G doesn't take the line: Up starts from there.
        ("\x1a", "$ yzX"),
        (&format!("\x1a{up}"), "$ echo fourX"),
        (&format!("\x07{up}"), "$ echo fourX"),
        // Also when an old line is typed next, or was before the search.
        (&format!("\x07\x15$ echo two\x05{up}"), "$ echo fourX"),
        (
            &format!("\x07\x15$ echo t\x12one\x07wo{up}"),
            "$ echo fourX",
        ),
        (
            &format!("\x07\x15$ echo two\x12one\x07{up}"),
            "$ echo fourX",
        ),
        (
            &format!("\x07\x15$ echo two{up}\x12two\r{up}"),
            "$ echo oneX",
        ),
        // Nothing is found.
        (&format!("x\r{up}"), "$ echo fourX"),
    ] {
        p.send(&format!("yz\x12two{keys}X"));
        p.expect(&format!(":~] {line}"));
        p.send("\x03");
        p.expect("\n[tester@");
    }
    // Esc doesn't take it either.
    p.send("echo t''u\x12two");
    p.expect("(search: two) $ echo two");
    p.send("\x1b");
    p.pause(100);
    p.send("\r");
    p.expect("\ntu\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// Random keys that go through the history, move and edit give the same line as in bash, with the
/// cursor in the same place. `SEED=2 cargo test random` tries others.
#[test]
fn random_history_keys_match_bash() {
    // The first is one that no search finds: in bash, Up on the oldest line moves the cursor too.
    let history = "$ echo zero\n$ echo one\n$ echo two\n$ echo three 3\n$ echo two\n";
    // bash keeps some edits of its history after Enter: it reads the file again at each prompt.
    // The line that reads this file isn't in prsh's history.
    let rc = "history -c\nPS1='> '\nHISTCONTROL=ignoredups\n\
              PROMPT_COMMAND='history -a; history -c; history -r'\n\
              bind '\"\\e[5~\": beginning-of-history' '\"\\e[6~\": end-of-history'\n";
    let files = [
        (".prsh_history", history),
        (".bash_history", history),
        ("rc", rc),
    ];
    let mut ours = Pty::start("random_keys", &files);
    let mut bash = Pty::start("random_keys_bash", &files);
    bash.send("env INPUTRC=/dev/null bash --norc\r"); // the system's files may bind keys
    bash.expect("\nbash-");
    bash.send(". ./rc\r");
    bash.expect("\n> ");
    // Up, Down, Ctrl-P, Ctrl-N, Page Up, Page Down, Left, Right, Ctrl-E, Backspace, Delete, Ctrl-U,
    // Ctrl-K, Ctrl-W and two pastes (bash forgets letters typed one by one in a line edited before).
    let keys = "\x1b[A \x1b[A \x1b[A \x1b[B \x1b[B \x10 \x0e \x1b[5~ \x1b[6~ \x1b[D \x1b[D \x1b[C \x05 \x7f \
                \x1b[3~ \x15 \x0b \x17 \x1b[200~ab\x1b[201~ \x1b[200~cd\x1b[201~";
    let keys: Vec<&str> = keys.split(' ').collect();
    let mut state: u64 = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    let mut random = |most: usize| {
        state = state.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(1);
        (state >> 33) as usize % (most + 1)
    };
    for i in 0..100 {
        // Some start with a Ctrl-R. In bash, the cursor is then where the text was found.
        let search = ["", "", "\x12two\x05", "\x12one\x1b[A", "\x12e\x1b[B"][random(4)];
        let typed: String = (0..=random(12))
            .map(|_| keys[random(keys.len() - 1)])
            .collect();
        let typed = format!("{search}{typed}");
        // X where the cursor is. As a comment, the line only goes to the history file. It ends with
        // a dot, since prsh drops the spaces there.
        let line = |p: &mut Pty, start: &str, file: &str| {
            p.send(&format!("{start}{typed}X\x05.\x01\x01# {i} \r"));
            let file = p.home.join(file);
            let mut last = String::new();
            p.wait("the line in the history", |_| {
                let text = std::fs::read_to_string(&file).unwrap();
                last = text.lines().last().unwrap().into();
                last.starts_with(&format!("# {i} "))
            });
            last
        };
        let theirs = line(&mut bash, "$ ", ".bash_history");
        assert_eq!(line(&mut ours, "", ".prsh_history"), theirs, "{typed:?}");
    }
}

/// After any keys, through lines and blocks, the prompt still works. `SEED=2 cargo test random`
/// tries others.
#[test]
fn random_keys_in_blocks() {
    let history = "$ printf one\nfor i in range(2):<\\n>    if i:<\\n>        print(i)<\\n>\n\
                   x = [1,<\\n>     2]\n$ printf 'a<\\n>b' |<\\n>cat\n1 + 1\n$ printf é漢 😀\n";
    // Those of `random_history_keys_match_bash`, then Alt-., Ctrl-A, Ctrl-Z, Ctrl-G, Ctrl-R, Esc, Ctrl-L,
    // Enter, and what a block is made of.
    let keys = "\x1b[A \x1b[A \x1b[A \x1b[B \x1b[B \x10 \x0e \x1b[5~ \x1b[6~ \x1b[D \x1b[D \x1b[C \x05 \x7f \
                \x1b[3~ \x15 \x0b \x17 \x1b. \x01 \x1a \x07 \x12 \x12i \x1b \x0c \r \r x 1 é漢 : ( ) ' \" \\ |";
    let keys: Vec<&str> = keys.split(' ').collect();
    let paste = "\x1b[200~if 1:\n    print(1)\nprint(2)\x1b[201~";
    let seed: u64 = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    std::thread::scope(|s| {
        for thread in 0..8 {
            let keys = &keys;
            s.spawn(move || {
                let name = format!("random_blocks/{thread}");
                let mut p = Pty::start(&name, &[(".prsh_history", history)]);
                p.line("${PATH} = '/none'"); // so that these keys start no program
                let mut state = 8 * seed + thread;
                let mut random = |most: usize| {
                    state = state.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(1);
                    (state >> 33) as usize % (most + 1)
                };
                for i in 0..20 {
                    let typed: String = (0..=random(30))
                        .map(|_| keys[random(keys.len() - 1)])
                        .collect();
                    // Two Z show that all is read: after an Esc, the first is an Alt-Z. On a busy
                    // machine, what comes after an Enter may wait for the next key (see CLAUDE.md).
                    p.send(&format!("{}{typed}ZZ", ["", "", paste][random(2)]));
                    let mut late = Some(Instant::now() + Duration::from_secs(2));
                    p.wait("Z", |p| {
                        if late.take_if(|t| *t < Instant::now()).is_some() {
                            p.send_now("Y");
                        }
                        p.out[p.seen..].contains('Z')
                    });
                    p.expect("Z");
                    p.next_prompt("\x07\x03");
                    p.line(&format!("print('ok' + '{i}')"));
                    p.expect(&format!("ok{i}\n"));
                }
            });
        }
    });
}

/// The line editor only sends what changed: after random keys, typed one by one, the screen is the
/// same as when all is drawn again (Ctrl-L), with the cursor in the same place. `SEED=2 cargo test
/// random` tries others.
#[test]
fn random_keys_are_drawn_right() {
    let long = "long ".repeat(30);
    let history = format!(
        "$ echo one\nfor i in range(2):<\\n>    if i:<\\n>        print(i)<\\n>\n\
         $ echo {long}\n$ echo é漢 😀\n"
    );
    // Moves, edits, undo, redo, Up and Down, Alt-., what takes one or two columns, and pastes.
    let keys = "\x1b[A \x1b[A \x1b[B \x10 \x0e \x1b[5~ \x1b[6~ \x1b[D \x1b[D \x1b[C \x1bb \x1bf \x05 \x01 \x7f \
                \x1b[3~ \x15 \x0b \x17 \x19 \x1b. \x1a \x07 a b1 é 漢 😀 ( ' \" @x $ \x1b[200~two\nlines\x1b[201~ LONG";
    let keys: Vec<String> = keys.split(' ').map(|k| k.replace("LONG", &long)).collect();
    // The usual one, colors, two lines, and what takes two columns.
    let prompts = ["", "'\\x1b[34mdir\\x1b[0m '", "'above\\n> '", "'漢 ▶ '"];
    let seed: u64 = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    std::thread::scope(|s| {
        for (thread, prompt) in prompts.into_iter().cycle().take(8).enumerate() {
            let (keys, history) = (&keys, &history);
            s.spawn(move || {
                let [mut typed, mut drawn] = ["typed", "drawn"].map(|name| {
                    let name = format!("random_drawn/{thread}_{name}");
                    let mut p = Pty::start(&name, &[(".prsh_history", history)]);
                    if !prompt.is_empty() {
                        let set = format!("\x15import sys; sys.ps2 = '… '; sys.ps1 = {prompt}\r");
                        p.next_prompt(&set);
                    }
                    p
                });
                let mut state = 8 * seed + thread as u64;
                let mut random = |most: usize| {
                    state = state.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(1);
                    (state >> 33) as usize % (most + 1)
                };
                for _ in 0..15 {
                    let some: Vec<&str> = (0..=random(15))
                        .map(|_| &*keys[random(keys.len() - 1)])
                        .collect();
                    for key in &some {
                        typed.send(key);
                        typed.pause(1);
                    }
                    drawn.send(&some.concat());
                    drawn.send("\x0c");
                    // From the prompt on. The Z shows that all that comes before it was read.
                    let screens = [&mut typed, &mut drawn].map(|p| {
                        p.send("Z");
                        let mut screen = (String::new(), 0, 0);
                        p.wait("Z", |p| {
                            let Some(top) = p.prompt else { return false };
                            let all = p.screen.screen();
                            let (row, column) = all.cursor_position();
                            let text = all.contents_between(top, 0, 1999, 80);
                            let text = text.trim_end_matches('\n').to_string();
                            screen = (text, row.saturating_sub(top), column);
                            p.rest.is_empty() && screen.0.contains('Z')
                        });
                        screen
                    });
                    assert_eq!(screens[0], screens[1], "{some:?}");
                    typed.next_prompt("\x03");
                    drawn.next_prompt("\x03");
                }
            });
        }
    });
}

/// A window of any size, also none, as over a serial line, doesn't stop the shell.
#[test]
fn a_window_of_any_size() {
    let files = [("alpha", ""), ("alpine", ""), (".prsh_history", "$ echo\n")];
    let mut p = Pty::start("any_window", &files);
    let sizes = [
        (0, 0),
        (1, 1),
        (1, 80),
        (24, 1),
        (2, 3),
        (5, 12),
        (300, 500),
        (24, 80),
    ];
    for (rows, columns) in sizes {
        p.resize(rows, columns);
        // A line longer than the window, a block, the list of files, a search.
        for keys in [
            "echo é漢 a long line, over a few rows of a small window 'and\r",
            "a second line\x1b[A\x01\x1b[B\x17\x17",
            "' al\t",
            "\x1b[B",
            "\x1b",
            "\x12ec",
            "\x07",
        ] {
            p.send(keys);
            p.pause(20);
        }
        p.next_prompt("\x03");
        let file = format!("{rows}x{columns}");
        p.python(&format!("open('{file}', 'w').close()\r"));
        p.wait(&file, |p| p.home.join(&file).exists());
    }
}

#[test]
fn blocks_and_paste() {
    let mut p = Pty::start("blocks", &[]);
    // Indentation follows the block, one level more after `:`. An empty line runs it.
    p.python("for i in range(2):\rif i:\rprint('in' + 'ner', i)\r\r");
    p.expect("inner 1");
    // Backspace removes indentation to leave a nested block.
    p.python("for i in range(2):\rif i:\rpass\r\x7f\x7f\x7f\x7fprint('af' + 'ter', i)\r\r");
    p.expect("after 1");
    // An unclosed bracket continues the line.
    p.python("print(\r'a' + 'b',\r'c')\r");
    p.expect("ab c");
    // Also after a blank last line.
    p.python("print(\r\r'd' + 'e')\r");
    p.expect("de\n");
    // Enter on an empty line in the middle adds one line after it.
    p.python("'''d\r\re\x1b[A\rf\x1b[B'''\r");
    p.expect("'d\\n\\nf\\ne'\n");
    // A pasted block is inserted as typed text, without extra indentation, and runs on Enter.
    p.python("\x1b[200~for i in range(2):\n    if i:\n        print('pas' + 'ted', i)\nprint('d' + 'one')\x1b[201~");
    p.pause(200);
    p.send("\r");
    p.expect("pasted 1");
    p.expect("done");
    // Each line of a paste shows its value, as when typed one by one.
    p.python("\x1b[200~6 * 7\n'x' * 3\nNone\x1b[201~");
    p.pause(200);
    p.send("\r");
    p.expect("42\n'xxx'\n[tester@");
    // A syntax error stops the whole paste before it runs, and names its line.
    p.python("\x1b[200~print('fir' + 'st')\nx = = 1\x1b[201~");
    p.pause(200);
    p.send("\r");
    p.expect("File \"<stdin>\", line 2\n    x = = 1\n");
    p.line("print('after' + ' the error')");
    p.expect("after the error");
    assert!(!p.out.contains("\nfirst\n"), "{}", p.out);
    // A paste after the `$ ` is as in a script: a command, then lines of their own. A failure stops
    // the rest.
    p.send("\x1b[200~echo a''b\n$ echo c''d # note\nfor i in [7]: $ echo @i\n$false\n$ echo e''f\x1b[201~\r");
    p.expect("\nab\ncd\n7\nTraceback");
    p.expect("ShellError: false exited with status 1\n[tester@");
    assert!(!p.out.contains("\nef\n"), "{}", p.out);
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
    let script = "import os, sys, time\nx = 6 * 7\n$&(true)\n$(echo from script)\nprint('no new' + 'line', end='')\ntime.sleep(10)\n";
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
    p.line("os.waitpid(-1, os.WNOHANG)");
    p.expect("ChildProcessError");
    p.line("print(x, sys.argv)");
    p.expect("42 ['s.prsh', 'arg']\n");
    p.run("echo typed");
    p.expect("+ echo typed\ntyped\n");
    // Its exit code is the shell's.
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// What a completion file's command prints isn't shown: it would go over the line being typed.
#[test]
fn a_completion_file_that_prints() {
    let file = "def complete(words):\n    $ echo prin''ted\n    \
                $ sh -c 'echo prin\"\"ted >&2' 2>&1\n    return ['one']\n";
    let mut p = Pty::start("prints", &[(".config/prsh/completions/foo.prsh", file)]);
    p.send("foo \t");
    p.expect(":~] $ foo one ");
    assert!(!p.out.contains("printed"), "{}", p.out);
}

#[test]
fn program_completions() {
    let tool = r#"
open(__file__ + '.loads', 'a').write('x')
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
    let clear = "\x15\x0b$ ";
    // The command's completion file gets the words up to the cursor, unquoted. Its candidates
    // (any iterable) are filtered by the word typed, escaped, and followed by a space.
    p.send("tool my\t");
    p.expect(":~] $ tool my\\ branch ");
    words(&mut p, "['tool', 'my']");
    p.send("x\t");
    words(&mut p, "['tool', 'my branch', 'x']");
    p.send(&format!("{clear}tool \"my b\t"));
    words(&mut p, "['tool', 'my b']");
    p.expect(":~] $ tool my\\ branch ");
    // Sorted without duplicates: one candidate left, taken at once. No space after `=` or `:`.
    p.send(&format!("{clear}tool --v\t"));
    p.expect(":~] $ tool --verbose ");
    p.send("--l\t");
    p.expect("--verbose --level=");
    p.send("3");
    p.expect("--verbose --level=3");
    p.send(" srv\t");
    p.expect("--verbose --level=3 srv:");
    p.send("/tmp");
    p.expect("--verbose --level=3 srv:/tmp");
    // It is loaded only at the first Tab.
    let loads = home.join(".config/prsh/completions/tool.prsh.loads");
    assert_eq!(std::fs::read_to_string(loads).unwrap(), "x");
    // The list shows them as they are.
    p.send(&format!("{clear}tool \t"));
    p.expect("my branch");
    // It can run commands, which leave the terminal as it is: the keys that follow still work.
    p.send(&format!("{clear}tool run j\t"));
    p.expect(":~] $ tool run job-");
    p.send("b\t");
    p.expect(":~] $ tool run job-b ");
    // Words as written, without redirections. A redirection's file is completed as a file.
    p.send(&format!("{clear}tool > stu\t"));
    p.expect(":~] $ tool > stuff.txt ");
    p.send("--v\t");
    p.expect(":~] $ tool > stuff.txt --verbose ");
    words(&mut p, "['tool', '--v']");
    p.send(&format!("{clear}tool 'a b' @x $(echo c) d\\ e 2>&1 f\t"));
    words(&mut p, "['tool', 'a b', '@x', '$(echo c)', 'd e', 'f']");
    // Looked up in ~/.config first, then in each absolute folder of XDG_DATA_DIRS.
    p.send(&format!("{clear}other s\t"));
    p.expect(":~] $ other shared-one ");
    p.send(&format!("{clear}tool FR\t"));
    p.send(&format!("{clear}evil E\t"));
    p.pause(300);
    // An error shows its traceback once, above the line, and files are completed instead.
    p.send(&format!("{clear}broken stu\t"));
    p.expect("ValueError: broken");
    p.expect(":~] $ broken stuff.txt ");
    p.send(&format!("{clear}broken stu\t"));
    p.expect(":~] $ broken stuff.txt ");
    p.send(&format!("{clear}nofunc \t"));
    p.expect("nofunc.prsh defines no complete(words)");
    // Its commands read nothing from the terminal and print no errors on it.
    p.send(&format!("{clear}quiet \t"));
    p.expect(":~] $ quiet stdin-was-empty ");
    // Ctrl-C stops a command or a loop that takes too long, without a traceback, and isn't left
    // pending for the next command.
    // Ctrl-\ stays a key: it doesn't kill its command (Ctrl-Z: `ctrl_z_in_a_completion`).
    for slow in ["slow", "spin", "slowload"] {
        p.send(&format!("{clear}{slow} \t"));
        p.pause(300);
        p.send("\x1c");
        p.pause(300);
        p.send("\x03");
        // No menu is left open, for which the next key would run the file again.
        p.send("X");
        p.expect(&format!(":~] $ {slow} X"));
    }
    p.line("print('after' + ' ctrl-c')");
    p.expect("after ctrl-c");
    // Stopped while it loaded, the file is loaded again at the next Tab.
    p.send(&format!("{clear}slowload \t"));
    p.expect(":~] $ slowload loaded ");
    // A file completing itself through prsh_complete ends in a RecursionError, shown once. Tab
    // then completes files.
    p.send(&format!("{clear}loop stu\t"));
    p.expect(":~] $ loop stuff.txt ");
    p.send(&format!("{clear}noisy \t"));
    p.expect("exited with status 3");
    // prsh_complete completes a command line of its own, as Tab would.
    p.send(&format!("{clear}sudo tool my\t"));
    p.expect(":~] $ sudo tool my\\ branch ");
    p.send(&format!("{clear}sudo prshtestt\t"));
    p.expect(":~] $ sudo prshtesttool ");
    p.send(&format!("{clear}any prshtestt\t"));
    p.expect(":~] $ any prshtesttool ");
    p.send(&format!("{clear}sudo ./bi\t"));
    p.expect(":~] $ sudo ./bin/");
    p.send(&format!("{clear}any $(prshtestt\t"));
    p.expect(":~] $ any $(prshtesttool ");
    // XDG_CONFIG_HOME takes the place of ~/.config.
    p.line("${XDG_CONFIG_HOME} = ${HOME} + '/conf'");
    p.send("moved \t");
    p.expect(":~] $ moved from-conf ");
    // prsh's own commands: cd takes folders, fg and bg job numbers, prsh its options.
    p.send(&format!("{clear}cd a\t"));
    p.expect(":~] $ cd adir/");
    p.line("$& sleep 30");
    p.expect("[1] ");
    p.send("fg \t");
    p.expect(":~] $ fg 1 ");
    p.send(&format!("{clear}prsh --\t"));
    p.expect("--check");
    p.expect("--help");
    p.expect("--norc");
    p.expect("--translate");
    p.expect("--version");
    p.send("no\t");
    p.expect(":~] $ prsh --norc ");
    p.send("stu\t");
    p.expect("$ prsh --norc stuff.txt ");
    // prsh_complete only exists in completion files.
    p.line("prsh_complete");
    p.expect("NameError: name 'prsh_complete' is not defined");
    let out = strip_escapes(&p.raw);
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
    p.expect("There are jobs left"); // the `sleep 30`
    p.send("\x04");
    p.exit_code();

    // --norc: no completion file, prsh's own commands still.
    let mut p = Pty::spawn("no_completions", &files, &["--norc"]);
    p.ready();
    p.send("tool st\t");
    p.expect(":~] $ tool stuff.txt ");
    p.send(&format!("{clear}cd a\t"));
    p.expect(":~] $ cd adir/");
    p.send("\x15\x0b");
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
        // git: what a command can do, its options, also after an alias, but one that starts with `!`
        // would run.
        (
            "git",
            "git",
            r#"all="$*"
case "${all#-c core.quotePath=false }" in
  "config alias.am") echo 'commit --amend' ;;
  "config alias.wip") echo '!git add -A' ;;
  --list-cmds=parseopt) echo 'commit stash' ;;
  "commit --git-completion-helper") echo '--message= --patch --' ;;
  "stash --git-completion-helper") echo 'apply pop --pathspec-from-file= --' ;;
  wip*) touch ran ;;
esac"#,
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
        ("$(git wip --pa", "$(git wip --pa"),
        ("$(git wip stu", "$(git wip stuff.txt "),
        ("$(git am --pa", "$(git am --patch "),
        ("$(git stash p", "$(git stash pop "),
    ] {
        p.python(&format!("{typed}\t"));
        p.expect(&format!(":~] {completed}"));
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
    p.run(env!("CARGO_BIN_EXE_prsh"));
    p.expect(":~] $ ");
    p.send("slow \t");
    p.pause(300);
    p.send("\x1a");
    p.pause(300);
    p.send("\x03X");
    p.expect("$ slow X");
    // No command was left stopped or unfinished.
    p.line("__import__('os').waitpid(-1, __import__('os').WUNTRACED | 1)");
    p.expect("ChildProcessError");
    p.run("exit");
    p.expect(":~] $ ");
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

/// `--norc`: prsh itself uses none of the user's files. What is typed works as ever.
#[test]
fn without_the_users_files() {
    let files = [
        (".prshrc", "print('rc' + ' ran')"),
        (".prsh_history", "$ echo old\n"),
    ];
    let mut p = Pty::spawn("norc", &files, &["--norc"]);
    p.ready();
    p.send("\x1b[A"); // no older line
    p.run("echo new > file.txt");
    p.send("\x1b[A");
    p.expect(":~] $ echo new > file.txt");
    p.send("\x15");
    p.send("\x04");
    assert!(!p.out.contains("rc ran"), "{}", p.out);
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 0);
    for (file, text) in [("file.txt", "new\n"), (".prsh_history", "$ echo old\n")] {
        assert_eq!(std::fs::read_to_string(home.join(file)).unwrap(), text);
    }
}

/// With a relative HOME, no `.prshrc` and a history in memory only: never the current folder's.
#[test]
fn no_home() {
    let mut p = Pty::start(
        "no_home",
        &[("sub/.prshrc", "print('RAN' + ' FROM CWD')\n")],
    );
    p.run("cd sub");
    p.run(&format!("env HOME=. {}", env!("CARGO_BIN_EXE_prsh")));
    p.expect(":~] $ ");
    p.send("echo child' 'here\r");
    p.expect("child here");
    p.expect(":~] $ ");
    // Up recalls it.
    p.send("\x1b[A");
    p.expect(":~] $ echo child' 'here");
    p.send("\r");
    p.expect("child here");
    p.expect(":~] $ ");
    p.send("\x04");
    p.expect(":sub] $ ");
    p.line("print('outer' + ' back')");
    p.expect("outer back");
    let home = p.home.clone();
    assert!(!p.out.contains("RAN FROM CWD"), "{}", p.out);
    assert!(!home.join("sub/.prsh_history").exists());
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A `HOME` that goes through a link, as where `/home` is one, is `~` in the prompt too.
#[test]
fn a_home_behind_a_link() {
    let mut p = Pty::start("linked_home", &[("src/x", "")]);
    p.line("import os; os.symlink('.', 'link'); os.environ['HOME'] += '/link'");
    p.expect(":~] $ ");
    p.run("cd src");
    p.expect(":src] $ ");
    p.run("cd");
    p.expect(":~] $ ");
}

/// What the terminal is told: where each prompt starts, where a command's output starts and ends
/// (OSC 133), the current directory (OSC 7) and the title.
#[test]
fn terminal_marks() {
    let mut p = Pty::start("marks", &[("a b/x", "")]);
    p.run("cd 'a b'");
    p.run("echo mar' 'ked");
    p.expect("mar ked\n");
    p.expect(":a b] $ ");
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
            ("locked/.prsh_history", "$ echo old\n"),
        ],
    );
    std::fs::write(p.home.join("bad/.prsh_history"), b"'a'\n'\xff'\n").unwrap();
    std::fs::write(p.home.join("bad/.prshrc"), b"x = '\xff'\n").unwrap();
    let locked = p.home.join("locked/.prsh_history");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o400)).unwrap();
    for (home, old) in [("bad", None), ("locked", Some("$ echo old"))] {
        let bin = env!("CARGO_BIN_EXE_prsh");
        p.run(&format!("env HOME={}/{home} {bin}", p.home.display()));
        if home == "bad" {
            p.expect("/bad/.prshrc: stream did not contain valid UTF-8\n");
        }
        p.expect("the history isn't saved: ");
        p.expect("$ ");
        if let Some(old) = old {
            p.send("\x1b[A");
            p.expect(old);
            p.send("\r");
            p.expect("$ ");
        }
        p.send("echo new' 'one\r");
        p.expect("new one");
        p.expect("$ ");
        p.send("\x1b[A");
        p.expect("$ echo new' 'one");
        p.send("\x03");
        p.pause(200);
        p.send("\x04");
        p.pause(500); // the outer shell's prompt looks the same
    }
    assert_eq!(std::fs::read_to_string(&locked).unwrap(), "$ echo old\n");
    let mode = std::fs::metadata(&locked).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o400);
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A history file that a command deletes comes back with the next command, readable only by the user
/// again. Leaving doesn't bring it back.
#[test]
fn a_deleted_history_file() {
    let mut p = Pty::start("deleted_history", &[]);
    p.next_prompt("rm ~/.prsh_history\r");
    p.next_prompt("echo one\r");
    let file = p.home.join(".prsh_history");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "$ echo one\n");
    p.next_prompt("rm ~/.prsh_history\r");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
    assert!(!file.exists());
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
    p.run("true"); // another command keeps it
    p.run("stty echo");
    p.line(shown);
    p.expect("['echo']\n");
    p.run("stty -echo");
    p.run("sh -c 'stty echo; exit 3'");
    p.expect("exited with status 3");
    p.line(shown);
    p.expect("['-echo']\n");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// What is typed has the terminal's own color, and what is selected is reversed: reedline's own
/// colors for them are white, which can't be read on a white background.
#[test]
fn typed_text_has_no_color() {
    let mut p = Pty::start("typed_text", &[]);
    p.send("echo one\x1b[1;2D"); // Shift-Left selects a character
    p.wait("a selection", |p| p.raw.contains("\x1b[7;39me"));
    assert!(!p.raw.contains("\x1b[37m"), "{:?}", p.raw);
}

/// A change to LS_COLORS shows at the next Tab.
#[test]
fn ls_colors_changes() {
    let mut p = Pty::start("ls_colors", &[("d1/x", ""), ("d2/x", ""), ("d3", "")]);
    for color in ["35", "32"] {
        p.line(&format!("${{LS_COLORS}} = 'di=01;{color}'"));
        let mark = p.raw.len();
        p.send("ls d\t");
        p.expect("d2/"); // d1 is the selected one, with reedline's colors
        p.pause(200);
        assert!(
            p.raw[mark..].contains(&format!("\x1b[1;{color}md2/")),
            "{color}: {:?}",
            &p.raw[mark..]
        );
        // Without reedline's own: gray text, and the typed prefix underlined.
        assert!(!p.raw[mark..].contains("\x1b[90m") && !p.raw[mark..].contains("\x1b[4m"));
        p.send("\x15\x0b");
    }
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// A command goes on in an open quote or bracket, and after a `\` or a `|`.
#[test]
fn enter_in_a_command() {
    let mut p = Pty::start("enter", &[]);
    for (first, second, shown) in [
        ("'a", "b'", "[a\nb]"),
        ("\"a:", "b\"", "[a:\nb]"),
        ("a \\", "b", "[a][b]"),
        ("a |", "cat", "[a]"),
        ("@(40 +", "2)", "[42]"),
        ("$(echo a", "b)", "[a b]"),
        ("$(echo a >", "/dev/stderr)x", "a\n[x]"),
    ] {
        p.send(&format!("printf '[%s]' {first}\r"));
        p.send(&format!("{second}\r"));
        p.expect(shown);
        p.expect(":~] $ ");
    }
}

/// Enter drops the spaces at the end, but not what a `\` keeps: a space, as Tab types such a name,
/// or an empty line.
#[test]
fn a_space_kept_at_the_end() {
    let mut p = Pty::start("space_at_the_end", &[("name ", "")]);
    p.send("printf '[%s]' na\t");
    p.expect("name\\ ");
    p.send("\r");
    p.expect("[name ]");
    p.send("printf '[%s]' last \\\r\r");
    p.expect("[last]");
}

/// prsh types a `$ ` at the start of each line, as text: what follows is a command, and Python once
/// it is deleted.
#[test]
fn commands_and_python() {
    let files = [("pair_1", ""), ("pair_2", "")];
    let mut p = Pty::start("commands_and_python", &files);
    p.send("echo hi\r");
    p.expect(":~] $ echo hi\nhi\n");
    // Without it, by two Backspaces or a Ctrl-U: Python. Typed again: a command.
    p.send("\x7f\x7f6 * 7\r");
    p.expect(":~] 6 * 7\n42\n");
    p.send("\x15name = 'py'; name\r");
    p.expect(":~] name = 'py'; name\n'py'\n");
    p.send("ls\x15$ echo back\r");
    p.expect(":~] $ echo back\nback\n");
    // One Backspace, for brackets or a sign.
    p.send("\x7f(echo a b).split()\r");
    p.expect(":~] $(echo a b).split()\n['a', 'b']\n");
    p.send("\x7f? false\r");
    p.expect(":~] $? false\nFalse\n");
    p.send("\x7f! sh -c 'echo no >&2; exit 3'\r");
    p.expect("\nResult(out='', err='no', code=3)\n");
    p.send("\x7f* ls -d pai\t");
    p.expect("pair_2");
    p.send("*\r");
    p.expect(":~] $* ls -d pair_*\n['pair_1', 'pair_2']\n");
    p.send("\x7f& sleep 0\r");
    p.expect(":~] $& sleep 0\n[1] ");
    // A command has Python's values and the environment's.
    p.send("echo @(6 * 7) ${USER} $(echo in) @name\r");
    p.expect("42 tester in py\n");
    // One pasted with its own `$ `, or a sign, is that one. `$(...)` gives the name of a command.
    p.send("$ echo own\r");
    p.expect(":~] $ echo own\nown\n");
    p.send("\x1b[200~$ echo o''ne\n$ echo t''wo\x1b[201~\r");
    p.expect(":~] $ echo o''ne\n$ echo t''wo\none\ntwo\n");
    p.send("$?(false)\r");
    p.expect(":~] $?(false)\nFalse\n");
    p.send("$(echo echo) x\r");
    p.expect(":~] $ $(echo echo) x\nx\n");
    // An error shows the line as it is on the screen.
    p.send("echo )\r");
    p.expect("    $ echo )\n");
    p.expect("SyntaxError: unexpected bracket");
    // Nothing after the `$ `, or nothing at all, does nothing. Ctrl-D there leaves, and elsewhere
    // deletes.
    p.expect(":~] $ ");
    for nothing in ["\r", "  \r", "\x15\r", "\x15  \r", "\x7f\r"] {
        p.send(nothing);
        p.expect("\n[tester@");
        p.expect(":~] $ ");
    }
    p.send("Xecho e''nd");
    p.send("\x01");
    p.send("\x04");
    p.send("\r");
    p.expect(":~] $ echo e''nd\nend\n");
    p.send("\x04");
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 0);
    // The history has each line as it was run.
    assert_eq!(
        std::fs::read_to_string(home.join(".prsh_history")).unwrap(),
        "$ echo hi\n6 * 7\nname = 'py'; name\n$ echo back\n$(echo a b).split()\n$? false\n\
         $! sh -c 'echo no >&2; exit 3'\n$* ls -d pair_*\n$& sleep 0\n\
         $ echo @(6 * 7) ${USER} $(echo in) @name\n$ echo own\n$ echo o''ne<\\n>$ echo t''wo\n\
         $?(false)\n$ $(echo echo) x\n$ echo )\n$ echo e''nd\n"
    );
}

/// Nothing after the `$ ` that prsh typed, or only a comment, runs nothing: at the top of a pasted
/// example, and for a command kept for later. Up then gives that one back, with its `$ `.
#[test]
fn a_comment_after_the_dollar() {
    let mut p = Pty::start("comment", &[]);
    p.send("\x1b[200~# Install\n$ echo do''ne\x1b[201~\r");
    p.expect("\ndone\n");
    p.send("\x1b[200~\n$ echo be''low\x1b[201~\r");
    p.expect("\nbelow\n");
    p.run("#echo la''ter");
    p.expect(":~] $ ");
    p.send("\x1b[A\x01\x1b[3~\r");
    p.expect("$ echo la''ter\nlater\n");
    assert!(!p.out.contains("Error"), "{}", p.out);
}

/// A line alone that starts with a space is Python's error at once: it is in no block.
#[test]
fn a_space_before_python() {
    let mut p = Pty::start("space_before", &[]);
    p.python(" x = 5\r");
    p.expect("IndentationError: unexpected indent\n");
}

/// A prompt written for Python's own REPL, or bash's, has marks around its colors, for readline:
/// they take no place.
#[test]
fn a_prompt_with_readline_marks() {
    let mut p = Pty::start("readline_marks", &[]);
    p.line("import sys; sys.ps1 = '\\1\\x1b[34m\\2dir>\\1\\x1b[0m\\2 '");
    p.expect("dir> $ ");
    p.run("echo ty''ped");
    p.expect("typed\ndir> $ ");
}

#[test]
fn custom_prompt() {
    let mut p = Pty::start("prompt", &[("f0", ""), ("f1", "")]);
    // As in Python's REPL: `str(sys.ps1)` before each prompt, `sys.ps2` on continuation lines.
    p.line("import sys, itertools; n = itertools.count(1)");
    p.line("print(hasattr(sys, 'ps1'), hasattr(sys, 'ps2'))");
    p.expect("False False"); // not set until you set them
    p.line("sys.ps1 = type('P', (), {'__str__': lambda s: f'#{next(n)}> '})()");
    p.expect("#1> $ ");
    p.line("sys.ps2 = '... '");
    p.expect("#2> $ ");
    p.python("if True:\r");
    p.expect("... ");
    p.send("print('in' + 'side')\r\r");
    p.expect("inside");
    p.expect("#3> $ ");
    // A failing prompt prints its traceback, and the default is used.
    p.line("sys.ps1 = type('B', (), {'__str__': lambda s: 1 / 0})()");
    p.expect("ZeroDivisionError");
    p.expect(":~] $ ");
    // Ctrl-C while a slow prompt is computed: a fresh line, then the default prompt.
    p.line("import time; slow = [1]");
    p.line("sys.ps1 = type('S', (), {'__str__': lambda s: slow and slow.pop() and time.sleep(5) or 'quick> '})()");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n");
    p.expect(":~] $ ");
    p.line("pass");
    p.expect("quick> $ ");
    // It stays put when the completion menu opens.
    p.line("sys.ps1 = '»'");
    p.expect("»$ ");
    p.send("cat f\t");
    p.pause(300);
    p.expect("»$ cat f");
    p.send("\x1b");
    p.pause(100);
    // The name of a folder that isn't UTF-8, as Python gives it.
    p.line("sys.ps1 = 'caf\\udce9> '");
    p.expect("caf");
    p.expect("> $ ");
    assert!(p.raw.contains("caf\u{fffd}"), "{}", p.raw);
    p.line("del sys.ps1");
    p.expect(":~] $ ");
    p.line("exit()");
    assert_eq!(p.exit_code(), 0);
}

/// `$|(cmd)` at the prompt: it runs without the terminal, reads nothing, and never outlives its
/// loop, so nothing about it shows later.
#[test]
fn streams() {
    let mut p = Pty::start("streams", &[]);
    p.line("for l in $|(sh -c 'echo one; sleep 0.3; echo two'): print('got', l)");
    p.expect("got one\ngot two\n");
    // Its stdin is empty: it doesn't stop, waiting for the terminal.
    p.line("for l in $|(cat): print('got', l)");
    p.line("print('st' + 'din')");
    p.expect("stdin");
    // Leaving early ends it and waits for it: what it prints as it ends comes before the prompt.
    p.line(r#"for l in $|(sh -c 'trap "echo by""e >&2; exit" TERM; echo a; while :; do sleep 0.1; done'): break"#);
    p.expect("bye\n[tester@");
    // Ctrl-C ends it, and what it started, as Ctrl-C ends a command.
    p.line("for l in $|(sh -c 'sleep 30 & echo $!; wait'): pid = int(l)");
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
    p.line(r#"for l in $|(sh -c 'trap "" TERM; echo a; sleep 1'): break"#);
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
    p.line("print('left:', $?(fg), $?(fg x), repr($(jobs)))");
    p.expect("left: False False ''\n");
    p.pause(1200);
    p.run("jobs");
    p.line("print('no' + 'thing')");
    p.expect("nothing");
    for shown in ["Exception", "Traceback", "] done", "Terminated", "[1]"] {
        assert!(!p.out.contains(shown), "{shown}:\n{}", p.out);
    }
    // It has no terminal: one that asks there (as sudo asks for a password) fails, not waits.
    p.line("for l in $|(sh -c 'echo asking; read x < /dev/tty'): print('line', l)");
    p.expect("line asking");
    p.expect("exited with status");
    p.expect("[tester@");
    // A line that ends with `|` goes on.
    p.send("echo lines |\rtr l L\r");
    p.expect("Lines\n");
    p.expect("$ ");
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
    p.expect("[lesson 1/9] $ ");
    p.send("mkdir work\r");
    p.expect("Done.");
    p.expect("2. Python");
    p.expect("[lesson 2/9] $ ");
    // A wrong answer leaves the lesson as it is.
    p.line("system = 'x'");
    p.expect("[lesson 2/9] $ ");
    p.pause(100);
    assert!(!p.out.contains("3. Python"), "{}", p.out);
    for (answer, next) in [
        ("\x15system = $ uname -s", "3. Python values in commands"),
        ("touch @name", "4. Lists"),
        ("touch @colors", "5. Pipes and redirections"),
        ("grep an fruits.txt > an.txt", "6. Failures"),
        (
            "\x15found = $? grep -q kiwi fruits.txt",
            "7. Environment variables",
        ),
        ("\x15${GREETING} = 'hi'", "8. Background jobs"),
        ("\x15job = $& sleep 2", "[lesson 8/9] $ "),
        ("\x15job.wait()", "9. Lines as they come"),
        (
            "\x15for first in $|(sh -c 'echo ready; sleep 30'): break",
            "That's the tutor.",
        ),
    ] {
        p.send(&format!("{answer}\r"));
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
    p.send("7; print(x)\r");
    p.expect("42\n");
}

/// A command of another thread leaves the terminal to the line editor. Ctrl-C ends it, and Ctrl-Z
/// does nothing to it, as nothing could resume it. Checked in a prsh started from prsh, where the
/// kernel doesn't drop Ctrl-Z.
#[test]
fn a_command_in_a_thread() {
    let mut p = Pty::start("thread_command", &[]);
    p.run(env!("CARGO_BIN_EXE_prsh"));
    p.ready();
    p.line("import threading");
    p.line(
        "def command(): $ sh -c 'echo sta''rts; until [ -e go ]; do sleep 0.1; done; echo do''ne'",
    );
    p.send("\r");
    p.line("threading.Timer(0.3, command).start()");
    p.expect("starts\n");
    p.line("print('mean' + 'while')");
    p.expect("meanwhile\n");
    std::fs::write(p.home.join("go"), "").unwrap();
    p.expect("done\n");
    // It has no input, as a stream, so it can't take what is typed.
    p.line("threading.Thread(target=lambda: print('read', repr($(cat)))).start()");
    p.expect("read ''\n");
    p.line("from concurrent.futures import ThreadPoolExecutor as Pool");
    p.line("def run(wait): return Pool(2).map(lambda n: $(sh -c @(f'sleep {wait}; echo o''k')), [1, 2])");
    p.send("\r");
    p.line("list(run(1))");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("['ok', 'ok']\n");
    p.line("list(Pool(2).map(lambda n: list($|(sh -c 'sleep 1; echo o''k')), [1, 2]))");
    p.pause(300);
    p.send_now("\x1a");
    p.expect("[['ok'], ['ok']]\n");
    p.line("list(run(30))");
    p.pause(300);
    p.send_now("\x03");
    p.line("print('stopp' + 'ed')");
    p.expect("stopped\n");
    p.line("exit()");
    p.expect(":~] $ "); // the outer prompt
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}

/// The errors of a completion file's commands are hidden, not those of another thread's meanwhile.
#[test]
fn a_command_in_a_thread_during_tab() {
    let rc = "import threading, time\ndef command():\n    time.sleep(0.6)\n    $ sh -c 'echo fr\"\"om it >&2'\n";
    let slow = "def complete(words): return $*(sh -c 'sleep 1.2; echo alpha')";
    let files = [
        (".prshrc", rc),
        (".config/prsh/completions/slow.prsh", slow),
    ];
    let mut p = Pty::start("thread_during_tab", &files);
    p.line("threading.Thread(target=command).start()");
    p.send("slow \t");
    p.expect("from it\n");
}

/// The terminal's answer to a program that ended without reading it, or to prsh itself when it comes
/// late (a slow connection), says nothing of the next prompts: they don't go over the output above.
#[test]
fn an_old_place_of_the_cursor() {
    let mut p = Pty::start("old_place", &[]);
    p.send("\x1b[9;1R");
    p.run("echo o''ne");
    p.expect("one\n");
    p.run("echo tw''o");
    p.expect("two\n");
    assert!(!p.raw.contains("\x1b[9;1H"), "{:?}", p.raw);
}

/// The same with answers that the line editor doesn't know: they don't stop it.
#[test]
#[ignore = "to fix: no key works until a `c` or a `u` (crossterm 0.29)"]
fn an_unknown_answer_of_the_terminal() {
    let mut p = Pty::start("unknown_answer", &[]);
    // Whether it can draw all at once, and whether it is dark.
    for answer in ["\x1b[?2026;2$y", "\x1b[?997;1n"] {
        p.send(answer);
        p.run("echo o''k");
        p.expect("ok\n");
    }
}

/// One Ctrl-C also stops the wait for a value whose command left a process behind, when it has ended
/// or ends of this Ctrl-C.
#[test]
fn ctrl_c_with_a_process_left_behind() {
    let mut p = Pty::start("left_behind", &[]);
    for command in ["sleep 4 & echo hi", "sleep 4 & exec sleep 4"] {
        p.line(&format!("x = $(sh -c '{command}')"));
        p.pause(500);
        let start = Instant::now();
        p.send_now("\x03");
        p.expect("[tester@");
        assert!(start.elapsed() < Duration::from_secs(2), "{command}");
    }
}

/// A traceback shows the lines typed at the prompt, as in Python's own: also an earlier lambda's, not
/// those of the last one.
#[test]
fn tracebacks_show_the_typed_lines() {
    let mut p = Pty::start("typed_lines", &[]);
    p.python("def f(x):\ry = x - 1\r$ test @y = 1\r\r");
    p.line("first = lambda: f(1)");
    p.line("second = lambda: f(2)");
    p.line("first()");
    p.expect("in <module>\n    first()\n");
    p.expect("in <lambda>\n    first = lambda: f(1)\n");
    p.expect("line 3, in f\n    $ test @y = 1\nShellError: test 0 = 1 exited");
}

/// Another thread can't take the terminal for a job: the line editor is reading.
#[test]
fn fg_in_a_thread() {
    let mut p = Pty::start("fg_in_a_thread", &[]);
    p.run("sleep 30");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sleep 30\n");
    p.line("import threading; threading.Thread(target=lambda: $(fg)).start()");
    p.expect("ShellError: fg: no job control");
    p.line("print('still ' + 'here')");
    p.expect("still here\n");
    p.run("fg");
    p.expect("sleep 30\n");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
}

/// Tab may run the user's code, an object's properties: Ctrl-C stops them, as in Python's own
/// prompt, and what their commands print doesn't go over the line.
#[test]
fn properties_during_tab() {
    let rc = "import time\nclass Repo:\n    \
              slow = property(lambda self: time.sleep(20))\n    \
              branch = property(lambda self: ($(echo ma'in'), $?(echo prin'ted'))[0])\n\
              repo = Repo()\n";
    let mut p = Pty::start("properties", &[(".prshrc", rc)]);
    p.python("repo.branch.upp\t()");
    p.expect(":~] repo.branch.upper()");
    assert!(!p.out.contains("printed"), "{}", p.out);
    p.python("repo.slow.\t");
    p.pause(300);
    p.send_now("\x03");
    p.line("print('go' + 'es on')");
    p.expect("goes on\n");
}

/// A command that ends with a `:` (`$ echo to @host:`) starts no block: the next line keeps its
/// indentation.
#[test]
fn a_command_that_ends_with_a_colon() {
    let mut p = Pty::start("colon", &[]);
    p.python("for h in ['one']:\r$ echo to @h:\r$ echo on @h\r\r");
    p.expect("to one:\non one\n");
}

/// Enter on an empty line adds a line after it when the rest can't run yet.
#[test]
fn an_empty_line_in_open_brackets() {
    let mut p = Pty::start("open_brackets", &[]);
    p.python("print([\r1,\r2,\x1b[A\r\r3,\x1b[B])\r");
    p.expect("\n[1, 3, 2]\n");
}

/// git's example gives files where git takes them: when no branch or tag starts like the word, and
/// after `--`. A name with an accent is written as it is.
#[test]
fn files_in_the_git_example() {
    let example = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/completions/git.prsh");
    let git = r#"#!/bin/sh
all="$*"
case "${all#-c core.quotePath=false }" in
  "for-each-ref "*) printf 'main\nstable\n' ;;
  "ls-files "*) [ "$1" = -c ] && echo é.txt ;;
esac
"#;
    let example = std::fs::read_to_string(example).unwrap();
    let files = [
        ("share/prsh/completions/git.prsh", example.as_str()),
        ("bin/git", git),
        ("stuff.txt", ""),
    ];
    let mut p = Pty::spawn("git_example", &files, &[]);
    let bin = p.home.join("bin/git");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.ready();
    for (typed, completed) in [
        ("diff sta", "diff stable "),
        ("diff stu", "diff stuff.txt "),
        ("checkout -- st", "checkout -- stuff.txt "),
        ("add é", "add é.txt "),
    ] {
        p.python(&format!("$(git {typed}\t"));
        p.expect(&format!(":~] $(git {completed}"));
        p.send("\x15\x0b");
    }
}

/// prsh's own keys close Tab's list first, then do their work.
#[test]
fn keys_while_a_list_is_open() {
    let mut p = Pty::start("open_list", &[("alpha1", ""), ("alpha2", "")]);
    p.run("echo one two");
    for (keys, output) in [
        ("\x1b.", "alphatwo"), // Alt-.
        ("\x01echo x ", "x echo alpha"),
        ("\x04", "alpha"),
    ] {
        p.send("echo alp\t");
        p.expect("alpha2");
        p.send(&format!("{keys}\r"));
        p.expect(&format!("\n{output}\n"));
    }
}

/// The terminal is asked to mark what is pasted, and nothing is said of a missing `.prshrc`.
#[test]
fn a_first_start() {
    let p = Pty::start("first_start", &[]);
    assert!(p.raw.contains("\x1b[?2004h"), "{}", p.raw);
    assert!(!p.out.contains("prsh: "), "{}", p.out);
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
        p.python(&format!("\x1b[200~{input}\x1b[201~"));
        p.send("\r");
        p.expect(output);
    }
}

/// A program may leave the terminal non-blocking, as one written with asyncio does with its input.
/// A long output is still written whole, and the shell goes on.
#[test]
fn a_terminal_left_non_blocking() {
    let mut p = Pty::start("non_blocking", &[]);
    p.run("python3 -c 'import os; os.set_blocking(0, False)'");
    p.line("print('x' * 100_000 + 'end')");
    p.expect("xend\n");
    p.line("print('still ' + 'here')");
    p.expect("still here\n");
}

/// What is typed while a command runs is taken as at the prompt, after its `$ `. Until the prompt
/// is back, the terminal makes each Enter a `\n`, which the line editor reads as Ctrl-J.
#[test]
fn typed_ahead() {
    let mut p = Pty::start("typed_ahead", &[]);
    p.run("sh -c 'echo run''ning; sleep 0.5'");
    p.expect("running\n");
    p.send_now("echo fir''st |\rcat\recho sec''ond\r");
    p.expect("\nfirst\n");
    p.expect("\nsecond\n");
}

/// Alt-. takes the last whole word of a line that isn't right, which may come from another version.
#[test]
fn alt_dot_and_unfinished_commands() {
    let history = "$(echo first; ls)\n$(echo second @(x)\n";
    let mut p = Pty::start("unfinished_commands", &[(".prsh_history", history)]);
    p.send("echo ");
    p.send("\x1b.");
    p.expect(":~] $ echo @(x)");
    p.send("\x1b.");
    p.expect(":~] $ echo first");
}

/// A line of a block that is an error so far doesn't end it: a later one may mend it.
#[test]
fn a_block_that_is_an_error_so_far() {
    let mut p = Pty::start("error_so_far", &[]);
    p.python("def outer():\rdef inner():\rnonlocal count\rreturn count + 1\r");
    p.send("\x7f\x7f\x7f\x7fcount = 41\rreturn inner()\r\r");
    p.pause(200); // on a busy machine, the keys after an Enter may wait for a later one
    p.line("outer()");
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
    p.python("\x1b[200~n = 6\nfor i in [1, 7]:\x1b[201~");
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
    p.run("sh start");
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
    p.run("sleep 30 | sleep 31");
    p.pause(300);
    p.send_now("\x1a");
    p.job(1, "stopped  sleep 30 | sleep 31");
    p.line("reader = $&(sh -c 'read x < /dev/tty')");
    p.pause(300);
    p.run("jobs");
    p.job(1, "stopped  sleep 30 | sleep 31\n");
    p.job(2, "stopped  sh -c 'read x < /dev/tty'\n");
    p.run("bg 1");
    p.expect("[1] sleep 30 | sleep 31\n");
    p.pause(100);
    p.line("reader.kill()");
    p.pause(300);
    p.send("jobs\r"); // the shell tells of the job then, or at the prompt just before
    p.expect("[2] was killed by signal 15");
    p.job(1, "running  sleep 30 | sleep 31\n");
    p.run("fg");
    p.pause(300);
    p.send_now("\x03");
    p.expect("^C\n[tester@");
}

/// `exit` leaves, as in bash, and Ctrl-D on an empty line, also without its `$ `.
#[test]
fn leaving() {
    let mut p = Pty::start("typing_exit", &[]);
    p.send("exit 5\r");
    assert_eq!(p.exit_code(), 5);
    let mut p = Pty::start("ctrl_d", &[]);
    p.send("\x15");
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
}
