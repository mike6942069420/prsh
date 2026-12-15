//! Runs the real binary on scripts and checks stdout, stderr and the exit code.

use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Out {
    out: String,
    err: String,
    code: i32,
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

fn run_in(d: &PathBuf, args: &[&str], stdin: &str) -> Out {
    let mut child = Command::new(env!("CARGO_BIN_EXE_prsh"))
        .args(args)
        .current_dir(d)
        .env("HOME", d)
        .env_remove("FOO")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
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

#[test]
fn plain_python_runs_unchanged() {
    let code = r#"
class M:
    def __matmul__(self, o): return "matmul"
def deco(f): return lambda: "decorated " + f()
@deco
def f(): return "$(not a command)"   # $(neither)
x = {"a": [1, 2]}
w = 4
print(f(), M() @ M(), f"{x['a'][0]:>{w}}|", f"$w{w}", '${HOME}', """$ls
@x""", sep="\n")
"#;
    ok(
        "python",
        code,
        "decorated $(not a command)\nmatmul\n   1|\n$w4\n${HOME}\n$ls\n@x\n",
    );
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
$(printf '[%s]' a @none @star)
"#;
    // An empty list gives no argument; a value is never a glob.
    ok(
        "values",
        code,
        "[3][a b][c][d][e/f][6][x3y][only]\n<z>[a][*]",
    );
    fails("none", "x = None\n$(echo @x)", 1, "None can't be used");
}

#[test]
fn glued_list_is_an_error() {
    let o = prsh("glued_list2", "x = [1]\n$(echo \"a@(x)\")");
    assert_eq!(o.code, 1);
    assert!(o.err.contains("a list must be a whole word"), "{}", o.err);
}

#[test]
fn no_word_splitting() {
    let d = dir("splitting");
    std::fs::write(d.join("my file"), "content").unwrap();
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
$(printf '[%s]' 'lit @n ${HOME} $(x)' "dq @(n) @n me@n.com" a\ b "\$\@\"\\" "\x" ssh@host x$y nix#pkg @n)"#,
        r#"[lit @n ${HOME} $(x)][dq 1 @n me@n.com][a b][$@"\][\x][ssh@host][x$y][nix#pkg][1]"#,
    );
    ok("continuation", "$(printf '[%s]' a\\\n  b)", "[a][b]");
    ok(
        "multiline",
        "$(printf '[%s]'\n   a # comment\n   b)\nprint()\nprint('line', __import__('inspect').currentframe().f_lineno)",
        "[a][b]\nline 5\n",
    );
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
    fails("no_del", "del ${HOME}", 1, "can't delete item");
}

#[test]
fn globs_and_tilde() {
    let d = dir("globs");
    for f in [
        "b.txt",
        "a.txt",
        ".hidden.txt",
        "sub/c.txt",
        "sub/deep/d.txt",
    ] {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), "").unwrap();
    }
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
big = "x" * 2_000_000
print(len($(cat <<< @big)))
name = "g"
$(echo via-slot > @name)
print($(cat g))
$(sh -c 'echo o; echo e >&2' 2>&1 > "a file")
print(repr($(cat "a file")))
print($(od -An -tx1 <<< @(b"\xff")).split())
"#;
    ok(
        "pipes",
        code,
        "a\nb\ny\n'one\\ntwo'\n'err\\nerr2'\n'out\\nerr'\n'y\\nz'\n2000000\nvia-slot\n'o\\ne'\n['ff', '0a']\n",
    );
}

