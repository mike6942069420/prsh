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
}

impl Pty {
    /// Starts the shell in a fresh directory, which is also `HOME`, holding `files`.
    fn start(name: &str, files: &[(&str, &str)]) -> Pty {
        let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("interactive")
            .join(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        for (file, text) in files {
            std::fs::write(home.join(file), text).unwrap();
        }
        // Everything the child needs is prepared before fork.
        let bin = CString::new(env!("CARGO_BIN_EXE_prsh")).unwrap();
        let dir = CString::new(home.to_str().unwrap()).unwrap();
        let mut env: Vec<CString> = std::env::vars()
            .filter(|(k, _)| !["HOME", "USER", "TERM"].contains(&k.as_str()))
            .map(|(k, v)| CString::new(format!("{k}={v}")).unwrap())
            .collect();
        env.push(CString::new(format!("HOME={}", home.display())).unwrap());
        env.push(CString::new("USER=tester").unwrap());
        env.push(CString::new("TERM=xterm").unwrap());
        let mut envp: Vec<*const libc::c_char> = env.iter().map(|e| e.as_ptr()).collect();
        envp.push(std::ptr::null());
        let argv = [bin.as_ptr(), std::ptr::null()];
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
                libc::chdir(dir.as_ptr());
                libc::execve(bin.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
            }
        }
        let mut p = Pty {
            fd,
            pid,
            out: String::new(),
            seen: 0,
            home,
        };
        p.expect("[tester@"); // the prompt: [user@host:dir]@
        p.expect(":~]@ ");
        p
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
            // The line editor asks where the cursor is; answer like a terminal would.
            for _ in data.windows(4).filter(|w| w == b"\x1b[6n") {
                self.send("\x1b[1;1R");
            }
            self.out
                .push_str(&strip_escapes(&String::from_utf8_lossy(data)));
        }
    }

    /// Waits until `needle` appears in output not yet matched.
    #[track_caller]
    fn expect(&mut self, needle: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(i) = self.out[self.seen..].find(needle) {
                self.seen += i + needle.len();
                return;
            }
            assert!(
                Instant::now() < end,
                "timed out waiting for {needle:?}; output:\n{}",
                &self.out[self.seen..]
            );
            self.read_for(Duration::from_millis(50));
        }
    }

    fn send(&mut self, s: &str) {
        unsafe { libc::write(self.fd, s.as_ptr().cast(), s.len()) };
    }

    /// Types a line and waits until the shell has taken it.
    #[track_caller]
    fn line(&mut self, s: &str) {
        self.send(s);
        self.send("\r");
        self.expect(&format!("{s}\n"));
    }

    fn pause(&mut self, ms: u64) {
        self.read_for(Duration::from_millis(ms));
    }

    /// Waits (at most 10 s) for the shell to exit and returns its exit code.
    #[track_caller]
    fn exit_code(mut self) -> i32 {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let mut st = 0;
            if unsafe { libc::waitpid(self.pid, &mut st, libc::WNOHANG) } == self.pid {
                self.pid = 0;
                return libc::WEXITSTATUS(st);
            }
            assert!(
                Instant::now() < end,
                "shell did not exit; output:\n{}",
                &self.out[self.seen..]
            );
            self.read_for(Duration::from_millis(50));
        }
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
    p.expect("ShellError: 'sh -c exit 4' exited with status 4");
    p.line("print('still' + ' here')");
    p.expect("still here");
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
    p.send("\x03");
    p.expect("^C\n[tester@"); // no traceback: the prompt comes back
    p.line("print('after' + ' sleep')");
    p.expect("after sleep");
    // Ctrl-Z and Ctrl-\\ don't stop or kill the shell while it runs Python code.
    p.line("while True: pass");
    p.send("\r");
    p.pause(300);
    p.send("\x1a\x1c");
    p.pause(300);
    p.send("\x03");
    p.expect("^C\n[tester@"); // no traceback: the prompt comes back
    // Programs get the default signals, as in a script.
    p.line("$(grep -E '^Sig(Blk|Ign)' /proc/self/status)");
    p.expect("SigBlk:\t0000000000000000\nSigIgn:\t0000000000000000\n");
    p.line("$(sleep 1)");
    p.pause(300);
    p.send("\x1a");
    p.expect("[1] stopped  sleep 1");
    p.line("$jobs");
    p.expect("[1] sleep 1");
    p.line("$fg");
    p.line("print('back' + ' again')");
    p.expect("back again");
    p.line("$(sleep 0.2 &)");
    p.expect("[1] ");
    p.pause(500);
    p.line("");
    p.expect("[1] done  sleep 0.2 &");
    // A prsh whose output is captured isn't interactive: it reads a script from the terminal.
    p.line(&format!("x = $({})", env!("CARGO_BIN_EXE_prsh")));
    p.line("print(41 + 1)");
    p.send("\x04");
    p.line("print(repr(x))");
    p.expect("'42'");
    p.line(&format!("x = $({})", env!("CARGO_BIN_EXE_prsh")));
    p.send("\x03");
    p.expect("^C\n[tester@"); // Ctrl-C stops it too
    p.send("\x04");
    assert_eq!(p.exit_code(), 0);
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
    ];
    let mut p = Pty::start("completion", &files);
    std::fs::create_dir_all(p.home.join("my dir/sub")).unwrap();
    std::fs::write(p.home.join("my dir/a b.txt"), "content").unwrap();
    // Commands, then files; one candidate completes at once, followed by a space (as in bash).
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
    // Special characters are escaped; a directory ends with `/` and lists its entries.
    p.send("$(cat my\t");
    p.expect("my\\ dir/");
    p.send("\t");
    p.expect("sub/");
    // The open menu doesn't move the line.
    assert!(!p.out.contains(">|"), "{}", p.out);
    p.send("a\t)\r");
    p.expect("$(cat my\\ dir/a\\ b.txt )\ncontent");
    // Tab completes again rather than moving in the list; arrows move, Enter takes the choice.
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
    for keys in ["$(echo pa\t", "\x1b[C", "\r", "X"] {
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
    p.send("import time\r");
    p.send("time.sle\t(0)\r");
    p.expect("time.sleep(0)\n");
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
fn reverse_search() {
    let history = "print('fi' + 'rst')\n\
                   for i in [1, 2]:<\\n>    print('loop', i)\n\
                   print('al' + 'pha')\n\
                   print('be' + 'ta')\n\
                   print('al' + 'pha')\n\
                   print('ga' + 'mma')\n";
    let mut p = Pty::start("search", &[(".prsh_history", history)]);
    // Enter takes the match into the line; the next Enter runs it.
    p.send("\x12al");
    p.expect("(search: al) print('al' + 'pha')");
    p.send("\r\r");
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
    // A block comes back with its lines; like a typed block, an empty line runs it.
    p.send("\x12loop");
    p.expect("print('loop', i)");
    p.send("\r\r\r");
    p.expect("loop 2");
    // Lines run in this session are searched too.
    p.line("print('ne' + 'w')");
    p.send("\x12ne\r\r");
    p.expect("new\n");
    // Up and Down walk the history; Ctrl-C drops the line.
    p.send("\x1b[A\x1b[A\x1b[B");
    p.expect("print('ne' + 'w')");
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
    // Indentation follows the block, one level more after `:`; an empty line runs it.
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
fn ctrl_space_and_ctrl_x() {
    let mut p = Pty::start("ctrl_space", &[]);
    p.send("\x00");
    p.expect(":~]@ $(");
    p.send("echo @(6 * 7))\r");
    p.expect("42\n");
    // At the cursor, like any typed text.
    p.send("x = echo hi)\x01\x06\x06\x06\x06\x00");
    p.expect(":~]@ x = $(echo hi)");
    p.send("\r");
    p.send("x\r");
    p.expect("'hi'\n");
    // Ctrl-X closes the block at the end of the line and runs it.
    p.send("\x00echo ok\x01\x18");
    p.expect(":~]@ $(echo ok)\nok\n");
    p.send("\x04");
    let home = p.home.clone();
    assert_eq!(p.exit_code(), 0);
    let history = std::fs::read_to_string(home.join(".prsh_history")).unwrap();
    assert_eq!(history, "$(echo @(6 * 7))\nx = $(echo hi)\nx\n$(echo ok)\n");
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
    p.send("\x03");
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
    p.line("del sys.ps1");
    p.expect(":~]@ ");
    p.line("exit()");
    assert_eq!(p.exit_code(), 0);
}
