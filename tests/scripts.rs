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

/// The error of a long command is cut, on a character: `é` is two bytes.
#[test]
fn long_failed_commands() {
    let a = "a".repeat(110);
    fails(
        "long",
        &format!("$(false {a}{})", "é".repeat(10)),
        1,
        &format!("ShellError: 'false {a}...' exited with status 1"),
    );
}

/// A script's background commands are collected once they end: none stays a zombie.
#[test]
fn background_commands_are_collected() {
    let code = r#"
import os, time
for _ in range(3):
    $(true &)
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

/// `$(cmd &)` gives the job: its pid, whether it runs, `wait()` and `kill()`.
#[test]
fn background_jobs() {
    let code = r#"
import os, signal, threading, time
j = $(sh -c 'echo $$ > pid; exit 3' &)
time.sleep(0.3)
$(true)  # collects it: its status is kept for wait()
print(j.running, open("pid").read().strip() == str(j.pid), repr(j) == f"<job {j.pid}>")
for _ in range(2):
    try:
        j.wait()
    except ShellError as e:
        print("failed", e.code, e.cmd)
# A pipeline's pid is its last command's.
j = $(sleep 0.3 | sh -c 'echo $$ > pid' &)
print(j.running)
j.wait()
print(j.running, open("pid").read().strip() == str(j.pid))
# kill() stops every command, also one that is stopped.
j = $(sleep 30 | sleep 31 &)
j.kill()
try:
    j.wait()
except ShellError as e:
    print("killed", e.code)
j = $(sleep 30 &)
os.kill(j.pid, signal.SIGSTOP)
while open(f"/proc/{j.pid}/stat").read().rsplit(")", 1)[1].split()[0] != "T":
    time.sleep(0.01)
j.kill()
try:
    j.wait()
except ShellError as e:
    print("killed", e.code)
# Ctrl-C stops wait(), not the job.
j = $(sleep 30 &)
threading.Timer(0.2, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    j.wait()
except KeyboardInterrupt:
    print("interrupted", j.running)
j.kill()
# Several at once.
jobs = [$(sh -c @("exit " + str(n)) &) for n in [0, 0, 2]]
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

/// `$(cmd |)` gives its output's lines as they come, and never outlives its loop.
#[test]
fn streams() {
    let code = r#"
import os, signal, threading, time
# Without "\n" or "\r\n"; a lone "\r" stays, blank lines too, and a last one without "\n".
print([l for l in $(printf 'a\nb\r\nx\ry\n\n\nlast' |)])
# Each line as it comes.
t = time.monotonic()
for l in $(sh -c 'echo first; sleep 1; echo second' |):
    print(l, time.monotonic() - t < 0.8)
# Decoded as $(...) does: bytes that aren't UTF-8 survive.
for l in $(printf 'a\377b\n' |):
    $(printf %s @l | od -An -tx1)
# It starts at once.
lines = $(sh -c 'touch started; echo x' |)
time.sleep(0.3)
print(os.path.exists("started"))
# A failure raises after the last line, pipefail included.
try:
    for l in $(sh -c 'echo a; exit 3' |):
        print(l)
except ShellError as e:
    print("failed", e.code)
try:
    for l in $(false | echo b |):
        print(l)
except ShellError as e:
    print("failed", e.code, e.cmd)
# Its stdin is empty, unless redirected.
for l in $(cat |):
    print("read", l)
for l in $(cat < /dev/stdin |):
    print("redirected", l)
# Left early, it ends and is waited for: SIGTERM to each command of the pipeline.
for l in $(sh -c 'trap "sleep 0.3; touch ended1; exit" TERM; echo a; while :; do sleep 0.1; done' | sh -c 'trap "sleep 0.3; touch ended2; exit" TERM; cat' |):
    break
print(os.path.exists("ended1"), os.path.exists("ended2"))
# One that ignores SIGTERM ends at its next write.
t = time.monotonic()
for l in $(sh -c 'trap "" TERM; while :; do echo x; sleep 0.2; done' |):
    break
print("ignored", time.monotonic() - t < 1)
# So does its value going away.
lines = $(sh -c 'trap "touch ended3; exit" TERM; echo ready; while :; do sleep 0.1; done' |)
next(lines)
lines = None
print(os.path.exists("ended3"))
# Ctrl-C while it waits for the end: the next call waits again, and raises if it failed.
it = $(sh -c 'echo a; exec >&-; sleep 0.5; exit 4' |)
next(it)
threading.Timer(0.2, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    next(it)
except KeyboardInterrupt:
    try:
        next(it)
    except ShellError as e:
        print("after Ctrl-C", e.code)
# Any iterator's use, and nothing more after the end.
it = $(printf 'a\nb\nc\n' |)
print(next(it), list(it), list(it))
# Ctrl-C: KeyboardInterrupt, and the command is ended.
threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()
try:
    for l in $(sh -c 'trap "touch ended4; exit" TERM; echo a; while :; do sleep 0.1; done' |):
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
             True\nafter Ctrl-C 4\na ['b', 'c'] []\ninterrupted True\n",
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
         for l in $(sh -c 'trap \"\" TERM; echo a; sleep 1' |): break",
    );
    assert_eq!((o.err.as_str(), o.code), ("", 130));
    fails("stream_alone", "$(ls |)", 1, "nothing reads its lines");
    fails(
        "stream_cd",
        "for l in $(cd / |): pass",
        1,
        "cd can't be used in a pipeline",
    );
    fails(
        "stream_missing",
        "for l in $(nosuchcmd |): pass",
        127,
        "command not found",
    );
    let o = run_in(
        &dir("stream_trace"),
        &["-x", "-c", "for l in $(echo hi | cat |): print(l)"],
        "",
    );
    assert_eq!(
        (o.err.as_str(), o.out.as_str()),
        ("+ echo hi | cat |\n", "hi\n")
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
        (
            "$?(sleep 1 &)",
            "$? waits for the command: it can't end with &",
        ),
        ("$? ls", "expected a command after $? (use $?(...)"),
        (
            "$(echo $?)",
            "$? is only for Python code, as in `if $?(cmd):`",
        ),
        (
            "$(echo $(sleep 1 &))",
            "a command inside another can't end with &",
        ),
        ("$(echo 'open)", "missing ' to close"),
        ("${}", "expected ${NAME}"),
        ("x = 1\ny = $(ls) +", "y = $(ls) +"),
        // An f-string's {} is Python's: prsh doesn't rewrite it.
        ("print(f\"{${0}}\")", "f-string"),
        ("print(f\"{$(date)}\")", "f-string"),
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
    $(cd sub &)
except ShellError as e:
    print(e, os.getcwd() == ${HOME})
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
        "sub True True\nTrue\nTrue\ncd can't be used in a pipeline\ncd can't run in the background True\njobs: no job control outside the interactive shell\n"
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
        (&["-y"][..], "prsh: unknown option -y\nusage: "),
        (&["-xy"], "prsh: unknown option -xy\nusage: "),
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
        (&["missing.prsh"], "prsh: missing.prsh: No such file"),
    ] {
        let o = run_in(&d, args, "");
        assert!(o.code == 2 && o.err.starts_with(msg), "{args:?}: {}", o.err);
        assert_eq!(o.out, "");
    }
}

#[test]
fn trace() {
    let d = dir("trace");
    for f in ["a.txt", "b.txt"] {
        std::fs::write(d.join(f), "").unwrap();
    }
    // Each command after expansion, quoted where needed, with its pipes, redirections and `&`;
    // a nested command first, since it runs first. Builtins too.
    let script = "msg = \"it's done\"
$(echo @msg)
$(ls *.txt | grep a > out.txt 2>&1)
x = $(tr a-z A-Z < out.txt 2>> err.txt)
$(cat >> out.txt 2> err.txt <<< @x)
$(echo $(echo in) '' ~ a=1,b:2+3%./x_y-z &)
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
+ echo in '' {home} a=1,b:2+3%./x_y-z &
+ cd .
"
            ),
            0
        )
    );
    // Options come before the rest, apart or together; what follows belongs to the script.
    let o = run_in(&d, &["-xx", "-c", "import sys; print(sys.argv)", "-x"], "");
    assert_eq!((o.out.as_str(), o.err.as_str()), ("['-c', '-x']\n", ""));
    let o = run_in(&d, &["-x", "-", "a"], "$(echo @(${0}) @(${1}))");
    assert_eq!((o.out.as_str(), o.err.as_str()), ("- a\n", "+ echo - a\n"));
    // `--no-completions` goes with them (and isn't `-i`, though it has an i).
    let o = run_in(&d, &["--no-completions", "-x", "-c", "$(echo ok)"], "");
    assert_eq!(
        (o.out.as_str(), o.err.as_str(), o.code),
        ("ok\n", "+ echo ok\n", 0)
    );
    // In order with Python's own output, even when it's buffered (a pipe).
    let (mut r, w) = std::io::pipe().unwrap();
    Command::new(env!("CARGO_BIN_EXE_prsh"))
        .args(["-x", "-c", "print('py')\n$(echo sh)"])
        .stdout(w.try_clone().unwrap())
        .stderr(w)
        .status()
        .unwrap();
    let mut both = String::new();
    std::io::Read::read_to_string(&mut r, &mut both).unwrap();
    assert_eq!(both, "py\n+ echo sh\nsh\n");
    // Without `-x`, nothing.
    assert_eq!(prsh("trace_off", "$(echo off)").err, "");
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

/// `--translate` into a reader that stops early (`| head`) stops quietly.
#[test]
fn translate_into_a_closed_pipe() {
    let d = dir("translate_pipe");
    std::fs::write(d.join("big.prsh"), "$(echo hi)\n".repeat(20000)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_prsh"))
        .args(["--translate", "big.prsh"])
        .current_dir(&d)
        .env("HOME", &d)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take()); // the reader is gone before prsh writes
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!((err.as_ref(), o.status.code()), ("", Some(0)));
}

/// The examples, completion files included, stay valid prsh.
#[test]
fn examples_are_valid() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut args = vec!["--check".to_string()];
    for d in [root.clone(), root.join("completions")] {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "prsh") {
                args.push(p.to_string_lossy().into_owned());
            }
        }
    }
    assert!(args.len() > 40);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let o = run_in(&dir("examples"), &args, "");
    assert_eq!((o.err.as_str(), o.code), ("", 0));
}

/// Run without `-i`, the tutor says how to start it, and deletes its folder.
#[test]
fn tutor_needs_the_interactive_shell() {
    let d = dir("tutor");
    let tutor = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/tutor.prsh");
    let o = Command::new(env!("CARGO_BIN_EXE_prsh"))
        .arg(tutor)
        .env("HOME", &d)
        .env("TMPDIR", &d)
        .output()
        .unwrap();
    assert_eq!(
        (String::from_utf8_lossy(&o.stdout).as_ref(), o.status.code()),
        (
            "The tutor runs in the interactive shell: prsh -i tutor.prsh\n",
            Some(0)
        )
    );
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
}