#[test]
fn reader_that_stops_early_is_not_a_failure() {
    // `prsh s.prsh | head`, with `head` already gone: like bash, the command ends and the script
    // goes on.
    let mut child = Command::new(env!("CARGO_BIN_EXE_prsh"))
        .args([
            "-c",
            "$(seq 100000)\nimport sys; print('after', file=sys.stderr)",
        ])
        .env("HOME", dir("early_reader"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let o = child.wait_with_output().unwrap();
    assert_eq!(
        (String::from_utf8_lossy(&o.stderr).as_ref(), o.status.code()),
        ("after\n", Some(0))
    );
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

#[test]
fn an_ignored_sigchld_is_not_inherited() {
    // With SIGCHLD ignored, the kernel drops exit statuses: a failure would look like success.
    use std::os::unix::process::CommandExt;
    let d = dir("sigchld");
    let code = "$(grep -E '^SigIgn' /proc/self/status)\n$(false)";
    let mut c = Command::new(env!("CARGO_BIN_EXE_prsh"));
    c.args(["-c", code]).current_dir(&d).env("HOME", &d);
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        });
    }
    let o = c.output().unwrap();
    assert_eq!(
        (String::from_utf8_lossy(&o.stdout).as_ref(), o.status.code()),
        ("SigIgn:\t0000000000000000\n", Some(1)),
        "{}",
        String::from_utf8_lossy(&o.stderr)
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
for cmd in (["nosuchcmd_xyz"], ["./f"], ["sh", "-c", "kill -9 $$"]):
    try:
        $(@cmd)
    except ShellError as e:
        print(e.code, e)
try:
    $(cat < missing_xyz)
except ShellError as e:
    print(e.code, e)
$(cd /nonexistent_dir_xyz)
"#;
    let d = dir("failures");
    std::fs::write(d.join("f"), "").unwrap();
    let o = run_in(&d, &["-c", code], "");
    let expected = "1 ['grep', '-q', 'nothing', '/dev/null'] None\n\
                    3 'partial'\n\
                    pipefail 1 ['false']\n\
                    127 command not found: nosuchcmd_xyz\n\
                    126 permission denied: ./f\n\
                    137 'sh -c kill -9 $$' was killed by signal 9 (Killed)\n\
                    1 cat: missing_xyz: No such file or directory (os error 2)\n";
    assert_eq!(o.out, expected, "{}", o.err);
    assert_eq!(o.code, 1);
    assert!(o.err.contains("cd: /nonexistent_dir_xyz"), "{}", o.err);
}

#[test]
fn exit_codes() {
    fails(
        "uncaught_shell_error",
        "print('x')\n$(sh -c 'exit 7')",
        7,
        "exited with status 7",
    );
    fails("python_error", "1/0", 1, "ZeroDivisionError");
    // The README's way to allow a failure.
    ok(
        "suppress",
        "from contextlib import suppress\nwith suppress(ShellError): $false\nprint('on')",
        "on\n",
    );
    fails(
        "cd_missing",
        "$(cd /nope_xyz)",
        1,
        "cd: /nope_xyz: No such file",
    );
    fails(
        "input_missing",
        "$(cat < nofile)",
        1,
        "cat: nofile: No such file",
    );
    ok("unicode", "print($(echo héllo wörld))", "héllo wörld\n");
    fails("sys_exit", "import sys; sys.exit(5)", 5, "");
    fails("exit_message", "exit('bye')", 1, "bye");
    ok("exit_zero", "print('a'); exit()\nprint('b')", "a\n");
    // Ctrl-C (here a command killed by SIGINT): nothing printed, and prsh dies of SIGINT too.
    let o = prsh("sigint", "$(sh -c 'kill -INT $$')\nprint('not reached')");
    assert_eq!((o.out.as_str(), o.err.as_str(), o.code), ("", "", 130));
    let o = prsh(
        "sigint_caught",
        "try:\n    $(sh -c 'kill -INT $$')\nexcept KeyboardInterrupt:\n    print('caught')",
    );
    assert_eq!((o.out.as_str(), o.code), ("caught\n", 0));
}

#[test]
fn syntax_errors_show_the_users_line() {
    for (code, msg) in [
        ("$(ls; pwd)", "; is not supported"),
        ("$(make && run)", "&& is not supported"),
        ("$(a || b)", "|| is not supported"),
        ("$(cat << EOF)", "<< is not supported"),
        ("$ ls", "expected a command after $"),
        ("$()", "empty command"),
        ("x = $(sleep 1 &)", "& is only allowed"),
        ("$(echo 'open)", "missing ' to close"),
        ("${}", "expected ${NAME}"),
        ("x = 1\ny = $(ls) +", "y = $(ls) +"),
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
    // The same for a syntax error (Python reads the line from the file); on a line the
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
    $jobs
except ShellError as e:
    print(e)
$(sleep 0.1 &)
"#;
    let o = run_in(&d, &["-c", code], "");
    assert_eq!(o.code, 0, "{}", o.err);
    // No `[1] <pid>` for the background command: job numbers are for the interactive shell.
    assert_eq!(
        o.out,
        "sub True True\nTrue\nTrue\ncd can't be used in a pipeline\njobs: no job control outside the interactive shell\n"
    );
}

#[test]
fn script_files_stdin_and_imports() {
    let d = dir("files");
    std::fs::write(d.join("helper.py"), "def hi(): return 'hi from module'\n").unwrap();
    std::fs::write(
        d.join("s.prsh"),
        "#!/usr/bin/env prsh\nimport helper, os\nprint(helper.hi(), __name__, os.path.basename(__file__), ${1})\n$(cd /)\n$false\n",
    )
    .unwrap();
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
    // Help is an answer (stdout, 0); a wrong command line is an error that says what's wrong.
    let o = run_in(&d, &["--help"], "");
    assert!(
        o.out.starts_with("usage: prsh ") && o.code == 0,
        "{}",
        o.out
    );
    let o = run_in(&d, &["--version"], "");
    assert_eq!(o.out, format!("prsh {}\n", env!("CARGO_PKG_VERSION")));
    for (args, msg) in [
        (&["-x"][..], "prsh: unknown option -x\nusage: "),
        (&["-c"], "prsh: -c needs CODE\nusage: "),
        (&["--check"], "prsh: --check needs FILEs\nusage: "),
        (&["missing.prsh"], "prsh: missing.prsh: No such file"),
    ] {
        let o = run_in(&d, args, "");
        assert!(o.code == 2 && o.err.starts_with(msg), "{args:?}: {}", o.err);
    }
}

#[test]
fn prsh_modules() {
    let d = dir("modules");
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
    for (name, text) in files {
        std::fs::write(d.join(name), text).unwrap();
    }
    // `import` finds `.prsh` files, after `.py` ones; tracebacks show the module's lines.
    let o = run_in(&d, &["s.prsh"], "");
    assert_eq!((o.out.as_str(), o.code), ("hi you py\n", 1));
    assert!(
        o.err
            .contains("helper.prsh\", line 5, in fails\n    $false\n"),
        "{}",
        o.err
    );
    let o = run_in(&d, &["-c", "import broken"], "");
    assert!(o.err.contains("broken.prsh\", line 2") && o.err.contains("&& is not supported"));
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

#[test]
fn check_and_translate() {
    let d = dir("check");
    std::fs::write(d.join("ok.prsh"), "for s in ['a']:\n    $(touch @s)\n").unwrap();
    std::fs::write(d.join("bad.prsh"), "x = 1\n$(echo hi && echo no)\n").unwrap();
    std::fs::write(d.join("py.prsh"), "if True\n    pass\n").unwrap();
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
        "for s in ['a']:\n    __prsh_sh__(0, \"touch @s\", s)\n"
    );
    assert_eq!(run_in(&d, &["--check"], "").code, 2);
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
}
