//! Runs the real binary on scripts and checks stdout, stderr and the exit code.

use std::ffi::OsStr;
use std::io::{PipeWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
struct Out {
    out: String,
    err: String,
    code: i32,
}

/// Runs a command to its end.
fn output(c: &mut Command) -> Out {
    let o = c.output().unwrap();
    Out {
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
        // like a shell's $?: 128 + the signal that killed it
        code: o
            .status
            .code()
            .unwrap_or_else(|| 128 + o.status.signal().unwrap()),
    }
}

/// A fresh directory (also used as HOME) for one test.
fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("scripts")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// prsh in `d`, which is also its HOME. Those that crash leave no core dump: systemd keeps them.
fn command(d: &Path, args: &[&str]) -> Command {
    unsafe { libc::setrlimit(libc::RLIMIT_CORE, [0u64; 2].as_ptr().cast()) };
    let mut c = Command::new(env!("CARGO_BIN_EXE_prsh"));
    c.args(args).current_dir(d).env("HOME", d).env_remove("FOO");
    c
}

fn run_in(d: &Path, args: &[&str], stdin: &str) -> Out {
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(stdin.as_bytes()).unwrap();
    drop(writer);
    output(command(d, args).stdin(reader))
}

/// Writes files, with their folders, in a fresh directory.
fn dir_with(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = dir(name);
    for (file, text) in files {
        let path = d.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    d
}

/// A pipe whose reader is gone, as in `prsh s.prsh | head` once `head` has ended.
fn closed_pipe() -> PipeWriter {
    std::io::pipe().unwrap().1
}

/// Runs `code` with `prsh -c` in a fresh directory.
fn prsh(name: &str, code: &str) -> Out {
    let d = dir(name);
    run_in(&d, &["-c", code], "")
}

/// Runs `code` and expects success with exactly this stdout.
#[track_caller]
fn ok(name: &str, code: &str, expected: &str) {
    let o = prsh(name, code);
    assert_eq!(
        (o.out.as_str(), o.code),
        (expected, 0),
        "stderr:\n{}",
        o.err
    );
}

/// Runs `code` and expects this exit code, with `needle` in stderr.
#[track_caller]
fn fails(name: &str, code: &str, exit: i32, needle: &str) {
    let o = prsh(name, code);
    assert_eq!(o.code, exit, "stdout:\n{}\nstderr:\n{}", o.out, o.err);
    assert!(
        o.err.contains(needle),
        "expected {needle:?} in stderr:\n{}",
        o.err
    );
}

/// A script without `$` does as with python3, however it is started: what it prints, its errors,
/// its exit code.
#[test]
fn scripts_match_python() {
    let scripts = [
        "'''Doc'''; import sys; print(__doc__, __name__, sys.argv, repr(sys.stdin.read()))",
        "import sys; print('out'); print('err', file=sys.stderr); sys.stdout.write('no newline')",
        "class M:\n    def __matmul__(self, o): return 'matmul'\ndef deco(f): return lambda: 'deco ' + f()\n\
         @deco\ndef f(): return '$(not a command)'  # $(neither)\n\
         print(f(), M() @ M(), f\"{'a':>{4}}|\", f'$w{4}', '${HOME}', '''$ls\n@x''')",
        "x = 3\nprint(f'\\{x}', rf'''\\{{x}}''', f'''{\nx # (it's\n}''')",
        "from __future__ import annotations\ndef f(x: undefined): pass\nprint(f.__annotations__)",
        "import os; print(os.path.isdir(os.path.dirname(os.path.abspath(__file__))), __file__)",
        "import sys; print(sys.orig_argv[1:])",
        "import pickle\nclass A: x = 1\nprint(pickle.loads(pickle.dumps(A())).x)",
        "print(input('? '))",
        "print('\\d', 1 is 1)\nasync def f(): pass\nf()\nimport warnings; warnings.warn('careful')",
        "x = 1\ny = = 2",
        "if True:\nprint(1)",
        "print((1, 2)",
        "x = 1 → 2",
        "import nosuch",
        "prnt('x')",
        "print('\\udcff')",
        "raise BrokenPipeError(32, 'mine')",
        "def f(x): return 1 / x\nprint('before')\nf(0)",
        "try: {}['a']\nexcept KeyError as e: raise RuntimeError('b') from e",
        "e = ExceptionGroup('g', [ValueError(1), OSError(2, 'no')]); e.add_note('a note'); raise e",
        "import inspect, threading\ndef f(): 1 / 0\nt = threading.Thread(target=f); t.start(); t.join()\n\
         print(inspect.getsource(f))",
        "import sys; sys.excepthook = lambda *a: sys.exit(5); 1 / 0",
        "import sys; sys.excepthook = None; 1 / 0",
        "import sys; sys.stdout.close()",
        "import sys; sys.stdout = None; print('x')",
        "import sys; sys.stderr = None; 1 / 0",
        "import os; print('x'); os.close(1)",
        "import os\nif os.fork(): os.wait()\nprint('both')",
        "import os, signal; signal.signal(10, print); os.kill(os.getpid(), 10); os.kill(os.getpid(), 15)",
        // Not SIGXFSZ, 25.
        "import signal; print([signal.getsignal(s) for s in range(1, 25)])",
        "class A:\n    def __del__(self): print('del')\na = A(); exit(4)",
        // It ends with its threads, except the daemon ones.
        "import atexit, threading, time; atexit.register(len)\n\
         threading.Thread(target=time.sleep, args=(60,), daemon=True).start()\n\
         threading.Timer(0.1, print, ['last']).start(); print('end')",
    ];
    let codes = [
        "", "None", "True", "-1", "256", "1000", "2.5", "''", "'bye'", "(1, 2)", "1, 2",
    ];
    let exits = codes.map(|code| format!("print('x'); raise SystemExit({code})"));
    let scripts = scripts.into_iter().chain(exits.iter().map(String::as_str));
    std::thread::scope(|s| {
        for (i, script) in scripts.enumerate() {
            s.spawn(move || {
                let d = dir_with(&format!("python/{i}"), &[("s.py", script)]);
                for args in [["s.py", "a"], ["-", "a"], ["-c", script]] {
                    let [ours, theirs] = [env!("CARGO_BIN_EXE_prsh"), "python3"].map(|program| {
                        let mut c = Command::new(program);
                        c.args(args).current_dir(&d).env("HOME", &d);
                        c.stdin(std::fs::File::open(d.join("s.py")).unwrap());
                        // prsh's tracebacks have no `^^^`: columns don't match in translated code.
                        output(c.env("PYTHONNODEBUGRANGES", "1"))
                    });
                    assert_eq!(ours, theirs, "{args:?}\n{script}");
                }
            });
        }
    });
}

#[test]
fn capture_and_statements() {
    ok(
        "capture",
        "x = $(printf 'a\\nb\\n\\n'); print(repr(x), x.splitlines())",
        "'a\\nb' ['a', 'b']\n",
    );
    ok(
        "statement",
        "$(echo a); $(echo b)\nif True: $(echo c)\n$echo",
        "a\nb\nc\n\n",
    );
    ok("in_list", "print([$(echo a), $pwd != ''])", "['a', True]\n");
    // A lambda's body is a value, not a statement: its output is returned.
    ok(
        "lambda",
        "f = lambda: $(echo hi)\nprint(repr(f()))",
        "'hi'\n",
    );
    ok("order", "print('1'); $(echo 2); print('3')", "1\n2\n3\n");
    // Python code may have closed its own output, or have none.
    ok(
        "no_stdout",
        "import sys\nsys.stdout.close()\n$(echo a)\nsys.stdout = None\n$(echo b)",
        "a\nb\n",
    );
    ok("builtin_capture", "print(repr($(cd .)))", "''\n");
    ok(
        "method_on_word",
        "print($pwd.startswith('/'), $(printf 'a\\nb').splitlines())",
        "True ['a', 'b']\n",
    );
}

#[test]
fn python_values_in_commands() {
    let code = r#"
from pathlib import Path
n, l, t, p = 3, ["a b", "c"], ("d",), Path("e/f")
$(printf '[%s]' @n @l @t @p @(n * 2) "x@(n)y" @(['only'][0]))
print()
cmd = ["printf", "<%s>", "z"]
$(@cmd)
none, star = [], "*"
${STARS} = "* *"
$(printf '[%s]' a @none @star ${STARS} b${STARS})
"#;
    // An empty list gives no argument. A value is never a glob, a variable's neither.
    ok(
        "values",
        code,
        "[3][a b][c][d][e/f][6][x3y][only]\n<z>[a][*][* *][b* *]",
    );
    fails("none", "x = None\n$(echo @x)", 1, "None can't be used");
    fails("no_command", "x = []\n$(@x)", 1, "empty command");
    // Anything a `for` loops over gives one argument per element, except text.
    let code = r#"
g = (n * 2 for n in range(3))
s, d, b, text = {"a b"}, {"k": 1, "l": 2}, b"by te", type("Text", (str,), {})("a b")
$(printf '[%s]' @g @s @d @(d.values()) @(range(2)) @b @text @(x for x in []))
"#;
    ok(
        "loops",
        code,
        "[0][2][4][a b][k][l][1][2][0][1][by te][a b]",
    );
    // As `for` decides: not an enum's member, though the enum itself is a list of them, nor an
    // object that has any attribute asked of it.
    let code = r#"
import enum
class Color(enum.Enum): red = 1; blue = 2
class Any:
    def __getattr__(self, name): return lambda *_: None
    def __str__(self): return "any"
$(printf '[%s]' @(Color.red) @(Color) @(Any()))
"#;
    ok("not_loops", code, "[Color.red][Color.red][Color.blue][any]");
}

#[test]
fn glued_list_is_an_error() {
    fails("glued", "x = [1]\n$(echo a@(x))", 1, "a list isn't text");
    let quoted = "x = [1]\n$(echo \"a@(x)\")";
    fails("glued_quoted", quoted, 1, "a list isn't text");
    fails("list_in_env", "${X} = ['a']", 1, "a list isn't text");
}

#[test]
fn no_word_splitting() {
    let d = dir_with("splitting", &[("my file", "content")]);
    let o = run_in(
        &d,
        &[
            "-c",
            "f = 'my file'\n$(cat @f)\n$(printf '[%s]' $(echo a b))",
        ],
        "",
    );
    assert_eq!((o.out.as_str(), o.code), ("content[a b]", 0), "{}", o.err);
}

#[test]
fn quoting() {
    ok(
        "quoting",
        r#"n = 1
$(printf '[%s]' 'lit @n ${HOME} $(x)' "dq @(n) it's @n me@n.com" a\ b "\$\@\"\\" "\x" @n)"#,
        r#"[lit @n ${HOME} $(x)][dq 1 it's 1 me@n.com][a b][$@"\][\x][1]"#,
    );
    // Bash's `...` and $'...' are errors, but text in quotes or after a `\`.
    ok(
        "quoted_signs",
        r#"$ printf '[%s]' "`a` $'b'" '`c`' \`d\$'e' "\`f\`""#,
        "[`a` $'b'][`c`][`d$e][`f`]",
    );
    ok("continuation", "$(printf '[%s]' a\\\n  b)", "[a][b]");
    ok(
        "equals",
        "$ echo == a = b ==\n$ env A=1 sh -c 'echo $A'",
        "== a = b ==\n1\n",
    );
    ok(
        "multiline",
        "$(printf '[%s]'\n   a # comment\n   b)\nprint()\nprint('line', __import__('inspect').currentframe().f_lineno)",
        "[a][b]\nline 5\n",
    );
}

/// After a `$` and a space, the rest of the line is a command, on its own or as a value.
#[test]
fn the_rest_of_the_line() {
    ok("line", "$ echo a | cat  # c\nif 1: $ echo b", "a\nb\n");
    ok("line_value", "x = $ echo a  # c\nprint([x])", "['a']\n");
    ok("line_status", "ok = $? test a = b\nprint(ok)", "False\n");
    ok("line_path", "$ /bin/sh -c 'echo a'", "a\n");
    fails(
        "line_no_space",
        "$/bin/ls",
        1,
        "expected a name, a ( or a space",
    );
    ok(
        "line_goes_on",
        "$ echo a |\n  cat\n$ echo 'b\nc' \\\n d",
        "a\nb\nc d\n",
    );
}

/// A name ends where names end, so what follows it needs no bracket. A file moved in a loop keeps
/// its name.
#[test]
fn names_end_where_names_end() {
    let d = dir_with("names", &[("a.md", "a"), ("b.md", "b"), ("old/x", "")]);
    let code = "for f in $*ls:\n    if f != 'old': $ mv @f old/@f.bak\n\
                $ ls old\nn = 5; $ echo --n=@n \"n is @n\"\nprint($pwd+'/x' == ${PWD}+'/x')";
    let o = run_in(&d, &["-c", code], "");
    assert_eq!(
        o.out, "a.md.bak\nb.md.bak\nx\n--n=5 n is 5\nTrue\n",
        "{}",
        o.err
    );
}

/// A character that isn't ASCII is a letter only if Python takes it in a name. Another one ends
/// the name before it, and the `@` after it isn't an address's. Python takes more than letters: an
/// accent of its own, the signs of other scripts.
#[test]
fn names_next_to_any_character() {
    let code = "x, é, e\u{301}2, नमस्ते, x·y = 'abcde'\n\
                $ echo \"“@x «@x n°@x ✅@x\" é@x\n\
                $ echo \"@x… @x€ @x° «\u{a0}@x\u{a0}» @x’s\" @x— a$echo…\n\
                $ echo @é @e\u{301}2 @नमस्ते @x·y";
    let expected = "“a «a n°a ✅a é@x\na… a€ a° «\u{a0}a\u{a0}» a’s a— a…\nb c d e\n";
    ok("any_character", code, expected);
}

/// Commands, values and `${NAME}` work anywhere in a word, quoted or not, but in `'...'`. The `@`
/// of an address is text. `~` and `#` are special only at its start.
#[test]
fn forms_inside_a_word() {
    let d = dir_with("inside", &[("a-1.txt", "one"), ("a-2.txt", "two")]);
    let code = r#"
${A}, n = "x y", 5
$(printf '[%s]' a${A} ${A}/${A} ${A}${A}.c a@(n)b @(n)@(n) --k=$(echo v w)! "<@(n)>"@(n)'@(n)' @n@(n))
print()
$(printf '[%s]' x$echo. "$echo-" a@n me@n.com ${A}@n x/@n.c "@n, me@n" '@n $A' a~ ~me ~@(n) ""~ ~"" a#b 5$ \${A} a@ a$ @ $ @5 HEAD@{1})
print()
print($(echo ~/@(n)) == ${HOME} + "/5")
# In a file name, a pattern, a list's items and over lines too.
$(echo three > a-@(n - 2).txt)
$(cat a-@(1).txt @("a")-[2-9].txt)
$(printf '[%s]' x@(
    n
)y)
print()
print("line", __import__("inspect").currentframe().f_lineno)
"#;
    let o = run_in(&d, &["-c", code], "");
    let expected = "[ax y][x y/x y][x yx y.c][a5b][55][--k=v w!][<5>5@(n)][55]\n\
                    [x.][-][a@n][me@n.com][x y@n][x/5.c][5, me@n][@n $A][a~][~me][~5][~][~][a#b][5$][${A}][a@][a$][@][$][@5][HEAD@{1}]\n\
                    True\nonetwothree\n[x5y]\nline 15\n";
    assert_eq!(o.out, expected, "{}", o.err);
    fails("inside_unset", "$(echo a${NOPE})", 1, "${NOPE} is not set");
    fails("inside_bad", "$(echo a${b-c})", 1, "expected ${NAME}");
}

#[test]
fn environment() {
    let code = r#"
print(repr(${FOO}))
${FOO} = 5
print(repr(${FOO}), $(sh -c 'echo $FOO'), $(printf %s ${FOO}))
${FOO} += "x"
print(${FOO})
${FOO} = None
print(${FOO})
${FOO} = "y"
${FOO} = None
print(${FOO}, ${0}, ${1}, ${2}, ${3})
"#;
    let d = dir("environment");
    let o = run_in(&d, &["-c", code, "a", "b"], "");
    assert_eq!(
        o.out, "None\n'5' 5 5\n5x\nNone\nNone -c a b None\n",
        "{}",
        o.err
    );
    fails(
        "unset_in_command",
        "$(echo ${NOPE_NOT_SET})",
        1,
        "${NOPE_NOT_SET} is not set",
    );
    fails("args_read_only", "${1} = 'x'", 1, "read-only");
    // The same conversions as in a command.
    ok(
        "env_bytes",
        "${X} = b'a\\xff'\nprint(ascii(${X}), $(printenv X) == ${X})",
        "'a\\udcff' True\n",
    );
    fails("no_del", "del ${HOME}", 1, "can't delete item");
}

#[test]
fn globs_and_tilde() {
    let files = [
        "b.txt",
        "a.txt",
        ".hidden.txt",
        "sub/c.txt",
        "sub/deep/d.txt",
    ];
    let d = dir_with("globs", &files.map(|f| (f, "")));
    let code = r#"
$(printf '[%s]' *.txt '*.txt' "*.txt" ?.txt [ab].txt **/*.txt)
print()
s = "sub"
$(printf '[%s]' @s/*.txt)
print()
print($(printf %s ~) == ${HOME}, $(printf %s ~/x) == ${HOME} + "/x", $(printf %s '~'))
"#;
    let o = run_in(&d, &["-c", code], "");
    assert_eq!(
        o.out,
        "[a.txt][b.txt][*.txt][*.txt][a.txt][b.txt][a.txt][b.txt][a.txt][b.txt][sub/c.txt][sub/deep/d.txt]\n[sub/c.txt]\nTrue True ~\n",
        "{}",
        o.err
    );
    fails("no_match", "$(ls *.nothing)", 1, "no match for *.nothing");
    // Without `HOME`, as in a systemd service, it is the user's folder, as in bash and Python.
    let o = output(command(&d, &["-c", "$ echo ~ ~/x\n$ cd\n$ pwd"]).env_remove("HOME"));
    let mut bash = Command::new("bash");
    bash.args(["-c", "echo ~ ~/x; cd ~; pwd -P"]);
    assert_eq!(o, output(bash.env_remove("HOME")));
    // As in bash, nothing in a folder that the user can't read.
    let code = "import os\nos.makedirs('d/private', 0)\n\
                try: $(echo d/**)\nfinally: os.chmod('d/private', 0o700)";
    ok("private_folder", code, "d/ d/private\n");
}

/// `./*` keeps its `./`: without it, a file named `-l` would be read as an option.
#[test]
fn globs_keep_dot_slash() {
    let files = ["-l", "a.txt", "sub/b.txt"];
    let d = dir_with("dot_slash", &files.map(|f| (f, "")));
    let code = "$(printf '[%s]' ./* ./*.txt ./sub/*)";
    let o = run_in(&d, &["-c", code], "");
    assert_eq!(
        o.out, "[./-l][./a.txt][./sub][./a.txt][./sub/b.txt]",
        "{}",
        o.err
    );
}

/// `**` doesn't go down through a symlink, which may lead out of the folder or back into it.
#[test]
fn double_star_stays_out_of_symlinks() {
    let files = ["tree/sub/in.log", "outside/deep/out.log"];
    let d = dir_with("double_star", &files.map(|f| (f, "")));
    symlink("../outside", d.join("tree/link")).unwrap();
    symlink(".", d.join("tree/loop")).unwrap();
    let o = run_in(&d, &["-c", "$(printf '[%s]' tree/**/*.log)"], "");
    assert_eq!(o.out, "[tree/sub/in.log]", "{}", o.err);
}

/// Other patterns give what bash gives, whatever the names: hidden, with spaces, starting
/// with `-`, not UTF-8, links.
#[test]
fn globs_match_as_in_bash() {
    use std::os::unix::ffi::OsStrExt;
    let d = dir("globs_bash");
    for f in [
        &b"a.txt"[..],
        b"ab.txt",
        b"b c.txt",
        b"-n",
        b"[x]",
        b"\\y",
        b"\xc3\xa9.txt",
        b"caf\xe9.txt",
        b"empty/.x",
        b".hidden/in.txt",
        b"sub/.dot",
        b"sub/deep/d.txt",
        b"sub-b/e.txt",
    ] {
        let f = d.join(std::ffi::OsStr::from_bytes(f));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "").unwrap();
    }
    symlink("sub", d.join("link")).unwrap();
    symlink("nowhere", d.join("broken")).unwrap();
    let here = d.to_str().unwrap();
    for pattern in [
        "*",
        "*/",
        "./*",
        "./*/",
        ".*",
        ".*/",
        ".h*/*",
        "*/*",
        "*/*/",
        "*/.*",
        "*/.dot",
        "s*/deep",
        "*/deep/",
        "../globs_bash/*.txt",
        "sub//*",
        "sub/../*.txt",
        "./sub/./*",
        "link/*",
        "link/*/",
        "l*/*",
        "br*",
        "?.txt",
        "??.txt",
        "caf?.txt",
        "[!b]?.txt",
        "[é]*",
        "[ab]*",
        "[!ab]*",
        "[a-c]*.txt",
        "[[:alpha:]]*",
        "[]b]*",
        r#"[a"-"c]*"#,
        r#"["!"a]*"#,
        "*.t[xy]t",
        "'[x]'*",
        r"\[*",
        r"'\'*",
        r"\\*",
        "'b c'*",
        "**",
        "**/",
        "**/*",
        "**/*.txt",
        "./**/*.txt",
        "**/deep/*",
        "**/d*/",
        "**/**/d.txt",
        "s*/**/*.txt",
        "**/.*",
        "**/.",
        "**/..",
        "sub/**",
        "sub/**/",
        "./**",
        "empty/**",
        "link/**",
        "$/*b/",
        "//e*/",
        "$/**/*.txt",
        // A `[` that nothing closes, or only after a `/`, is text.
        "[",
        "a[b",
        ".[]",
        "[].txt",
        "a[/]b",
        r"a[b\]",
    ] {
        // `$` stands for this folder, as an absolute path.
        let pattern = pattern.replace('$', here);
        let script = format!("shopt -s globstar; printf '[%s]' {pattern}");
        let mut bash = Command::new("bash");
        bash.args(["-c", &script]).current_dir(&d);
        let ours = command(&d, &["-c", &format!("$(printf '[%s]' {pattern})")]);
        // bash reads names as UTF-8 only in such a locale, which a Nix build doesn't have.
        let [bash, ours] = [bash, ours].map(|mut c| output(c.env("LC_ALL", "C.UTF-8")));
        let words = |out: &str| {
            let mut words: Vec<String> = out.split_inclusive(']').map(String::from).collect();
            words.sort(); // bash sorts by the language's rules
            words
        };
        let err = &ours.err;
        assert_eq!(words(&ours.out), words(&bash.out), "{pattern}: {err}");
    }
}

/// Random commands do as in bash: the words they pass, the files they write, whether they succeed.
/// prsh may refuse one, never give it another meaning. `SEED=2 cargo test random` tries others.
#[test]
fn random_commands_match_bash() {
    let commands = [
        "printf '<%s>' ",
        "cat ",
        "sh -c 'echo out; echo err >&2; exit 3' ",
    ];
    // `_` is a space.
    let words = r#"a b 2 . - = ] { } é ! * * ? [ [ab] [!a] **/ dir/ '*' "?" '\' "\"" "\$\a" "~" '_#' ""
        \ \ ${A} $(printf_v2) _ _ _ _ _ _ _~ _~/ _a_#"#;
    let words: Vec<&str> = words.split_whitespace().collect();
    let ends = [
        "",
        "",
        " | sh -c cat ",
        " | sh -c 'cat; exit 4' ",
        " 2>&1 | sh -c cat ",
        " 2>&1",
        " > ",
        " > f ",
        " >> a",
        " 1> f",
        " 2> f",
        " 2>> ",
        " > f 2>&1 ",
        " < ",
        " < a",
        " <<< ",
    ];
    let names = [
        "a", "b", ".a", ".h/a", "dir/a", "dir/.b", "dir/b/c", "[a]", "*", "\\", "a b", "~", "ab",
        "v1", "é",
    ];
    let seed: u64 = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    let some_commands = |thread: u64| {
        let mut state = 16 * seed + thread;
        let mut random = |most: usize| {
            state = state.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(1);
            (state >> 33) as usize % (most + 1)
        };
        let mut some = |list: &[&str], most| -> String {
            (0..=random(most))
                .map(|_| list[random(list.len() - 1)])
                .collect()
        };
        for _ in 0..25 {
            let quote = some(&["", "'", "\""], 0);
            let (start, quoted) = (some(&commands, 0) + &some(&words, 3), some(&words, 2));
            let end = some(&ends, 0) + &some(&words, 3);
            let c = format!("{start}{quote}{quoted}{quote}{end}\n").replace('_', " ");
            let run = |shell: &str, args: &[&str]| {
                let d = dir_with(&format!("random/{thread}"), &names.map(|name| (name, name)));
                let mut shell = Command::new(shell);
                shell.args(args).current_dir(&d).env("HOME", &d);
                shell.env_remove("OLDPWD"); // bash's `~-`, which prsh doesn't have
                let o = output(shell.env("LC_ALL", "C.UTF-8").env("A", "v1"));
                let folders = ["", "dir", "dir/b"].map(|f| std::fs::read_dir(d.join(f)).unwrap());
                let files = folders.into_iter().flatten().map(|e| e.unwrap().path());
                let files = files.map(|f| (std::fs::read_to_string(&f).ok(), f));
                (o, files.collect::<std::collections::BTreeSet<_>>())
            };
            let (ours, our_files) = run(env!("CARGO_BIN_EXE_prsh"), &["-c", &format!("$({c})")]);
            let options = "-O globstar -O failglob -o pipefail +B -c".split(' ');
            let (theirs, their_files) = run("bash", &options.chain([&*c]).collect::<Vec<_>>());
            // `[]` is text, in bash too, unless it has to match (`failglob`).
            let unquoted = c.replace(['"', '\''], "");
            if ours.err.contains("SyntaxError") || unquoted.contains("[]") {
                continue;
            }
            if ours.code == 0 || ours.err.contains("exited with status") {
                let theirs = (&theirs.out, theirs.code == 0, their_files);
                assert_eq!((&ours.out, ours.code == 0, our_files), theirs, "{c}");
            } else {
                // What it can't expand or open ends the whole pipeline, where bash runs the rest.
                assert!(theirs.code != 0, "{c}{}", ours.err);
            }
        }
    };
    std::thread::scope(|s| {
        for thread in 0..16 {
            s.spawn(move || some_commands(thread));
        }
    });
}

/// `1>` is `>`. Other numbers are errors, not a word `3`. A digit that is a word of its own, or
/// ends one, stays text.
#[test]
fn numbers_in_redirections() {
    let code = "$(echo hey 1> f); $(echo ho 1>> f); $(echo 1 > g); $(echo a1> h); $(cat f g h)";
    ok("fd_1", code, "hey\nho\n1\na1\n");
    for (name, code) in [
        ("fd_3", "$(echo hey 3> f)"),
        ("fd_12", "$(echo hey 12> f)"),
        ("fd_0", "$(cat 0< /dev/null)"),
        ("fd_2_in", "$(cat 2< /dev/null)"),
    ] {
        fails(name, code, 1, "only 1> and 2> can have a number");
    }
    for code in [
        "$(echo hey 1>&2)",
        "$(echo hey 2>&2)",
        "$(echo hey 2>&1x)",
        "$(echo hey 2>&10)",
    ] {
        fails("fd_to_fd", code, 1, "(only 2>&1 is): use print(text, file=");
    }
}

#[test]
fn pipes_and_redirections() {
    let code = r#"
$(printf 'b\na\nc\n' | sort | head -2)
print($(yes | head -1))
$(echo one > f)
$(echo two >> f)
print(repr($(cat < f)))
$(sh -c 'echo err >&2' 2> e)
$(sh -c 'echo err2 >&2' 2>> e)
print(repr($(cat e)))
print(repr($(sh -c 'echo out; echo err >&2' 2>&1)))
print(repr($(sort <<< @("z\ny"))))
print($(cat <<< 2*3), $(cat <<< ~) == ${HOME})
big = "x" * 2_000_000
print(len($(cat <<< @big)))
name = "g"
$(echo via-slot > @name)
print($(cat g))
$(sh -c 'echo o; echo e >&2' 2>&1 > "a file")
print(repr($(cat "a file")))
print($(od -An -tx1 <<< @(b"\xff")).split())
$(sh -c 'echo to stdout >&2' 2>&1)
"#;
    ok(
        "pipes",
        code,
        "a\nb\ny\n'one\\ntwo'\n'err\\nerr2'\n'out\\nerr'\n'y\\nz'\n2*3 True\n2000000\nvia-slot\n'o\\ne'\n['ff', '0a']\nto stdout\n",
    );
    let two = "$(echo a > @(['x', 'y']))";
    fails(
        "two_files",
        two,
        1,
        "a redirection needs exactly one file name",
    );
}

/// A background command gets all of a long `<<<` text, also when it reads it once the script has
/// ended (`setsid -f`).
#[test]
fn a_long_text_for_a_background_command() {
    let code = "text = 'x' * 1_000_000\n$(setsid -f sh -c 'sleep 0.3; wc -c' <<< @text)";
    ok("here_string_background", code, "1000001\n");
}

/// A value too big for memory is an error, and ends the command that writes it.
#[test]
fn a_value_too_big_for_memory() {
    let code = "import resource\nresource.setrlimit(resource.RLIMIT_AS, (400 << 20, -1))\n\
                x = $(cat /dev/zero)";
    fails("big_value", code, 1, "MemoryError: out of memory");
}

/// `prsh s.prsh | head`, with `head` already gone: like bash, the command ends and the script goes
/// on.
#[test]
fn reader_that_stops_early_is_not_a_failure() {
    let code = "$(seq 100000)\nimport sys; print('after', file=sys.stderr)";
    let o = output(command(&dir("early_reader"), &["-c", code]).stdout(closed_pipe()));
    assert_eq!((o.err.as_str(), o.code), ("after\n", 0));
}

/// The script itself then ends at its next output, quietly, of SIGPIPE like any program: a print,
/// or the one that a command needs written before it.
#[test]
fn a_reader_gone_stops_the_script() {
    for code in [
        "for i in range(50):\n    print(i)\n    $(true)",
        "for i in range(10**6):\n    print(i)",
    ] {
        let o = output(command(&dir("reader_gone"), &["-c", code]).stdout(closed_pipe()));
        assert_eq!(
            (o.err.as_str(), o.code),
            ("", 128 + libc::SIGPIPE),
            "{code}"
        );
    }
    // Not for a pipe of the script's own.
    let code = "raise BrokenPipeError('mine')";
    fails("own_pipe", code, 1, "BrokenPipeError: mine\n");
}

/// What older versions of Python lack: up to 3.12 the function that gives the lines of `-c` to
/// tracebacks, and up to 3.13 the text of a print that failed, so that no later one fails.
#[test]
fn older_pythons() {
    let without = "import linecache\nvars(linecache).pop('_register_code', None)\n";
    let d = dir_with("older_python", &[("sitecustomize.py", without)]);
    let o = output(command(&d, &["-c", "print('ok')"]).env("PYTHONPATH", &d));
    assert_eq!((o.out.as_str(), o.err.as_str(), o.code), ("ok\n", "", 0));
    let forgotten = "raise BrokenPipeError(32, 'Broken pipe')";
    let o = output(command(&d, &["-c", forgotten]).stdout(closed_pipe()));
    assert_eq!((o.err.as_str(), o.code), ("", 128 + libc::SIGPIPE));
}

/// Ctrl-C, then a failure, at each system call that prsh makes for a script, as `strace` can do.
/// After a Ctrl-C it ends quietly, having done what came before. A failure changes nothing, or is
/// told.
#[test]
fn every_system_call() {
    let script = "
import module
x = $(printf 'a\\nb' | tr a-z A-Z)
$(echo @x > out)
$(cat < out)
$(sort <<< @x)
print($?(false), $(ls **/*.prsh))
print($!(sh -c 'echo c >&2; exit 3'), $*(printf 'a\\nb'))
job = $&(sleep 0.01)
job.wait()
for line in $|(printf '1\\n2\\n'): print(line)
$(cd /)
${FOO} = 'bar'
$(printenv FOO PWD)
";
    let files = [
        ("s.prsh", script),
        ("module.prsh", "$(echo module)"),
        ("a/b/c.prsh", ""),
        ("d/e.prsh", ""),
    ];
    let run = |folder: &str, change: &str| {
        let d = dir_with(&format!("system_calls/{folder}"), &files);
        let mut c = Command::new("timeout");
        c.args("20 strace -qqq -o trace -e".split(' '));
        c.args([change, env!("CARGO_BIN_EXE_prsh"), "s.prsh"]);
        let o = output(c.current_dir(&d).env("HOME", &d));
        (o, std::fs::read_to_string(d.join("trace")).unwrap())
    };
    let (normal, trace) = run("normal", "trace=all");
    assert_eq!((normal.code, normal.err.as_str()), (0, ""));
    let calls: Vec<&str> = trace.lines().collect();
    let start = calls
        .iter()
        .position(|l| l.contains("\"s.prsh\", O_RDONLY"))
        .unwrap();
    let some_calls = |thread: usize| {
        for (i, call) in calls.iter().enumerate().skip(thread).step_by(16) {
            let Some((name, _)) = call.split_once('(') else {
                continue;
            };
            // Which one it is of those with this name.
            let nth = calls[..=i]
                .iter()
                .filter(|l| l.starts_with(&format!("{name}(")))
                .count();
            let inject = |what| {
                let change = format!("inject={name}:{what}:when={nth}");
                run(&thread.to_string(), &change)
            };

            let (o, trace) = inject("signal=INT");
            let quiet = o.code == 130 && o.err.is_empty() && normal.out.starts_with(&o.out);
            // But for the end, where prsh looks for what still runs.
            let after = trace.split("--- SIGINT").nth(1).unwrap_or_default();
            let end = |l: &&str| l.contains("wait4(-1") || l.contains("/proc/self/task");
            let after: String = after.lines().filter(|l| !end(l)).collect();
            // It came too late to stop anything: after the last command.
            let late = !after.contains("wait4(");
            assert!(quiet || late && o == normal, "Ctrl-C at {call}: {o:?}");
            // A pattern looks in no other folder.
            assert!(!after.contains("O_DIRECTORY"), "Ctrl-C at {call}: {after}");

            let error = match name {
                _ if i < start => continue,
                "openat" | "pipe2" | "memfd_create" | "fcntl" => "EMFILE",
                "read" | "write" | "ioctl" | "getdents64" => "EIO",
                "mmap" => "ENOMEM",
                "clone3" => "EAGAIN",
                "chdir" | "newfstatat" | "statx" => "EACCES",
                _ => continue,
            };
            let (o, _) = inject(&format!("error={error}"));
            let told = o.code != 0 && !o.err.is_empty() && !o.err.contains("panic");
            let same = o.code == 0 && o.out == normal.out;
            assert!(told || same, "{error} at {call}: {o:?}");
        }
    };
    std::thread::scope(|s| {
        for thread in 0..16 {
            s.spawn(move || some_calls(thread));
        }
    });
}

/// Ctrl-C as a stream's output ends, when its command has already ended: it comes before the
/// command's failure.
#[test]
fn ctrl_c_as_a_stream_ends() {
    let d = dir_with("ctrl_c_as_a_stream_ends", &[]);
    let run = |change: &str| {
        let mut c = Command::new("strace");
        c.args(["-qqq", "-o", "trace", "-e", change]);
        c.args([env!("CARGO_BIN_EXE_prsh"), "-c"]);
        c.arg("import time\nfor line in $|(sh -c 'echo a; exit 3'): time.sleep(0.2)");
        output(c.current_dir(&d).env("HOME", &d))
    };
    assert_eq!(run("trace=read").code, 3);
    let trace = std::fs::read_to_string(d.join("trace")).unwrap();
    let mut reads = trace.lines().filter(|l| l.starts_with("read("));
    let line = reads.position(|l| l.contains(r#""a\n""#)).unwrap();
    let end = line + 2; // the read after it, counted from 1
    let o = run(&format!("inject=read:signal=INT:when={end}"));
    assert_eq!((o.code, o.err.as_str()), (130, ""));
}

/// Python's other threads go on while a pattern reads a slow folder.
#[test]
fn a_slow_folder_stops_no_other_thread() {
    let code = "
import threading, time
start, times = time.time(), []
threading.Timer(0.1, lambda: times.append(time.time() - start)).start()
$(echo slow/*)
print(times[0] < 0.9)
";
    let d = dir_with("slow_folder", &[("slow/file", "")]);
    let mut c = Command::new("strace");
    c.args("-qqq -o trace -P slow/ -e inject=openat:delay_enter=1s".split(' '));
    c.args([env!("CARGO_BIN_EXE_prsh"), "-c", code]);
    let o = output(c.current_dir(&d).env("HOME", &d));
    assert_eq!(o.out, "slow/file\nTrue\n", "{}", o.err);
}

/// A Ctrl-C just before a command starts, so that only prsh gets it, ends the command too.
#[test]
fn ctrl_c_before_a_command() {
    // Sent from C, for Python not to raise at once, when prsh flushes `sys.stdout`.
    let code = "
import ctypes, functools, os, sys, types
ctrl_c = functools.partial(ctypes.CDLL(None).kill, os.getpid(), 2)
sys.stdout = types.SimpleNamespace(flush=ctrl_c)
$(sh -c 'sleep 1; echo too late >&2')
";
    let o = prsh("ctrl_c_before", code);
    assert!(o.code == 130 && !o.err.contains("too late"), "{}", o.err);
}

/// Ctrl-C stops the script while its output waits for a slow reader (`prsh s.prsh | less`).
#[test]
fn ctrl_c_with_a_slow_reader() {
    let code = "
import os, signal, sys, threading
threading.Timer(0.5, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    print('x' * 100_000)  # more than a pipe holds
    $(true)
except KeyboardInterrupt:
    print('stopped', file=sys.stderr, flush=True)
# So does the script's own handler of another signal.
signal.signal(signal.SIGTERM, lambda *_: sys.exit(3))
threading.Timer(0.2, os.kill, (os.getpid(), signal.SIGTERM)).start()
try:
    $(true)
except SystemExit as e:
    print('exit', e.code, file=sys.stderr, flush=True)
os._exit(0)  # nothing reads what is left
";
    let (_reader, writer) = std::io::pipe().unwrap();
    let o = output(command(&dir("slow_reader"), &["-c", code]).stdout(writer));
    assert_eq!(o.err, "stopped\nexit 3\n");
}

/// Messages that nobody reads (`prsh -x s.prsh 2>&1 | head`) change nothing else.
#[test]
fn a_reader_of_messages_gone() {
    let d = dir("messages_gone");
    for (args, out, code) in [
        (&["-x", "-c", "$(true)\nprint('end')"][..], "end\n", 0),
        (&["-c", "exit('bye')"], "", 120), // as with python3
        (&["--check", "missing.prsh"], "", 2),
        (&["-y"], "", 2),
    ] {
        let o = output(command(&d, args).stderr(closed_pipe()));
        assert_eq!((o.out.as_str(), o.code), (out, code), "{args:?}");
    }
}

/// Ctrl-C stops the wait for the other end of a named pipe, which opening it is.
#[test]
fn ctrl_c_while_a_named_pipe_opens() {
    let code = "
import os, signal, threading, time
os.mkfifo('p')
other = $&(sh -c 'sleep 5; echo > p' > /dev/null 2>&1)  # so that this test ends if it fails
threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()
start = time.time()
try:
    $(cat < p)
except KeyboardInterrupt:
    print('stopped', time.time() - start < 4)
other.kill()
";
    ok("named_pipe", code, "stopped True\n");
}

#[test]
fn commands_get_default_signals() {
    // Nothing the shell or Python does with signals leaks into the programs it starts.
    let code = "$(grep -E '^Sig(Blk|Ign)' /proc/self/status)";
    ok(
        "signals",
        code,
        "SigBlk:\t0000000000000000\nSigIgn:\t0000000000000000\n",
    );
}

/// With SIGCHLD ignored, the kernel drops exit statuses: a failure would look like success.
#[test]
fn an_ignored_sigchld_is_not_inherited() {
    let code = "$(grep -E '^SigIgn' /proc/self/status)\n$(false)";
    let mut c = command(&dir("sigchld"), &["-c", code]);
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        });
    }
    let o = output(&mut c);
    let ignored = "SigIgn:\t0000000000000000\n";
    assert_eq!((o.out.as_str(), o.code), (ignored, 1), "{}", o.err);
}

/// The error of a long command is cut, on a character: `é` is two bytes.
#[test]
fn long_failed_commands() {
    let a = "a".repeat(109);
    fails(
        "long",
        &format!("$(false {a}{})", "é".repeat(10)),
        1,
        &format!("ShellError: false '{a}... exited with status 1"),
    );
}

/// Ctrl-C stops the script, also when the command handles it and ends well, as `less +F` does, and
/// when the script has a handler of its own, which runs too. A script that ignores it goes on, and
/// so do its commands.
#[test]
fn ctrl_c_during_a_command() {
    let handler = |handler| format!("import signal\nsignal.signal(signal.SIGINT, {handler})\n");
    let killed = "$ sh -c 'kill -INT 0; sleep 5'"; // with prsh, as from the terminal
    let asyncio = "
import asyncio
async def main():
    try:
        KILLED
    finally:
        print('cleaned')
asyncio.run(main())";
    for (code, out, exit) in [
        (
            "$ sh -c 'trap \"exit 0\" INT; kill -INT 0; sleep 5'".into(),
            "",
            130,
        ),
        // As `pytest`, or `docker compose up`, which then fail.
        (
            "$ sh -c 'trap \"exit 2\" INT; kill -INT 0; sleep 5'".into(),
            "",
            130,
        ),
        // As `systemctl stop`: what the script's handler raises comes before the command's failure.
        (
            "import signal\nsignal.signal(signal.SIGTERM, lambda *_: exit(5))\n\
             $ sh -c 'kill 0; sleep 5'"
                .into(),
            "",
            5,
        ),
        (
            handler("lambda *_: print('handler')") + killed,
            "handler\n",
            130,
        ),
        (
            handler("signal.SIG_IGN") + "$ sh -c 'kill -INT 0; echo on'",
            "on\nafter\n",
            0,
        ),
        (asyncio.replace("KILLED", killed), "cleaned\n", 130),
    ] {
        let code = code + "\nprint('after')";
        let mut c = command(&dir("ctrl_c_during"), &["-c", &code]);
        let o = output(c.process_group(0));
        let expected = (out, "", exit);
        assert_eq!((&*o.out, &*o.err, o.code), expected, "{code}");
    }
}

/// A script's own handler of a signal runs once the command has ended, as bash's `trap`, but at
/// once in a job's `wait()` and in a loop over a stream. An error that it raises stops them.
#[test]
fn a_handler_waits_for_the_command() {
    let code = "\
import signal, time
def ring(*_): raise TimeoutError
signal.signal(signal.SIGALRM, ring)
def waits(run):
    start = time.monotonic()
    signal.setitimer(signal.ITIMER_REAL, 0.1)
    try: run()
    except TimeoutError: return time.monotonic() - start > 0.8
print(waits(lambda: $(sleep 1)), waits(lambda: $?(sleep 1)))
print(waits(lambda: $&(sleep 1).wait()), waits(lambda: list($|(sleep 1))))
";
    ok("handler", code, "True True\nFalse False\n");
}

/// A script's background commands are collected once they end: none stays a zombie.
#[test]
fn background_commands_are_collected() {
    let code = r#"
import os, time
for _ in range(3):
    $&(true)
time.sleep(0.5)
$(true)
zombies = 0
for p in os.listdir("/proc"):
    try:
        state, ppid = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[:2]
    except (OSError, ValueError):
        continue
    zombies += state == "Z" and int(ppid) == os.getpid()
print(zombies)
"#;
    ok("reap", code, "0\n");
}

/// Commands of every kind leave nothing behind: no memory, to the byte, no open file, no process.
#[test]
fn nothing_grows() {
    let script = r#"
import ctypes, gc, os, sys, time
class Info(ctypes.Structure):
    _fields_ = [(name, ctypes.c_size_t) for name in "a b c d mapped e f used g h".split()]
mallinfo = ctypes.CDLL(None).mallinfo2
mallinfo.restype = Info
open("f", "w").write("a\nb\n")
names = ["a b"] * 20
def state_after(times):
    for _ in range(times):
        try:
            KIND
        except Exception:
            pass
    time.sleep(0.03)
    $ true
    gc.collect()
    children = open(f"/proc/self/task/{os.getpid()}/children").read().split()
    memory = mallinfo()
    return memory.used + memory.mapped, sys.getallocatedblocks(), len(os.listdir("/proc/self/fd")), len(children)
state_after(60)
states = [state_after(60) for _ in range(10)]
grown = [[b - a for a, b in zip(*two)] for two in zip(states, states[1:])]
# A leak shows each time. What Python keeps for later may grow in the first five rounds.
bytes, objects, files, children = map(min, zip(*grown))
if bytes >= 16 * 60 or objects >= 60 or files > 0 or children > 0:
    exit(f"{grown}")
"#;
    let kinds = [
        "x = $(echo a | cat)",
        "x = $(cat <<< @('x' * 100_000))",
        "x = $(echo @names @(n for n in names) x@(1)y ${HOME} ~ *)",
        "x = $*(cat f)",
        "x = $?(false)",
        "x = $!(sh -c 'echo a; echo b >&2; exit 3')",
        "$&(true).wait()",
        "$&(true)",
        "$&(sleep 9).kill()",
        "for line in $|(cat f): pass",
        "for line in $|(yes): break",
        "x = $|(cat f)",
        "$| cat f > g",
        "$ cat < f > g 2>> h",
        "${X} = 'a' * 1000; ${X} += 'b'; ${X} = None",
        "$ cd .",
        "$(false)",
        "$(nosuch)",
        "$(cat f | nosuch | cat)",
        "$(cat < nosuch)",
        "$(echo *.nosuch)",
        "$(echo ${NOSUCH})",
        "$(echo @(1 / 0))",
    ];
    std::thread::scope(|s| {
        for (i, kind) in kinds.into_iter().enumerate() {
            s.spawn(move || {
                let o = prsh(&format!("grows/{i}"), &script.replace("KIND", kind));
                assert_eq!(o.code, 0, "{kind}: {}", o.err);
            });
        }
    });
}

/// `$?(...)`: success as `True` or `False`, the output on the terminal.
#[test]
fn success_as_a_bool() {
    let code = r#"
print($?(true), $?false, $?(false | true), $?(sh -c 'kill $$'))
ok = $?(echo out)
print(ok)
$?(grep -q x /dev/null)
print($?(cd /nowhere), $?(cd /))
if not $?(grep -q nothing /dev/null):
    print("no match")
# What stops the command from running still raises.
try:
    $?(nosuchcommand)
except ShellError as e:
    print(e.code)
try:
    $?(cat < missing)
except ShellError as e:
    print(e.code)
try:
    $?(sh -c 'kill -INT $$')
except KeyboardInterrupt:
    print("interrupted")
"#;
    ok(
        "status",
        code,
        "True False False False\nout\nTrue\nFalse True\nno match\n127\n1\ninterrupted\n",
    );
}

/// `$*(...)`: the lines of the output, in a list, as Python's `splitlines` cuts them.
#[test]
fn a_list_of_lines() {
    let code = r#"
# Also at a lone "\r", a form feed or a vertical tab. Blank lines stay, but at the end.
print($*(printf 'a b\n\nc\r\n d\re\ff\vg\n\n'), $*(printf 'x\nno newline'))
print($*(true), $*echo, $*(cd /))
print($*(seq 9)[-2:], sorted($*(printf 'b\na\n')), len($*(seq 300 | grep 1)))
# Each line is one argument, whatever is in it.
$(printf '[%s]' @($*(printf 'a b\n\n*\n')))
print()
$(printf %s @($*(printf 'a\377b\n')) | od -An -tx1)
# The command has ended before the loop starts: a failure raises first.
try:
    for line in $*(sh -c 'echo a; exit 3'):
        print("not reached")
except ShellError as e:
    print("failed", e.code, repr(e.out))
$*(echo not shown)
"#;
    ok(
        "lines",
        code,
        "['a b', '', 'c', ' d', 'e', 'f', 'g'] ['x', 'no newline']\n[] [] []\n\
         ['8', '9'] ['a', 'b'] 138\n[a b][][*]\n 61 ff 62\nfailed 3 'a'\n",
    );
}

/// `$!(...)`: the output, the errors and the exit code, also of a command that fails. It is true
/// when the command succeeded.
#[test]
fn a_whole_result() {
    let code = r#"
r = $!(sh -c 'echo out; echo err >&2; echo; exit 3')
print(r, bool(r))
if $!(printf 'a\nb\n'): print($!(printf 'a\nb\n'))
if not $!false: print($!(sh -c 'kill -9 $$').code)
# The errors of each command of a pipeline, and the first failure.
print($!(sh -c 'echo 1 >&2; echo a' | sh -c 'cat; echo 2 >&2; exit 4' | cat))
print($!(yes | head -1))
# Redirected errors go where they are sent.
print($!(sh -c 'echo a; echo b >&2' 2>&1), $!(sh -c 'echo b >&2' 2> f), open("f").read())
# As many errors as output: neither waits for the other to be read.
r = $!(sh -c 'head -c 1000000 /dev/zero >&2; head -c 1000000 /dev/zero')
print(len(r.out), len(r.err), $!(printf '\377').out == "\udcff")
# What a script writes to /dev/stderr comes with the rest, in order.
print($!(sh -c 'echo 1 >&2; echo 2 > /dev/stderr; echo 3 >&2').err.split())
# A process that it leaves behind isn't waited for.
r = $!(sh -c 'sleep 30 > /dev/null & echo $!')
$(kill @(r.out))
# It comes as soon as the command has ended.
import time
start = time.monotonic()
for _ in range(20): $!(true)
print(time.monotonic() - start < 1)
# prsh's own commands.
print($!(cd /nowhere), $!(cd /))
# What stops the command from running still raises, and so does Ctrl-C.
for command in "nosuchcommand", "echo $(sh -c 'exit 5')", "cat < missing", "jobs | cat":
    try:
        exec(__prsh_compile__(f"$!({command})", "x"))
    except ShellError as e:
        print(e.code)
try:
    $!(sh -c 'kill -INT $$')
except KeyboardInterrupt:
    print("interrupted")
"#;
    let o = prsh("result", code);
    let expected = "Result(out='out', err='err', code=3) False\n\
                    Result(out='a\\nb', err='', code=0)\n137\n\
                    Result(out='a', err='1\\n2', code=4)\nResult(out='y', err='', code=0)\n\
                    Result(out='a\\nb', err='', code=0) Result(out='', err='', code=0) b\n\n\
                    1000000 1000000 True\n['1', '2', '3']\nTrue\n\
                    Result(out='', err='cd: /nowhere: No such file or directory', code=1) \
                    Result(out='', err='', code=0)\n127\n5\n1\n1\ninterrupted\n";
    assert_eq!((o.out.as_str(), o.err.as_str(), o.code), (expected, "", 0));
}

/// `$&(cmd)` gives the job: its pid, whether it runs, `wait()` and `kill()`.
#[test]
fn background_jobs() {
    let code = r#"
import os, signal, threading, time
j = $&(sh -c 'echo $$ > pid; exit 3')
time.sleep(0.3)
$(true)  # collects it: its status is kept for wait()
print(j.running, open("pid").read().strip() == str(j.pid), repr(j) == f"<job {j.pid}>")
for _ in range(2):
    try:
        j.wait()
    except ShellError as e:
        print("failed", e.code, e.cmd)
# A pipeline's pid is its last command's.
j = $&(sleep 0.3 | sh -c 'echo $$ > pid')
print(j.running)
j.wait()
print(j.running, open("pid").read().strip() == str(j.pid))
# kill() stops every command, also one that is stopped.
j = $&(sleep 30 | sleep 31)
j.kill()
try:
    j.wait()
except ShellError as e:
    print("killed", e.code)
j = $&(sleep 30)
os.kill(j.pid, signal.SIGSTOP)
while open(f"/proc/{j.pid}/stat").read().rsplit(")", 1)[1].split()[0] != "T":
    time.sleep(0.01)
j.kill()
try:
    j.wait()
except ShellError as e:
    print("killed", e.code)
# Ctrl-C stops wait(), not the job.
j = $&(sleep 30)
threading.Timer(0.2, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    j.wait()
except KeyboardInterrupt:
    print("interrupted", j.running)
j.kill()
# Several at once.
jobs = [$&(sh -c @("exit " + str(n))) for n in [0, 0, 2]]
codes = []
for job in jobs:
    try:
        job.wait()
        codes.append(0)
    except ShellError as e:
        codes.append(e.code)
print(codes)
"#;
    ok(
        "jobs",
        code,
        "False True True\n\
         failed 3 ['sh', '-c', 'echo $$ > pid; exit 3']\n\
         failed 3 ['sh', '-c', 'echo $$ > pid; exit 3']\n\
         True\nFalse True\nkilled 143\nkilled 143\ninterrupted True\n[0, 0, 2]\n",
    );
}

/// What prsh still runs ends before it, however prsh ends, but not what a finished command left
/// behind. After `kill -9`, the kernel ends the jobs, and no more.
#[test]
fn jobs_end_with_prsh() {
    let front = "$ sh -c 'echo $$ > front; exec sleep 30'";
    let stream = "for line in $|(sh -c 'echo $$ > front; exec sleep 30'): pass";
    let crash = "resource.setrlimit(resource.RLIMIT_STACK, (1 << 20, 1 << 20))\n\
                 __prsh_compile__('$(echo ' * 100_000, 'deep')";
    let told = "prsh: background jobs that end with it: 5 (job.wait() waits for one, setsid -f keeps \
                a program running)\n";
    let stay = "detached behind";
    let killed = "child orphan session python thread detached behind";
    std::thread::scope(|s| {
        for (end, signal, how, errors, left) in [
            ("", 0, 0, told, stay),
            ("$ exit 3", 0, 3, told, stay),
            ("os.kill(os.getpid(), 2)", 0, -2, "", stay), // Ctrl-C
            (crash, 0, -libc::SIGSEGV, "", stay),
            (front, libc::SIGTERM, -libc::SIGTERM, "", stay),
            (front, libc::SIGHUP, -libc::SIGHUP, "", stay),
            (front, libc::SIGQUIT, -libc::SIGQUIT, "", stay),
            (stream, libc::SIGTERM, -libc::SIGTERM, "", stay),
            (stream, libc::SIGKILL, -libc::SIGKILL, "", killed),
            (
                front,
                libc::SIGKILL,
                -libc::SIGKILL,
                "",
                &format!("front {killed}"),
            ),
        ] {
            let left = left.to_string();
            s.spawn(move || {
                let found = ending(end, signal);
                assert_eq!(found, (how, errors.into(), left), "{end} {signal}");
            });
        }
    });
}

/// Starts processes of all kinds, then runs `end`, and sends prsh a signal once `front` is there.
/// Gives prsh's exit code (or minus the signal that ended it), its errors, and what still runs.
fn ending(end: &str, signal: i32) -> (i32, String, String) {
    // Each writes its pid in a file. A job that takes SIGHUP for something else, as servers do.
    // What jobs started, also with a parent that has ended, or in a session of its own. What Python
    // started: one ends only once prsh's files are closed. The job of a thread. Two that stay.
    let start = r#"
import os, resource, subprocess, threading, time
run = "echo $$ > {}; exec sleep 30".format
$& sh -c @("trap '' HUP; " + run("job"))
$& sh -c 'sleep 30 & echo $! > child; wait'
$& sh -c 'sh -c "sleep 30 & echo \$! > orphan"; exec sleep 30'
$& sh -c @(f"setsid sh -c '{run('session')}' & wait")
subprocess.Popen(["sh", "-c", run("python")])
reads = subprocess.Popen(["sh", "-c", "trap '' TERM; echo $$ > reads; cat"], stdin=subprocess.PIPE)
os.dup2(reads.stdin.fileno(), 100, inheritable=False)  # Python doesn't close this one
def work():
    $& sh -c @(run("thread"))
    time.sleep(30)
threading.Thread(target=work, daemon=True).start()
$ setsid -f sh -c @(run("detached"))
$ sh -c 'sleep 30 & echo $! > behind'
for name in "job child orphan session python reads thread detached behind".split():
    while not (os.path.exists(name) and os.path.getsize(name)): time.sleep(0.01)
"#;
    let name = format!("jobs_end/{}{signal}", end.len());
    let d = dir_with(&name, &[("s.prsh", &format!("{start}{end}\n"))]);
    // Not a pipe: what stays would keep it open.
    let errors = std::fs::File::create(d.join("errors")).unwrap();
    let mut c = command(&d, &["s.prsh"]);
    c.process_group(0); // as a shell starts it: `behind` is in that group too
    let time = Instant::now();
    let mut child = c.stdout(Stdio::null()).stderr(errors).spawn().unwrap();
    if signal != 0 {
        pid_in(&d, "front");
        let pid = child.id() as i32;
        unsafe { libc::kill(pid, signal) };
        // Another signal right after, as systemd's SIGHUP, changes nothing.
        let args = format!("/proc/{pid}/cmdline");
        while std::fs::read_to_string(&args).unwrap().contains("s.prsh") {}
        unsafe { libc::kill(pid, libc::SIGUSR1) };
    }
    let how = child.wait().unwrap();
    assert!(time.elapsed().as_secs() < 9, "slow: {end} {signal}");
    if signal == libc::SIGKILL {
        std::thread::sleep(Duration::from_millis(500)); // else prsh is the last to end
    }
    let names = "job front child orphan session python reads thread detached behind".split(' ');
    let mut left = Vec::new();
    for name in names.filter(|name| d.join(name).exists()) {
        let pid = pid_in(&d, name);
        if runs(pid) {
            left.push(name);
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
    let how = how.code().unwrap_or_else(|| -how.signal().unwrap());
    let errors = std::fs::read_to_string(d.join("errors")).unwrap();
    (how, errors, left.join(" "))
}

/// What a process writes in a file, once a line is there.
fn text_in(d: &Path, name: &str) -> String {
    for _ in 0..1000 {
        if let Ok(text) = std::fs::read_to_string(d.join(name))
            && text.ends_with('\n')
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no {name}");
}

fn pid_in(d: &Path, name: &str) -> i32 {
    text_in(d, name).trim().parse().unwrap()
}

/// Whether a process still runs: not one that waits for its status to be collected (`Z`).
fn runs(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z"))
}

/// `PYTHONFAULTHANDLER=1` says where a script crashed, as with python3.
#[test]
fn where_it_crashed() {
    let d = dir_with("crashed", &[("s.py", "import ctypes\nctypes.string_at(0)")]);
    let o = output(command(&d, &["s.py"]).env("PYTHONFAULTHANDLER", "1"));
    assert_eq!(o.code, 128 + libc::SIGSEGV);
    let line = format!("File \"{}\", line 2 in <module>", d.join("s.py").display());
    assert!(o.err.contains(&line), "{}", o.err);
}

/// A job that refuses to end is told once, and killed after 10 s, whatever signals prsh gets
/// meanwhile. So is what it started, also when its parent has ended. Nothing is said of a job that
/// `kill()` has told. One that prsh may not signal, such as another user's, stays.
#[test]
fn a_job_that_refuses_to_end() {
    let refuses = "exec 2> errors\ntrap 'echo told >> told' TERM HUP\necho $$ > job\n\
                   while :; do sleep 0.1; done\n";
    let start = "import os, time\n\
                 def wait(name):\n    while not os.path.exists(name): time.sleep(0.01)\n";
    let job = "job = $& sh refuses\nwait('job')\n";
    let orphan = "$& sh -c 'sh -c \"sh refuses &\"; echo > gone; exec sleep 30'\n\
                  wait('job')\nwait('gone')\n";
    let told = "prsh: background jobs that end with it: 1 (job.wait() waits for one, setsid -f keeps \
                a program running)\n";
    std::thread::scope(|s| {
        for (name, job, end, code, errors) in [
            ("over", job, "", 0, told),
            ("killed", job, "job.kill()", 0, ""),
            ("signal", job, "os.kill(os.getpid(), 15)", 128 + 15, ""),
            ("orphan", orphan, "", 0, told),
        ] {
            s.spawn(move || {
                let d = dir_with(&format!("refuses/{name}"), &[("refuses", refuses)]);
                let time = Instant::now();
                let mut c = command(&d, &["-c", &format!("{start}{job}{end}")]);
                let child = c.stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
                let mut child = child.unwrap();
                text_in(&d, "told");
                std::thread::sleep(Duration::from_millis(500));
                for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
                    unsafe { libc::kill(child.id() as i32, signal) };
                }
                let how = child.wait().unwrap();
                let how = how.code().unwrap_or_else(|| 128 + how.signal().unwrap());
                let job = pid_in(&d, "job");
                assert!(
                    !runs(job) || unsafe { libc::kill(job, libc::SIGKILL) } < 0,
                    "{name}"
                );
                assert!((10..14).contains(&time.elapsed().as_secs()), "{name}");
                assert_eq!(text_in(&d, "told"), "told\n", "{name}");
                let mut said = String::new();
                child.stderr.unwrap().read_to_string(&mut said).unwrap();
                assert_eq!((how, said.as_str()), (code, errors), "{name}");
            });
        }
        s.spawn(|| {
            let mut c = Command::new("timeout");
            c.args("20 strace -qqq -o trace -e inject=kill:error=EPERM".split(' '));
            c.args([env!("CARGO_BIN_EXE_prsh"), "-c", "$& sleep 30"]);
            let d = dir("refuses/user");
            let o = output(c.current_dir(&d).env("HOME", &d));
            assert_eq!((o.code, o.err.as_str()), (0, told));
        });
    });
}

/// What doesn't end a job: a forked process that ends, the thread that started it, a signal that
/// doesn't end prsh, such as SIGHUP under `nohup`. Nothing is said of one that `kill()` has ended,
/// even if it takes its time.
#[test]
fn jobs_that_do_not_end_yet() {
    let code = "
import os, signal, threading, time
jobs = [$&(sh -c 'trap \"sleep 0.3; exit\" TERM; sleep 30 & wait')]
for end in (lambda: exit(0)), (lambda: os.kill(os.getpid(), signal.SIGTERM)):
    child = os.fork()
    if child == 0:
        end()
    print(os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]))
thread = threading.Thread(target=lambda: jobs.append($&(sleep 30)))
thread.start()
thread.join()
for name in 'SIGHUP SIGCHLD SIGCONT SIGURG SIGWINCH'.split():
    os.kill(os.getpid(), getattr(signal, name))
time.sleep(0.2)
print([job.running for job in jobs])
for job in jobs: job.kill()
";
    let d = dir("jobs_stay");
    let mut c = Command::new("nohup");
    c.args([env!("CARGO_BIN_EXE_prsh"), "-c", code]);
    let o = output(c.current_dir(&d).env("HOME", &d).stdin(Stdio::null()));
    assert_eq!(
        (o.out.as_str(), o.err.as_str(), o.code),
        ("0\n-15\n[True, True]\n", "", 0)
    );
}

/// What prsh's caller started goes on: in bash, `prsh s.prsh > >(sort > f)` makes `sort` a child of
/// prsh, and `sort` writes once prsh has ended, also when a signal ends it. The job ends.
#[test]
fn a_child_of_the_caller_goes_on() {
    for (end, code) in [("", 0), ("os.kill(os.getpid(), 15)", 128 + 15)] {
        let d = dir("caller");
        let script = format!("import os\nprint('b\\na', flush=True)\n$&(sleep 30)\n{end}");
        let mut c = Command::new("bash");
        c.args(["-c", "\"$@\" > >(sort > sorted; echo > over)", "bash"]);
        c.args([env!("CARGO_BIN_EXE_prsh"), "-c", &script]);
        let time = Instant::now();
        let o = output(c.current_dir(&d).env("HOME", &d));
        text_in(&d, "over");
        assert_eq!((text_in(&d, "sorted").as_str(), o.code), ("a\nb\n", code));
        assert!(time.elapsed().as_secs() < 5);
    }
}

/// Without the files in `/proc` that prsh needs to end the rest, it ends at once, and the kernel
/// ends the job.
#[test]
fn an_end_without_proc() {
    for (end, code) in [("", 0), ("os.kill(os.getpid(), 15)", 128 + 15)] {
        let d = dir("no_proc");
        let mut c = Command::new("strace");
        c.args("-qqq -o trace -e inject=execve,statx,openat:error=ENOENT".split(' '));
        for path in ["self/exe", "thread-self/children", "self/task"] {
            c.args(["-P", &format!("/proc/{path}")]);
        }
        c.args([env!("CARGO_BIN_EXE_prsh"), "-c"]);
        c.arg(format!(
            "import os\nprint($&(sleep 30).pid, flush=True)\n{end}"
        ));
        let time = Instant::now();
        let o = output(c.current_dir(&d).env("HOME", &d));
        let pid = o.out.trim().parse().unwrap();
        while runs(pid) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            (o.code, time.elapsed().as_secs() < 5),
            (code, true),
            "{end}"
        );
    }
}

/// `$|(cmd)` gives its output's lines as they come, and never outlives its loop.
#[test]
fn streams() {
    let code = r#"
import os, signal, threading, time
# Without "\n" or "\r\n". A lone "\r" stays, blank lines too, and a last one without "\n".
print([l for l in $|(printf 'a\nb\r\nx\ry\n\n\nlast')])
# Each line as it comes.
t = time.monotonic()
for l in $|(sh -c 'echo first; sleep 1; echo second'):
    print(l, time.monotonic() - t < 0.8)
# Decoded as $(...) does: bytes that aren't UTF-8 survive.
for l in $|(printf 'a\377b\n'):
    $(printf %s @l | od -An -tx1)
# It starts at once.
lines = $|(sh -c 'touch started; echo x')
time.sleep(0.3)
print(os.path.exists("started"))
# A failure raises after the last line, pipefail included.
try:
    for l in $|(sh -c 'echo a; exit 3'):
        print(l)
except ShellError as e:
    print("failed", e.code)
try:
    for l in $|(false | echo b):
        print(l)
except ShellError as e:
    print("failed", e.code, e.cmd)
# Its stdin is empty, unless redirected.
for l in $|(cat):
    print("read", l)
for l in $|(cat < /dev/stdin):
    print("redirected", l)
# Left early, it ends and is waited for: SIGTERM to each command of the pipeline.
for l in $|(sh -c 'trap "sleep 0.3; touch ended1; exit" TERM; echo a; while :; do sleep 0.1; done' | sh -c 'trap "sleep 0.3; touch ended2; exit" TERM; cat'):
    break
print(os.path.exists("ended1"), os.path.exists("ended2"))
# One that ignores SIGTERM ends at its next write.
t = time.monotonic()
for l in $|(sh -c 'trap "" TERM; while :; do echo x; sleep 0.2; done'):
    break
print("ignored", time.monotonic() - t < 1)
# So does its value going away.
lines = $|(sh -c 'trap "touch ended3; exit" TERM; echo ready; while :; do sleep 0.1; done')
next(lines)
lines = None
print(os.path.exists("ended3"))
# Ctrl-C while it waits for the end: the next call waits again, and raises if it failed.
it = $|(sh -c 'echo a; exec >&-; sleep 0.5; exit 4')
next(it)
threading.Timer(0.2, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    next(it)
except KeyboardInterrupt:
    try:
        next(it)
    except ShellError as e:
        print("after Ctrl-C", e.code, list(it))
# Any iterator's use, and nothing more after the end.
it = $|(printf 'a\nb\nc\n')
print(next(it), list(it), list(it))
# Ctrl-C: KeyboardInterrupt, and the command is ended.
threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    for l in $|(sh -c 'trap "touch ended4; exit" TERM; echo a; while :; do sleep 0.1; done'):
        pass
except KeyboardInterrupt:
    print("interrupted", os.path.exists("ended4"))
"#;
    let o = run_in(&dir("streams"), &["-c", code], "data\n");
    assert_eq!(
        (o.out.as_str(), o.code),
        (
            "['a', 'b', 'x\\ry', '', '', 'last']\nfirst True\nsecond False\n 61 ff 62\nTrue\n\
             a\nfailed 3\nb\nfailed 1 ['false']\nredirected data\nTrue True\nignored True\n\
             True\nafter Ctrl-C 4 []\na ['b', 'c'] []\ninterrupted True\n",
            0
        ),
        "stderr:\n{}",
        o.err
    );
    // A Ctrl-C that stops the wait for one that ignores SIGTERM, at the end of the script, still
    // ends it as Ctrl-C does: silently, with 130.
    let o = prsh(
        "stream_last",
        "import os, signal, threading\n\
         threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()\n\
         for l in $|(sh -c 'trap \"\" TERM; echo a; sleep 1'): break",
    );
    assert_eq!((o.err.as_str(), o.code), ("", 130));
    ok("stream_alone", "$| printf 'a\\nb\\n'", "a\nb\n"); // on the terminal, as `$`
    fails(
        "stream_cd",
        "for l in $|(cd /): pass",
        1,
        "cd can't be used in a pipeline",
    );
    fails(
        "stream_missing",
        "for l in $|(nosuchcmd): pass",
        127,
        "command not found",
    );
    let o = run_in(
        &dir("stream_trace"),
        &["-x", "-c", "for l in $|(echo hi | cat): print(l)"],
        "",
    );
    assert_eq!(
        (o.err.as_str(), o.out.as_str()),
        ("+ echo hi | cat\n", "hi\n")
    );
}

#[test]
fn failures_are_exceptions() {
    let code = r#"
try:
    $(grep -q nothing /dev/null)
except ShellError as e:
    print(e.code, e.cmd, e.out)
try:
    x = $(sh -c 'echo partial; exit 3')
except ShellError as e:
    print(e.code, repr(e.out))
try:
    $(false | true)
except ShellError as e:
    print("pipefail", e.code, e.cmd)
for cmd in (["nosuchcmd_xyz"], ["./nosuch"], ["./f"], ["sh", "-c", "kill -9 $$"], ["cd", "nope"], ["ls", "x" * 3_000_000]):
    try:
        $(@cmd)
    except ShellError as e:
        print(e.code, e)
try:
    $(cat < missing_xyz)
except ShellError as e:
    print(e.code, e)
"#;
    // The system's errors are worded as in other shells (Rust adds an "(os error 2)").
    let o = run_in(&dir_with("failures", &[("f", "")]), &["-c", code], "");
    let expected = "1 ['grep', '-q', 'nothing', '/dev/null'] None\n\
                    3 'partial'\n\
                    pipefail 1 ['false']\n\
                    127 command not found: nosuchcmd_xyz\n\
                    127 command not found: ./nosuch\n\
                    126 ./f: Permission denied\n\
                    137 sh -c 'kill -9 $$' was killed by signal 9 (Killed)\n\
                    1 cd: nope: No such file or directory\n\
                    126 ls: Argument list too long\n\
                    1 cat: missing_xyz: No such file or directory\n";
    assert_eq!(o.out, expected, "{}", o.err);
}

#[test]
fn exit_codes() {
    fails(
        "uncaught_shell_error",
        "print('x')\n$(sh -c 'exit 7')",
        7,
        "exited with status 7",
    );
    // The README's way to allow a failure.
    ok(
        "suppress",
        "from contextlib import suppress\nwith suppress(ShellError): $false\nprint('on')",
        "on\n",
    );
    ok("unicode", "print($(echo héllo wörld))", "héllo wörld\n");
    // Ctrl-C (here a command killed by SIGINT): nothing printed, and prsh dies of SIGINT too.
    let o = prsh("sigint", "$(sh -c 'kill -INT $$')\nprint('not reached')");
    assert_eq!((o.out.as_str(), o.err.as_str(), o.code), ("", "", 130));
    let o = prsh(
        "sigint_caught",
        "try:\n    $(sh -c 'kill -INT $$')\nexcept KeyboardInterrupt:\n    print('caught')",
    );
    assert_eq!((o.out.as_str(), o.code), ("caught\n", 0));
}

/// A folder of `PATH` that prsh may not open (root's, after `su`) says nothing of a command: it is
/// "not found" when no other folder has it, as in bash. A path in it, or a program that is there but
/// can't run, is denied.
#[test]
fn a_private_folder_in_path() {
    let d = dir_with("private_path", &[("private/x", ""), ("open/plain", "")]);
    let access = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(d.join("private"), mode).unwrap();
    };
    let code = "for name in ['nosuch', 'private/x', 'plain']:
    try: $ @name
    except ShellError as e: print(e.code, e)";
    let path = format!("private:open:{}", std::env::var("PATH").unwrap());
    access(0o000);
    let o = output(command(&d, &["-c", code]).env("PATH", path));
    access(0o700);
    let expected = "127 command not found: nosuch\n\
                    126 private/x: Permission denied\n\
                    126 plain: Permission denied\n";
    assert_eq!(o.out, expected, "{}", o.err);
}

/// `sys.excepthook` shows an uncaught error, as in Python. The exit code stays the error's.
#[test]
fn a_custom_excepthook() {
    let code = "import sys\nsys.excepthook = lambda t, v, tb: print('hook:', v)\n$(sh -c 'exit 7')";
    let o = prsh("excepthook", code);
    let shown = "hook: sh -c 'exit 7' exited with status 7\n";
    assert_eq!((o.out.as_str(), o.err.as_str(), o.code), (shown, "", 7));
}

/// What Python does as it ends: a file left open gets what was written to it, also after `exit()`
/// or an error.
#[test]
fn open_files_are_written_at_exit() {
    for (end, code) in [("", 0), ("exit(3)", 3), ("$(false)", 1)] {
        let d = dir("open_file");
        let script = format!("f = open('out.txt', 'w')\nf.write('hello')\n{end}");
        let o = run_in(&d, &["-c", &script], "");
        let text = std::fs::read_to_string(d.join("out.txt")).unwrap();
        assert_eq!((text.as_str(), o.code), ("hello", code), "after {end:?}");
    }
}

/// Output that can't be written is an error, with Python's exit code, not a silent success.
#[test]
fn a_full_disk_is_an_error() {
    let full = std::fs::OpenOptions::new().write(true).open("/dev/full");
    let o = output(command(&dir("full"), &["-c", "print('x')"]).stdout(full.unwrap()));
    assert_eq!(o.code, 120, "{}", o.err);
    assert!(o.err.contains("No space left on device"), "{}", o.err);
}

/// Writes an executable script and returns its folder.
fn executable(name: &str, file: &str, text: &str) -> PathBuf {
    let d = dir_with(name, &[(file, text)]);
    std::fs::set_permissions(d.join(file), PermissionsExt::from_mode(0o755)).unwrap();
    d
}

/// Output that nobody reads any more (`prsh s.prsh | head`) isn't an error, unlike a full disk.
#[test]
fn a_reader_gone_at_exit() {
    let o = output(command(&dir("gone_at_exit"), &["-c", "print('x')"]).stdout(closed_pipe()));
    assert_eq!((o.err.as_str(), o.code), ("", 0));
    // Also when the reader leaves while the end of the output waits for it: the pipe is full.
    let code = "import os; os.write(1, b'x' * (1 << 16)); print('end')";
    let mut c = command(&dir("gone_at_exit"), &["-c", code]);
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = child.stdout.take().unwrap();
    reader.read_exact(&mut [0]).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(reader);
    let o = child.wait_with_output().unwrap();
    assert_eq!((o.stderr, o.status.code()), (Vec::new(), Some(0)));
}

/// In a file that takes both (`prsh s.prsh > log 2>&1`), what a script printed comes before the
/// error that ends it, as with python3.
#[test]
fn a_log_is_in_order() {
    for (end, error) in [("1/0", "Traceback"), ("exit('disk full')", "disk full")] {
        let d = dir_with("log", &[("s.prsh", &format!("print('copying')\n{end}"))]);
        let log = std::fs::File::create(d.join("log")).unwrap();
        let mut c = command(&d, &["s.prsh"]);
        output(c.stdout(log.try_clone().unwrap()).stderr(log));
        let log = std::fs::read_to_string(d.join("log")).unwrap();
        assert!(log.starts_with(&format!("copying\n{error}")), "{log}");
    }
}

/// A stream still open when the script ends is ended too.
#[test]
fn an_open_stream_ends_with_the_script() {
    let d = dir("open_stream");
    let code = "lines = $|(sh -c 'echo $$; exec sleep 30')\nprint(next(lines))";
    let o = run_in(&d, &["-c", code], "");
    let pid = o.out.trim();
    assert!(pid.parse::<u32>().is_ok(), "{}", o.err);
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}

/// A script without a `#!` line runs with `sh`, as in other shells.
#[test]
fn a_script_without_an_interpreter_line_runs() {
    let d = executable("no_shebang", "plain", "echo ran $1\n");
    let o = run_in(&d, &["-c", "$(./plain a)\nprint($(./plain b | cat))"], "");
    assert_eq!((o.out.as_str(), o.code), ("ran a\nran b\n", 0), "{}", o.err);
}

/// A script whose `#!` names a program that doesn't exist: the script was found, so the error isn't
/// "command not found", and has bash's exit code.
#[test]
fn a_missing_interpreter() {
    let d = executable("bad_shebang", "bad", "#!/no/such/program\n");
    let o = run_in(&d, &["-c", "$(./bad)"], "");
    assert_eq!(o.code, 126, "{}", o.err);
    assert!(
        o.err.contains("./bad: the program that runs it"),
        "{}",
        o.err
    );
}

/// A quote can be the fill character of an f-string's format: it opens no string there.
#[test]
fn a_quote_in_an_fstring_format() {
    ok(
        "fstring_fill",
        "print(f\"{5:'>4}|\")\n$(echo hi)",
        "'''5|\nhi\n",
    );
    let code = "import datetime\nd = datetime.date(2026, 1, 2)\n\
                print(f\"{d:%b'%y} {5:{'>'}{3}} {'a:' + 'b'} {d:{d:'%d'}}\")\n$(echo hi)";
    ok("fstring_date", code, "Jan'26   5 a:b '02'\nhi\n");
}

/// The fields of an f-string take commands, as any Python code, also those in its format. The rest
/// of it is text.
#[test]
fn commands_in_an_fstring() {
    let code = r#"n = 4
print(f"{$(echo "a  b")!r:>8}|{$echo!r:>{$(echo @n)}}|{${0}[1]}|{$?(false)}|{{$n}}|{n:$>3}|{'$n'}")
print(f'''{
  $(echo it\'s)  # it's
} {$!(echo out).out}''', $(echo end))"#;
    let out = "  'a  b'|  ''|c|False|{$n}|$$4|$n\nit's out end\n";
    ok("fstring", code, out);
}

#[test]
fn syntax_errors_show_the_users_line() {
    for (code, msg) in [
        ("$(ls; pwd)", "; is not supported"),
        ("x = 1\n$(ls; pwd)\ny = 2", "    $(ls; pwd)\n        ^"),
        ("$(make && run)", "&& is not supported"),
        ("$(a || b)", "|| is not supported"),
        ("$(cat << EOF)", "<< is not supported"),
        ("$ ls; pwd", "    $ ls; pwd\n        ^"),
        ("x = $", "expected a name, a ( or a space after $\n"),
        ("$?./run", "expected a name, a ( or a space after $?\n"),
        ("print($ ls)", "    print($ ls)\n              ^"),
        (
            "if $? true: pass",
            "expected ':' (put the command in brackets when more follows it)\n",
        ),
        ("if $?(true)\n    pass", "expected ':'\n"),
        ("if $?(nc -z db:5432)\n    pass", "expected ':'\n"),
        ("while $? true:\n    pass", "in brackets when more follows"),
        ("$ ls &> f", "&> is not supported: write > file 2>&1\n"),
        ("$ ls |& cat", "|& is not supported: write 2>&1 |\n"),
        ("$ A=1 env", "or env X=1 cmd (else quote the =)\n"),
        ("$ x = $(touch f)", "write x = 1 without the $"),
        ("$ diff <(ls) f", "<(...) is not supported: write to a file"),
        ("$ tee >(cat)", ">(...) is not supported: write to a file"),
        ("$ echo x`date`", "`...` is not supported: write $(...)\n"),
        (
            "$ cut -d$'\\t' f",
            "$'...' is not supported: write @('...')\n",
        ),
        ("$ ls |", "missing command"),
        ("$()", "empty command"),
        ("$(sleep 1 &)", "in the background, start it with $&"),
        (
            "for l in $(ls |): pass",
            "for its lines as they come, start it with $|",
        ),
        ("$(echo 'open)", "missing ' to close"),
        ("$(echo (a))", "unexpected bracket (quote it, "),
        ("$ print('hi')", "remove the $ for Python)"),
        ("if $? true: print(1)", "put the whole in $(...) or "),
        ("$(echo >)", "missing file name after redirection"),
        ("$(echo a > # f\n)", "missing file name after redirection"),
        ("${}", "expected ${NAME}"),
        ("x = 1\ny = $(ls) +", "y = $(ls) +"),
        (
            "print(f\"{$}\")",
            "expected a name, a ( or a space after $\n",
        ),
        (
            "$(echo hi)print(1)",
            "    $(echo hi)print(1)\nSyntaxError: invalid syntax\n",
        ),
    ] {
        let o = prsh("syntax", code);
        assert_eq!(o.code, 1, "{code}");
        assert!(
            o.err.contains("SyntaxError") && o.err.contains(msg),
            "{code}: {}",
            o.err
        );
    }
}

#[test]
fn tracebacks_show_the_users_line_unmarked() {
    // A translated line is longer than the user's: column markers (^^^) would point at the
    // wrong place, so there are none.
    let d = dir("traceback");
    std::fs::write(d.join("s.prsh"), "y = [$(true), 1 / 0]  # note\n").unwrap();
    let o = run_in(&d, &["s.prsh"], "");
    assert!(
        o.err
            .ends_with("line 1, in <module>\n    y = [$(true), 1 / 0]  # note\nZeroDivisionError: division by zero\n"),
        "{}",
        o.err
    );
    let o = prsh("traceback_c", "x = 1\n$(false)");
    let end = "line 2, in <module>\n    $(false)\nShellError: false exited with status 1\n";
    assert!(o.err.ends_with(end), "{}", o.err);
    // The same for a syntax error (Python reads the line from the file). On a line the
    // translation didn't change, the ^ stays.
    std::fs::write(d.join("e.prsh"), "x = 1\ny = $(echo a @(x)) +* 2\n").unwrap();
    let o = run_in(&d, &["e.prsh"], "");
    assert!(
        o.err
            .ends_with("line 2\n    y = $(echo a @(x)) +* 2\nSyntaxError: invalid syntax\n"),
        "{}",
        o.err
    );
    std::fs::write(d.join("p.prsh"), "y = 1 +* 2\n").unwrap();
    let o = run_in(&d, &["p.prsh"], "");
    assert!(o.err.contains("y = 1 +* 2\n           ^\n"), "{}", o.err);
}

/// The lines of a Python module keep their `^^^`, also in python3, which reads the `__pycache__`
/// that prsh wrote.
#[test]
fn marks_in_a_python_module() {
    let d = dir_with("marks", &[("m.py", "def f(x):\n    return x[0] + x[1]\n")]);
    for program in [env!("CARGO_BIN_EXE_prsh"), "python3"] {
        let mut c = Command::new(program);
        c.args(["-c", "import m; m.f([0])"]).current_dir(&d);
        let o = output(c.env("HOME", &d));
        let marked = "    return x[0] + x[1]\n                  ~^^^\nIndexError";
        assert!(o.err.contains(marked), "{program}: {}", o.err);
    }
}

/// A module in the folder `cd` goes to must not run: only the user's own `import` may load it.
#[test]
fn cd_imports_nothing_from_the_folder() {
    let modules = ["pathlib", "contextlib", "glob", "os", "io"].map(|m| format!("sub/{m}.py"));
    let ran = modules.each_ref().map(|m| (m.as_str(), "print('ran')\n"));
    let d = dir_with("cd_import", &ran);
    let o = run_in(&d, &["-c", "$(cd sub)\n$(cd -)\nprint('done')"], "");
    assert_eq!((o.out.as_str(), o.code), ("done\n", 0), "{}", o.err);
}

#[test]
fn cd_and_jobs() {
    let d = dir("cd");
    std::fs::create_dir(d.join("sub")).unwrap();
    let code = r#"
import os
start = os.getcwd()
$(cd sub)
print(os.path.basename(os.getcwd()), ${PWD} == os.getcwd(), ${OLDPWD} == start)
$(cd -)
print(os.getcwd() == start)
$cd
print(os.getcwd() == ${HOME})
try:
    $(cd sub | cat)
except ShellError as e:
    print(e)
try:
    $&(cd sub)
except ShellError as e:
    print(e, os.getcwd() == ${HOME})
try:
    $jobs
except ShellError as e:
    print(e)
$&(sleep 0.1)
"#;
    let o = run_in(&d, &["-c", code], "");
    assert_eq!(o.code, 0, "{}", o.err);
    // No `[1] <pid>` for the background command: job numbers are for the interactive shell.
    assert_eq!(
        o.out,
        "sub True True\nTrue\nTrue\ncd can't be used in a pipeline, be redirected, or with $| or $&\ncd can't be used in a pipeline, be redirected, or with $| or $& True\njobs: no job control outside the interactive shell\n"
    );
    let cant = "cd can't be used in a pipeline, be redirected, or with $| or $&";
    fails("cd_second", "$(true | cd /)", 1, cant);
    fails("cd_redirected", "$(cd / > f)", 1, cant);
    fails("cd_two", "$(cd a b)", 1, "cd: too many arguments");
    let nowhere = "${OLDPWD} = None\n$(cd -)";
    fails("cd_nowhere", nowhere, 1, "${OLDPWD} is not set");
}

/// `cd ..` goes to the folder that holds the current one, as Python's `os.chdir`. After a link, bash
/// goes back to where the link is.
#[test]
fn cd_through_a_link() {
    let d = dir_with("cd_link", &[("real/deep/f", "")]);
    symlink("real/deep", d.join("link")).unwrap();
    let code = "$ cd link\nprint(${PWD}.endswith('/real/deep'))\n$ cd ..\n$ ls";
    let o = run_in(&d, &["-c", code], "");
    assert_eq!((o.out.as_str(), o.err.as_str()), ("True\ndeep\n", ""));
}

#[test]
fn script_files_stdin_and_imports() {
    let script = "#!/usr/bin/env prsh\nimport helper, os\nprint(helper.hi(), __name__, os.path.basename(__file__), ${1})\n$(cd /)\n$false\n";
    let helper = "def hi(): return 'hi from module'\n";
    let d = dir_with("files", &[("helper.py", helper), ("s.prsh", script)]);
    let o = run_in(&d, &["s.prsh", "arg"], "");
    assert_eq!(o.out, "hi from module __main__ s.prsh arg\n");
    assert_eq!(o.code, 1);
    assert!(
        o.err.contains("line 5") && o.err.contains("    $false"),
        "{}",
        o.err
    );
    let o = run_in(&d, &[], "$(echo from stdin)\nprint(${0})");
    assert_eq!((o.out.as_str(), o.code), ("from stdin\n-\n", 0));
    let o = run_in(
        &d,
        &["-c", "print(repr($(cat)))"],
        "commands read the script's stdin",
    );
    assert_eq!(o.out, "\"commands read the script's stdin\"\n");
    let o = run_in(&d, &["-", "a", "b"], "print(${0}, ${1}, ${2})");
    assert_eq!((o.out.as_str(), o.code), ("- a b\n", 0));
    // Help is an answer (stdout, 0). A wrong command line is an error that says what's wrong.
    let o = run_in(&d, &["--help"], "");
    assert!(
        o.out.starts_with("usage: prsh ") && o.code == 0,
        "{}",
        o.out
    );
    let o = run_in(&d, &["--version"], "");
    assert_eq!(o.out, format!("prsh {}\n", env!("CARGO_PKG_VERSION")));
    for (args, msg) in [
        (&["-y"][..], "prsh: unknown option -y\nusage: "),
        (&["-xy"], "prsh: unknown option -y\nusage: "),
        (&["-c"], "prsh: -c needs CODE\nusage: "),
        (&["-x", "-c"], "prsh: -c needs CODE\nusage: "),
        // The shell `-i` starts needs one, and nothing runs before that's known.
        (
            &["-i", "-c", "print('ran')"],
            "prsh: -i needs a terminal\nusage: ",
        ),
        (
            &["-xi", "-c", "print('ran')"],
            "prsh: -i needs a terminal\nusage: ",
        ),
        (&["--check"], "prsh: --check needs FILEs\nusage: "),
        (
            &["missing.prsh"],
            "prsh: missing.prsh: No such file or directory\n",
        ),
    ] {
        let o = run_in(&d, args, "");
        assert!(o.code == 2 && o.err.starts_with(msg), "{args:?}: {}", o.err);
        assert_eq!(o.out, "");
    }
}

/// A script started through a link finds the modules next to the script itself, as in Python.
#[test]
fn a_link_to_a_script() {
    let script = "import helper\nprint(helper.x, __file__.split('/')[-2:], ${0})\n";
    let files = [("lib/helper.prsh", "x = 7\n"), ("lib/tool.prsh", script)];
    let d = dir_with("script_link", &files);
    symlink("lib/tool.prsh", d.join("tool")).unwrap();
    let o = run_in(&d, &["tool"], "");
    let shown = "7 ['script_link', 'tool'] tool\n";
    assert_eq!((o.out.as_str(), o.err.as_str()), (shown, ""));
}

/// A script that isn't text says so, as a file or on stdin.
#[test]
fn scripts_that_are_not_text() {
    let d = dir("not_text");
    std::fs::write(d.join("bad.prsh"), b"print('\xff')\n").unwrap();
    let o = run_in(&d, &["bad.prsh"], "");
    let why = "prsh: bad.prsh: stream did not contain valid UTF-8\n";
    assert_eq!((o.err.as_str(), o.code), (why, 2));
    let stdin = std::fs::File::open(d.join("bad.prsh")).unwrap();
    let o = output(command(&d, &[]).stdin(stdin));
    assert!(o.err.contains("'utf-8' codec can't"), "{}", o.err);
    assert_eq!((o.out.as_str(), o.code), ("", 1));
    let o = run_in(&d, &[], "print(1)\n\0");
    assert!(o.err.contains("null bytes"), "{}", o.err);
    // Scripts are UTF-8. Python would take these comments for the name of another encoding.
    for comment in ["coding: latin-1", "Video encoding: h264 to av1"] {
        let code = format!("#!/usr/bin/env prsh\n# {comment}\nprint(ascii('é'))\n");
        std::fs::write(d.join("named.prsh"), code).unwrap();
        assert_eq!(run_in(&d, &["named.prsh"], "").out, "'\\xe9'\n");
    }
}

/// A file from Windows, with a byte order mark and `\r\n`, means the same as without.
#[test]
fn files_from_windows() {
    let script = "\u{feff}import helper\n\
                  x = \\\n$(echo one)\n\
                  $(printf '[%s]' a \\\n b 'c\nd' @x)\n\
                  $(echo) # alone\n\
                  print(helper.y)\n\
                  $nosuch\n";
    let helper = "\u{feff}y = $(echo two)\n";
    let files = [("s.prsh", script), ("helper.prsh", helper)];
    let files = files.map(|(file, text)| (file, text.replace('\n', "\r\n")));
    let files = files.each_ref().map(|(file, text)| (*file, text.as_str()));
    let o = run_in(&dir_with("windows", &files), &["s.prsh"], "");
    assert_eq!((o.out.as_str(), o.code), ("[a][b][c\nd][one]\ntwo\n", 127));
    let traceback = "line 9, in <module>\n    $nosuch\n";
    assert!(o.err.contains(traceback), "{}", o.err);
}

#[test]
fn trace() {
    let d = dir_with("trace", &[("a.txt", ""), ("b.txt", "")]);
    // Each command after expansion, quoted where needed, with its pipes and redirections. A nested
    // command first, since it runs first. Builtins too.
    let script = "msg = \"it's done\"
$(echo @msg)
$(ls *.txt | grep a > out.txt 2>&1)
x = $(tr a-z A-Z < out.txt 2>> err.txt)
$(cat >> out.txt 2> err.txt <<< @x)
$&(echo $(echo in) '' ~ a=1,b:2+3%./x_y-z).wait()
$(cd .)";
    let o = run_in(&d, &["-x", "-c", script], "");
    let home = d.to_string_lossy();
    assert_eq!(
        (o.err, o.code),
        (
            format!(
                "+ echo 'it'\\''s done'
+ ls a.txt b.txt | grep a > out.txt 2>&1
+ tr a-z A-Z < out.txt 2>> err.txt
+ cat >> out.txt 2> err.txt <<< A.TXT
+ echo in
+ echo in '' {home} a=1,b:2+3%./x_y-z
+ cd .
"
            ),
            0
        )
    );
    // Options come before the rest, apart or together. What follows belongs to the script.
    let o = run_in(&d, &["-x", "-c", "import sys; print(sys.argv)", "-x"], "");
    assert_eq!((o.out.as_str(), o.err.as_str()), ("['-c', '-x']\n", ""));
    let o = run_in(&d, &["-xc", "$ echo @(${1})", "a"], "");
    assert_eq!((o.out.as_str(), o.err.as_str()), ("a\n", "+ echo a\n"));
    let o = run_in(&d, &["-x", "-", "a"], "$(echo @(${0}) @(${1}))");
    assert_eq!((o.out.as_str(), o.err.as_str()), ("- a\n", "+ echo - a\n"));
    // `--norc` goes with them.
    let o = run_in(&d, &["--norc", "-x", "-c", "$(echo ok)"], "");
    assert_eq!(
        (o.out.as_str(), o.err.as_str(), o.code),
        ("ok\n", "+ echo ok\n", 0)
    );
    // In order with Python's own output, even when it's buffered (a pipe).
    let (r, w) = std::io::pipe().unwrap();
    output(
        command(&d, &["-x", "-c", "print('py')\n$(echo sh)"])
            .stdout(w.try_clone().unwrap())
            .stderr(w),
    );
    let both = std::io::read_to_string(r).unwrap();
    assert_eq!(both, "py\n+ echo sh\nsh\n");
    // Without `-x`, nothing.
    assert_eq!(prsh("trace_off", "$(echo off)").err, "");
}

/// With `--norc`, as with `python3 -I`, nothing of `PYTHONPATH` and `~/.local` runs as Python
/// starts.
#[test]
fn norc() {
    let d = dir_with("norc", &[("path/sitecustomize.py", "print('PYTHONPATH')")]);
    let run = |args: &[&str]| {
        let mut c = command(&d, args);
        c.env("PYTHONPATH", d.join("path"));
        output(c.env_remove("PYTHONNOUSERSITE")).out
    };
    let code = "import os, site; d = site.getusersitepackages(); os.makedirs(d)
open(d + '/usercustomize.py', 'w').write('print(\"~/.local\")')";
    assert_eq!(run(&["-c", code]), "PYTHONPATH\n");
    let code = "print('ran')";
    assert_eq!(run(&["-c", code]), "PYTHONPATH\n~/.local\nran\n");
    assert_eq!(run(&["--norc", "-c", code]), "ran\n");
}

/// What `-x` prints, run again, is the same command, whatever its words. `SEED=2 cargo test random`
/// tries others.
#[test]
fn random_traced_commands() {
    let script = r##"
import random
some = random.Random(int(${1}))
characters = " '\"\\$@{}()[]*?~#;&|<>\n=!`^%aé-./1😀"
def word():
    return "".join(some.choice(characters) for _ in range(some.randrange(7)))
for _ in range(300):
    $ sh -c 'cat; printf "<%s>" "$@"' sh @(word() for _ in range(3)) <<< @(word()) | cat
"##;
    let d = dir_with("traced", &[("s.prsh", script)]);
    let seed = std::env::var("SEED").unwrap_or("1".into());
    let first = run_in(&d, &["-x", "s.prsh", &seed], "");
    let again = format!("\n{}", first.err).replace("\n+ ", "\n$ ");
    std::fs::write(d.join("again.prsh"), again).unwrap();
    assert!(first.code == 0 && first.err.lines().count() >= 300);
    assert_eq!(first, run_in(&d, &["-x", "again.prsh"], ""));
}

#[test]
fn prsh_modules() {
    let files = [
        (
            "helper.prsh",
            "def hi(name):\n    return $(echo hi @name)\n\ndef fails():\n    $false\n",
        ),
        ("both.py", "which = 'py'\n"),
        ("both.prsh", "which = 'prsh'\n"),
        ("broken.prsh", "x = 1\n$(echo a && echo b)\n"),
        (
            "s.prsh",
            "import helper, both\nprint(helper.hi('you'), both.which)\nhelper.fails()\n",
        ),
    ];
    let d = dir_with("modules", &files);
    // `import` finds `.prsh` files, after `.py` ones. Tracebacks show the module's lines.
    let o = run_in(&d, &["s.prsh"], "");
    assert_eq!((o.out.as_str(), o.code), ("hi you py\n", 1));
    assert!(
        o.err
            .contains("helper.prsh\", line 5, in fails\n    $false\n"),
        "{}",
        o.err
    );
    // Also in a folder of `PYTHONPATH`, which Python has looked through before.
    let code = "import helper; print(helper.hi('me'))";
    let o = output(command(&dir("no_module"), &["-c", code]).env("PYTHONPATH", &d));
    assert_eq!((o.out.as_str(), o.err.as_str()), ("hi me\n", ""));
    let o = run_in(&d, &["-c", "import broken"], "");
    assert!(o.err.contains("broken.prsh\", line 2") && o.err.contains("&& is not supported"));
    assert_eq!(o.err.matches("File \"").count(), 2, "{}", o.err); // no line of Python's own imports
    // Their translation isn't cached: a newer prsh may translate them differently.
    let cached: Vec<_> = std::fs::read_dir(d.join("__pycache__"))
        .unwrap()
        .flatten()
        .collect();
    assert!(
        cached
            .iter()
            .all(|f| f.file_name().to_string_lossy().starts_with("both."))
    );
}

/// pytest and others read a module's file as Python when its loader is Python's own for `.py` files.
#[test]
fn a_module_is_no_python_file() {
    let d = dir_with("loader", &[("m.prsh", "x = $(echo a)\n")]);
    let code = "\
import importlib.machinery, m
print(m.x, isinstance(m.__loader__, importlib.machinery.SourceFileLoader))";
    let o = run_in(&d, &["-c", code], "");
    assert_eq!((o.out.as_str(), o.code), ("a False\n", 0), "{o:?}");
}

/// A script `copy.prsh` isn't run for Python's `copy`, which other modules import, and Python itself
/// to show a traceback.
#[test]
fn a_script_named_as_a_python_module() {
    for (code, out) in [("import copy; print(copy.copy(1))", "1\n"), ("1 / 0", "")] {
        let files = [
            ("copy.prsh", "$ echo copies everything\n"),
            ("s.prsh", code),
        ];
        let o = run_in(&dir_with("python_names", &files), &["s.prsh"], "");
        assert_eq!(o.out, out, "{code}: {}", o.err);
    }
}

/// `importlib.reload` takes a module as it is now, and its tracebacks show the new lines.
#[test]
fn reloading_a_module() {
    let code = "\
import importlib, traceback
open('m.prsh', 'w').write('def f(): return $(echo old)')
import m; print(m.f())
open('m.prsh', 'w').write('def f(): return $(echo new)\\ndef g():\\n    $ false')
importlib.reload(m); print(m.f())
try: m.g()
except ShellError: print(traceback.format_exc())
";
    let o = prsh("reload", code);
    assert!(o.out.starts_with("old\nnew\n"), "{o:?}");
    assert!(o.out.contains("line 3, in g\n    $ false\n"), "{o:?}");
}

/// Python's debugger shows a script's own lines, and steps over commands.
#[test]
fn the_debugger() {
    let script = "x = $(echo in)\nbreakpoint()\ny = $(echo out)\nprint(x, y)\n";
    let d = dir_with("debugger", &[("s.prsh", script)]);
    let o = run_in(&d, &["s.prsh"], "p x\nnext\nnext\np y\ncontinue\n");
    assert_eq!((o.err.as_str(), o.code), ("", 0), "{o:?}");
    let mut left = o.out.as_str();
    for line in ["'in'\n", "-> y = $(echo out)\n", "'out'\n", "in out\n"] {
        let at = left.find(line).unwrap_or_else(|| panic!("{line:?}: {o:?}"));
        left = &left[at + line.len()..];
    }
}

#[test]
fn check_and_translate() {
    let files = [
        ("ok.prsh", "for s in ['a']:\n    $(touch @s)\n"),
        ("bad.prsh", "x = 1\n$(echo hi && echo no)\n"),
        ("py.prsh", "if True\n    pass\n"),
    ];
    let d = dir_with("check", &files);
    // Nothing runs.
    let o = run_in(&d, &["--check", "ok.prsh"], "");
    assert_eq!((o.out.as_str(), o.err.as_str(), o.code), ("", "", 0));
    assert!(!d.join("a").exists());
    // prsh's errors and Python's, with the file and line.
    let o = run_in(&d, &["--check", "ok.prsh", "bad.prsh", "py.prsh"], "");
    assert_eq!(o.code, 1);
    assert!(o.err.contains("\"bad.prsh\", line 2") && o.err.contains("&& is not supported"));
    assert!(o.err.contains("\"py.prsh\", line 1") && o.err.contains("expected ':'"));
    // The Python it becomes, line for line, for linters.
    let o = run_in(&d, &["--translate", "ok.prsh"], "");
    assert_eq!(
        o.out,
        "for s in ['a']:\n    __prsh_sh__(\"\", \"touch @s\", s)\n"
    );
    assert_eq!(run_in(&d, &["--check"], "").code, 2);
}

/// `--translate` into a reader that stops early (`| head`) stops quietly.
#[test]
fn translate_into_a_closed_pipe() {
    let script = "$(echo hi)\n".repeat(20000);
    let d = dir_with("translate_pipe", &[("big.prsh", &script)]);
    let o = output(command(&d, &["--translate", "big.prsh"]).stdout(closed_pipe()));
    assert_eq!((o.err.as_str(), o.code), ("", 0));
}

/// `--help` and `--version` whose reader is gone (`prsh --help | true`) stop quietly.
#[test]
fn help_into_a_closed_pipe() {
    for option in ["--help", "--version"] {
        let o = output(command(&dir("help"), &[option]).stdout(closed_pipe()));
        assert_eq!((o.err.as_str(), o.code), ("", 0), "{option}");
    }
}

/// The examples, completion files included, stay valid prsh, as do those of the README.
#[test]
fn examples_are_valid() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut args = vec!["--check".to_string()];
    for d in ["examples", "examples/completions"] {
        for e in std::fs::read_dir(root.join(d)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "prsh") {
                args.push(p.to_string_lossy().into_owned());
            }
        }
    }
    assert!(args.len() > 40);
    let d = dir("examples");
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    let blocks = readme.split("```python\n").skip(1);
    assert!(blocks.clone().count() > 3);
    for (i, block) in blocks.enumerate() {
        let code = block.split("```").next().unwrap();
        // A block in a list is indented.
        let indent = code.len() - code.trim_start().len();
        let lines = code.lines().map(|l| l.get(indent..).unwrap_or(""));
        let code = lines.collect::<Vec<_>>().join("\n");
        args.push(format!("README-{i}.prsh"));
        std::fs::write(d.join(args.last().unwrap()), code).unwrap();
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let o = run_in(&d, &args, "");
    assert_eq!((o.err.as_str(), o.code), ("", 0));
}

/// Run without `-i`, the tutor says how to start it, and deletes its folder.
#[test]
fn tutor_needs_the_interactive_shell() {
    let d = dir("tutor");
    let tutor = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/tutor.prsh");
    let o = output(command(&d, &[tutor]).env("TMPDIR", &d));
    let how = "The tutor runs in the interactive shell: prsh -i tutor.prsh\n";
    assert_eq!((o.out.as_str(), o.code), (how, 0));
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
}

/// examples/README.md lists the programs linked to each shared completion file, and every link.
/// A listed program's file is the same as the shared one: a link to it here, a copy in the crate
/// (`cargo package` follows links).
#[test]
fn completion_links_are_listed() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/completions");
    let file = |name: &str| {
        std::fs::read(folder.join(format!("{name}.prsh")))
            .unwrap_or_else(|e| panic!("{name}.prsh: {e}"))
    };
    // "- [ls](completions/ls.prsh): awk, b2sum, ..."
    let readme = std::fs::read_to_string(folder.join("../README.md")).unwrap();
    let mut listed = std::collections::BTreeSet::new();
    for line in readme.lines() {
        let Some((_, rest)) = line
            .strip_prefix("- [")
            .and_then(|l| l.split_once("](completions/"))
        else {
            continue;
        };
        let (shared, names) = rest.split_once(".prsh): ").unwrap();
        for name in names.split(", ") {
            assert!(file(name) == file(shared), "{name} isn't {shared}");
            listed.insert(name.to_string());
        }
    }
    assert!(listed.len() > 100);
    for e in std::fs::read_dir(&folder).unwrap() {
        let p = e.unwrap().path();
        if let Ok(target) = std::fs::read_link(&p) {
            let name = p.file_stem().unwrap().to_string_lossy();
            assert!(listed.contains(&*name), "{name} isn't listed");
            assert!(
                !target.to_string_lossy().contains('/'),
                "{name}: not in its folder"
            );
        }
    }
}

#[test]
fn bytes_that_are_not_utf8_survive() {
    ok(
        "bytes",
        "x = $(printf 'a\\377b')\n$(printf %s @x | od -An -tx1)",
        " 61 ff 62\n",
    );
}

#[test]
fn nesting() {
    ok(
        "nesting",
        "$(printf '[%s]' @([s.upper() for s in $(printf 'a\\nb').splitlines()]) $(printf '%s' @($(echo deep))))",
        "[A][B][deep]",
    );
    ok("nested_word", "print($(echo $pwd) == $pwd)", "True\n");
}

/// Many threads at once, each with commands of every kind: all get their own output and failures.
#[test]
fn threads_at_once() {
    let code = r#"
import os
from concurrent.futures import ThreadPoolExecutor
def work(n):
    text = f"text {n}"
    for i in range(12):
        assert $(echo @text) == text
        assert $(printf '%s\n' @text b | grep b | tr b x) == "x"
        assert $(cat <<< @(text * 9000)) == text * 9000
        assert [line for line in $|(seq 300)] == [str(k) for k in range(1, 301)]
        for line in $|(yes @text):
            assert line == text
            break
        assert $?(test @i -lt 6) == (i < 6)
        job = $&(true)
        job.wait()
        assert not job.running
        try:
            x = $(sh -c @(f"echo out {n}; exit {i + 1}"))
        except ShellError as e:
            assert (e.out, e.code) == (f"out {n}", i + 1)
        else:
            assert False
with ThreadPoolExecutor(16) as pool:
    list(pool.map(work, range(16)))
print("open files:", len(os.listdir("/proc/self/fd")))
print("children:", open(f"/proc/self/task/{os.getpid()}/children").read())
"#;
    let o = prsh("threads", code);
    // stdin, stdout, stderr, and the folder being listed.
    assert_eq!(
        (o.out.as_str(), o.err.as_str()),
        ("open files: 4\nchildren: \n", "")
    );
}

/// Threads that each wait for a failing job of their own.
#[test]
fn failing_jobs_in_threads() {
    let code = "
from concurrent.futures import ThreadPoolExecutor
def run(n):
    job = $&(sh -c 'exit 3')
    try:
        job.wait()
    except ShellError as e:
        return e.code
with ThreadPoolExecutor(8) as pool:
    print(set(pool.map(run, range(1000))))
";
    let mut c = Command::new("timeout");
    c.args(["20", env!("CARGO_BIN_EXE_prsh"), "-c", code]);
    let o = output(&mut c);
    assert_eq!((o.out.as_str(), o.code), ("{3}\n", 0), "{}", o.err);
}

/// A thread looks at a job right as its end is seen by the thread that waits for it, which strace
/// makes slow to go on. The wait still gives the failure.
#[test]
fn a_failing_job_looked_at_by_another_thread() {
    let code = "
import threading
job = $&(sh -c 'sleep 0.2; exit 3')
threading.Timer(0.5, lambda: print(job.running)).start()
try:
    job.wait()
except ShellError as e:
    print(e.code)
";
    let mut c = Command::new("strace");
    c.args("-qqq -o trace -e inject=wait4,waitid:delay_exit=600ms".split(' '));
    c.args([env!("CARGO_BIN_EXE_prsh"), "-c", code]);
    let o = output(c.current_dir(dir("job_looked_at")));
    assert_eq!(o.out, "False\n3\n", "{}", o.err);
}

/// Ctrl-C stops the wait for a value, also when the command has ended and only a process that it
/// left behind holds its output open.
#[test]
fn ctrl_c_with_a_process_left_behind() {
    let code = "
import os, signal, threading, time
threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()
start = time.time()
try:
    x = $(sh -c 'sleep 3 & echo hi')
except KeyboardInterrupt:
    print('stopped', time.time() - start < 2)
";
    ok("left_behind", code, "stopped True\n");
}

/// The same when the command ends of this Ctrl-C, a moment later. What it left ignores it.
#[test]
fn a_ctrl_c_that_ends_the_command() {
    let code = "x = $(sh -c 'trap \"sleep 0.3; exit 1\" INT
        sleep 4 2> /dev/null &
        sleep 0.3; kill -INT 0; wait')";
    let mut c = command(&dir("ends_of_ctrl_c"), &["-c", code]);
    let start = Instant::now();
    let o = output(c.process_group(0));
    let waited = start.elapsed();
    assert_eq!((o.err.as_str(), o.code), ("", 130));
    assert!(waited < Duration::from_secs(2), "{waited:?}");
}

/// A wait costs nothing: prsh sleeps until the command writes or ends, and doesn't look regularly.
#[test]
fn waiting_costs_nothing() {
    let code = "
def woken():
    status = open('/proc/self/status').read()
    return int(status.split('\\nvoluntary_ctxt_switches:')[1].split()[0])
before = woken()
$!(sh -c 'exec >&-; sleep 1')
print(woken() - before < 9)
";
    ok("waiting", code, "True\n");
}

/// `job.kill()` once the command has ended doesn't end what it left behind, whatever looked at the
/// job before.
#[test]
fn kill_after_the_end() {
    let code = "\
import os, signal, time
def state(pid): return open(f'/proc/{pid}/stat').read().rsplit(')', 1)[1].split()[0]
j = $&(sh -c 'sleep 30 & echo $! > pid')
while state(j.pid) != 'Z': time.sleep(0.01)
j.kill()
time.sleep(0.2)
left = int(open('pid').read())
print(state(left))
os.kill(left, signal.SIGTERM)";
    ok("kill_after_the_end", code, "S\n");
}

/// `<<<` ends the text with a newline, but doesn't add one to a text that has it, such as a file's.
#[test]
fn a_here_string_that_ends_its_line() {
    let code = "print($(wc -l <<< @('a\\nb')), $(wc -l <<< @('a\\nb\\n')))";
    ok("here_string", code, "2 2\n");
}

/// The errors of what one tries first in a command say what to write.
#[test]
fn errors_say_what_to_write() {
    for (code, msg) in [
        ("$ grep = f.ini", " (else quote the =)\n"),
        ("$ echo @len(x)", "put the whole in $(...) or @(...), "),
        ("x = [1]\n$ echo @x[0]", " or @(x[0]) for an item\n"),
        (
            "$ echo hi $user",
            ": user (a variable is @user or ${user})\n",
        ),
    ] {
        let o = prsh("what_to_write", code);
        assert!(o.code != 0 && o.err.contains(msg), "{code}: {}", o.err);
    }
}

/// A script's background command doesn't read what the script does, as in bash.
#[test]
fn stdin_of_a_background_command() {
    let code = "job = $&(cat)\njob.wait()\nprint(input())";
    let o = run_in(&dir("background_stdin"), &["-c", code], "mine\n");
    assert_eq!((o.out.as_str(), o.code), ("mine\n", 0), "{}", o.err);
}

/// `${PWD}` is the current folder, whatever the program that started prsh left there. `env -C`,
/// `make -C` and cron don't set it.
#[test]
fn pwd_at_the_start() {
    let d = dir("pwd");
    for pwd in [Some("/"), None] {
        let mut c = command(&d, &["-c", "import os; print(${PWD} == os.getcwd())"]);
        match pwd {
            Some(pwd) => c.env("PWD", pwd),
            None => c.env_remove("PWD"),
        };
        assert_eq!(output(&mut c).out, "True\n", "{pwd:?}");
    }
}

/// `exit("message")` goes through Python's `sys.stderr`, after what is still in it.
#[test]
fn a_message_at_the_exit() {
    let code = "import sys; print('checking...', end=' ', file=sys.stderr); exit('failed')";
    let o = prsh("exit_message", code);
    assert_eq!((o.err.as_str(), o.code), ("checking... failed\n", 1));
}

/// The `:` of a lambda in another's parameters doesn't start a block either.
#[test]
fn a_lambda_in_a_lambda() {
    let code = "f = lambda g=lambda: 1: $(echo x)\nprint(repr(f()))";
    ok("nested_lambda", code, "'x'\n");
}

/// A script in a folder whose name isn't UTF-8 still finds the modules next to it, and itself.
#[test]
fn a_folder_that_is_not_utf8() {
    let d = dir("not_utf8").join(OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir(&d).unwrap();
    std::fs::write(d.join("mine.py"), "").unwrap();
    let script = "import mine, os; print(os.path.exists(__file__))";
    std::fs::write(d.join("s.prsh"), script).unwrap();
    let o = output(&mut command(&d, &["s.prsh"]));
    assert_eq!((o.out.as_str(), o.code), ("True\n", 0), "{}", o.err);
}

/// A line too big for memory is an error, as such a value is.
#[test]
fn a_line_too_big_for_memory() {
    let code = "import resource\nresource.setrlimit(resource.RLIMIT_AS, (400 << 20, -1))\n\
                for line in $|(cat /dev/zero): print(line)";
    fails("big_line", code, 1, "MemoryError\n");
}

/// A script that fills the memory it may use ends, as in Python.
#[test]
fn a_script_that_fills_memory() {
    let code = "import resource, signal\nsignal.alarm(20)\n\
                resource.setrlimit(resource.RLIMIT_AS, (400 << 20, -1))\n\
                x = []\nwhile True: x.append(bytes(100))";
    let o = prsh("fills_memory", code);
    assert_ne!(o.code, 128 + libc::SIGALRM, "it still ran after 20 seconds");
}

/// Tab after `kill` lists the user's processes, also when one ends meanwhile.
#[test]
fn completing_kill() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/completions");
    let code = format!(
        "
import os, sys
sys.path.insert(0, {folder:?})
import kill
listed = os.listdir('/proc') + ['4194305']  # no process has that number
os.listdir = lambda folder: listed
found = kill.complete(['kill', ''])
print(str(os.getpid()) in found, '4194305' in found, 'self' in found)"
    );
    ok("kill", &code, "True False False\n");
}

/// A script found in `PATH` whose `#!` program doesn't exist says so, as one given by its path does.
#[test]
fn a_missing_interpreter_on_the_path() {
    let d = dir_with("badbang", &[("bin/tool", "#!/no/such/shell\n")]);
    std::fs::set_permissions(d.join("bin/tool"), PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        d.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let o = output(command(&d, &["-c", "$tool"]).env("PATH", path));
    assert_eq!(o.code, 126, "{}", o.err);
    assert!(o.err.contains("#! line"), "{}", o.err);
}

/// A job that SIGINT ended failed, like any other: nobody pressed Ctrl-C.
#[test]
fn a_job_ended_by_sigint() {
    let code = "
job = $&(sleep 30)
$(kill -INT @(job.pid))
try:
    job.wait()
except ShellError as e:
    print(e.code)
print('after')";
    ok("job_sigint", code, "130\nafter\n");
}

/// When something else took a command's exit status, it isn't a success.
#[test]
fn a_lost_exit_status() {
    let code = "
import signal
signal.signal(signal.SIGCHLD, signal.SIG_IGN)  # the kernel then drops them
print($?(false))
$(false)
print('not reached')";
    let o = prsh("lost_status", code);
    assert_eq!(o.out, "False\n");
    assert_ne!(o.code, 0);
}

/// A file's name can't give orders to the terminal through `-x` or an error, as through Tab.
#[test]
fn control_characters_in_messages() {
    let d = dir_with("control", &[("x\x1b]0;title\x07", "")]);
    let missing = "import os\n$(cat < @(os.listdir()[0] + '/y'))";
    for code in ["$(true x*)", "$(false x*)", missing] {
        let o = run_in(&d, &["-x", "-c", code], "");
        assert!(o.err.contains("title"), "{:?}", o.err);
        assert!(!o.err.contains(['\x1b', '\x07']), "{:?}", o.err);
    }
}

/// `examples/backup.prsh` deletes old archives of its folder only, not those of `notes-old` after a
/// backup of `notes`, nor the one it just made.
#[test]
fn backup_example() {
    let d = dir_with("backup", &[("notes/a", "")]);
    std::fs::create_dir(d.join("backups")).unwrap();
    for i in 1..=6 {
        for name in ["notes", "notes-old"] {
            let file = format!("backups/{name}-2020010{i}-000000.tar.gz");
            std::fs::write(d.join(file), "").unwrap();
        }
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/backup.prsh");
    let o = run_in(&d, &[script, "notes"], "");
    assert_eq!(o.code, 0, "{}", o.err);
    let files = std::fs::read_dir(d.join("backups")).unwrap();
    let mut files: Vec<_> = files
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files.len(), 11, "{files:?}");
    assert!(
        files[4].starts_with("notes-2") && !files[4].contains("-2020"),
        "{files:?}"
    );
}

/// `examples/disk-usage.prsh` shows what `du` could read, also when a folder is private.
#[test]
fn disk_usage_example() {
    let d = dir_with("disk_usage", &[("private/a", ""), ("open/b", "")]);
    std::fs::set_permissions(d.join("private"), PermissionsExt::from_mode(0o000)).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/disk-usage.prsh");
    let o = run_in(&d, &[script], "");
    std::fs::set_permissions(d.join("private"), PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(o.code, 0, "{}", o.err);
    assert!(o.out.contains("open"), "{}", o.out);
}

/// `examples/completions/env.prsh` leaves a program's path (`env ./ru`) to Tab, which lists files.
#[test]
fn completing_env() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/completions");
    let code = format!(
        "
import sys
sys.path.insert(0, {folder:?})
import env
env.prsh_complete = lambda words: None if '/' in words[-1] else ['ls']
print(env.complete(['env', './ru']), 'HOME=' in env.complete(['env', '']))"
    );
    ok("completing_env", &code, "None True\n");
}

/// `$(exit)` leaves as Python's `exit()` does: with a status, also inside a function, and with the
/// exit handlers run.
#[test]
fn exit_builtin() {
    let bye = "import atexit\natexit.register(print, 'bye')\n";
    for (line, code) in [
        ("$exit", 0),
        ("$(exit)", 0),
        ("$(exit 3)", 3),
        ("def f(n): $(exit @n)\nf(4)", 4),
        ("x = $(exit 5)", 5),
        ("$?(exit 6)", 6),
        ("try: $(exit 7)\nexcept Exception: print('caught')", 7),
    ] {
        let o = prsh(
            "exit_builtin",
            &format!("{bye}{line}\nprint('not reached')"),
        );
        assert_eq!(
            (o.out.as_str(), o.code),
            ("bye\n", code),
            "{line}: {}",
            o.err
        );
        assert_eq!(o.err, "", "{line}");
    }
    for line in ["$(exit now)", "$(exit 1 2)"] {
        fails("exit_wrong", line, 1, "exit: takes one number, or nothing");
    }
    fails(
        "exit_piped",
        "$(true | exit)",
        1,
        "exit can't be used in a pipeline",
    );
}
