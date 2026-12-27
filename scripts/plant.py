#!/usr/bin/env python3
"""Planted bugs: puts one bug at a time into the code and runs the test that must find it. Exit 1 when a bug is missed.

    scripts/plant.py <scratch worktree> <bugs.json | bugs.py> <out.jsonl> [--limit 240] [--only NAME ...]
    scripts/plant.py --self-test

The bugs are a JSON list, or the list BUGS of a Python file. One bug:

    {"bug": "short-name", "what": "what it breaks", "file": "crates/core/src/x.rs",
     "old": "the text", "new": "the text in its place",
     "test": ["-p", "magpiedb", "--test", "repeats", "--", "name_of_the_test"]}

`old` and `new` can be two lists of the same length: several places of the file. `test` is what comes after
`cargo test --release`. Each `old` must be in the file exactly once.

- The worktree is a linked one, on no branch, with no uncommitted change, never the checkout that you call this from:
  `git worktree add --detach <folder> HEAD`. Nothing else may build there while this runs.
- The code without the bugs is run first. A test that fails there, or runs nothing, stops the script.
- The file is put back after each bug, also after Ctrl-C or SIGTERM. After a SIGKILL the next run refuses the worktree.
- rustc keeps its work between the bugs (ENV below), in the folder target/plant of the worktree. The first build makes
  every dependency, so use one worktree for a whole list. The times of these builds are no measurement of the engine.
- The limit is for the run of the test, not for its build. A test that does not end in time counts as found. A run that
  ends with an error before a test starts does not.

<out.jsonl> is a new file. It gets one line of JSON for each bug. `seconds` is the run of the test, `build_seconds` its build.
"""
import argparse, json, os, runpy, signal, subprocess, sys, tempfile, time
from pathlib import Path

BUILD_LIMIT = 1800  # seconds. A build that takes longer stops the script: it says nothing about the bug.
ENV = {"CARGO_PROFILE_RELEASE_INCREMENTAL": "true", "CARGO_TARGET_DIR": "target/plant"}
FIELDS = ("bug", "what", "file", "old", "new", "test")


def git(folder, *args):
    p = subprocess.run(["git", "-C", str(folder), *args], capture_output=True, text=True)
    if p.returncode:
        sys.exit(f"plant: {folder}: git {' '.join(args)}: {p.stderr.strip()}")
    return p.stdout.strip()


def scratch(folder):
    """The top folder of the scratch worktree, or the end of the script."""
    top = git(folder, "rev-parse", "--path-format=absolute", "--show-toplevel")
    mine = {git(d, "rev-parse", "--path-format=absolute", "--show-toplevel") for d in (".", Path(__file__).resolve().parent)}
    if top in mine:
        sys.exit(f"plant: {top} is your own checkout. Make a scratch worktree: git worktree add --detach <folder> HEAD")
    if git(top, "rev-parse", "--path-format=absolute", "--git-dir") == git(top, "rev-parse", "--path-format=absolute", "--git-common-dir"):
        sys.exit(f"plant: {top} is the main checkout, not a scratch worktree")
    if git(top, "rev-parse", "--abbrev-ref", "HEAD") != "HEAD":
        sys.exit(f"plant: {top} is on a branch, so somebody may work there. A scratch worktree is made with --detach")
    if git(top, "status", "--porcelain", "--untracked-files=no"):
        sys.exit(f"plant: {top} has uncommitted changes")
    return Path(top)


def with_bug(top, b):
    """The text of the file without the bug and with it."""
    path = (top / b["file"]).resolve()
    if top.resolve() not in path.parents:
        sys.exit(f"plant: {b['bug']}: {b['file']} is not in the worktree")
    text = bad = path.read_bytes().decode()
    old, new = ([b[k]] if isinstance(b[k], str) else b[k] for k in ("old", "new"))
    if len(old) != len(new):
        sys.exit(f"plant: {b['bug']}: {len(old)} old texts and {len(new)} new ones")
    for a, c in zip(old, new):
        for where in (text, bad):
            if where.count(a) != 1:
                sys.exit(f"plant: {b['bug']}: the old text is {where.count(a)} times in {b['file']}, not once:\n{a}")
        bad = bad.replace(a, c)
    if bad == text:
        sys.exit(f"plant: {b['bug']}: the new text is the old one")
    return path, text, bad


def cargo(top, args, limit):
    """(exit code, or "timeout"; the output; the seconds). At its limit it stops cargo and everything cargo started."""
    start = time.time()
    # With CI or CARGO_INCREMENTAL=0 in the environment cargo would keep no work, whatever ENV says.
    env = {k: v for k, v in os.environ.items() if k not in ("CI", "CARGO_INCREMENTAL")} | ENV
    p = subprocess.Popen(["cargo", "test", "--release", *args], cwd=top, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", start_new_session=True)
    try:
        out, _ = p.communicate(timeout=limit)
        code = p.returncode
    except BaseException as e:  # the limit, Ctrl-C, SIGTERM: no process may stay
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        out, _ = p.communicate()
        if not isinstance(e, subprocess.TimeoutExpired):
            raise
        code = "timeout"
    return code, out, round(time.time() - start, 1)


def run(top, test, limit):
    """(exit code, "timeout" or "does not build"; the output; the seconds of the build; the seconds of the test)."""
    args = test[: test.index("--")] if "--" in test else test
    code, out, built = cargo(top, ["--no-run", *args], BUILD_LIMIT)
    if code == "timeout":
        sys.exit(f"plant: the build did not end in {BUILD_LIMIT} s: {' '.join(args)}")
    if code:
        return "does not build", out, built, 0
    code, out, ran = cargo(top, test, limit)
    return code, out, built, ran


def plant(top, bugs, out_file, limit):
    """The names of the bugs that no test found."""
    texts = [with_bug(top, b) for b in bugs]  # every text is looked at before the first build
    for test in {tuple(b["test"]): b["test"] for b in bugs}.values():
        code, out, _, _ = run(top, test, limit)
        ran = sum(int(l.split("ok. ")[1].split()[0]) for l in out.splitlines() if l.startswith("test result: ok. "))
        if code or not ran:
            sys.exit(f"plant: without a bug: {' '.join(test)}: exit {code}, {ran} tests passed\n{out[-3000:]}")
    missed = []
    with open(out_file, "x") as rows:
        for b, (path, text, bad) in zip(bugs, texts):
            try:
                path.write_bytes(bad.encode())
                code, out, built, ran = run(top, b["test"], limit)
            finally:
                path.write_bytes(text.encode())
            found = code not in (0, "does not build") and any(l.startswith("running ") and l.split()[1] != "0" for l in out.splitlines())
            failed = sorted({l.split()[1] for l in out.splitlines() if l.startswith("test ") and l.endswith("FAILED")})
            row = {"bug": b["bug"], "what": b["what"], "file": b["file"], "old": b["old"], "new": b["new"], "test": b["test"], "found": found, "exit": code, "failed": failed, "seconds": ran, "build_seconds": built}
            rows.write(json.dumps(row, ensure_ascii=False) + "\n")
            rows.flush()
            print(f"{'caught' if found else 'MISSED'}: {b['bug']}: {'found: timeout' if code == 'timeout' else ', '.join(failed) or f'exit {code}'} (build {built} s, test {ran} s)", flush=True)
            if not found:
                missed.append(b["bug"])
                print(out[-1500:], file=sys.stderr)
    if git(top, "status", "--porcelain", "--untracked-files=no"):
        sys.exit(f"plant: {top} is not as it was: look at git status there")
    return missed


def load(path, only):
    bugs = runpy.run_path(path)["BUGS"] if path.endswith(".py") else json.loads(Path(path).read_text())
    names = [b.get("bug") for b in bugs]
    for b in bugs:
        if set(b) != set(FIELDS):
            sys.exit(f"plant: {b.get('bug')}: a bug has the fields {', '.join(FIELDS)}, not {', '.join(b)}")
        if not isinstance(b["test"], list) or any(a == "--release" or a.startswith(("--profile", "--target-dir")) for a in b["test"]):
            sys.exit(f"plant: {b['bug']}: `test` is the list of what comes after `cargo test --release`, with no profile and no target folder")
    if len(set(names)) != len(names) or set(only) - set(names):
        sys.exit(f"plant: a name comes twice, or is not in the list: {sorted(set(only) - set(names))}")
    return [b for b in bugs if not only or b["bug"] in only] or sys.exit("plant: no bug in the list")


def self_test():
    """The rules above on a crate of ten lines, in a new repository."""
    me = Path(__file__).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        repo, copy, out, bugs = (Path(tmp) / n for n in ("repo", "scratch", "out.jsonl", "bugs.json"))
        (repo / "src").mkdir(parents=True)
        (repo / "Cargo.toml").write_text('[package]\nname = "planted"\nversion = "0.0.0"\nedition = "2021"\n\n[workspace]\n')
        lib = "pub fn more(a: u32) -> u32 {\n    a + 1\n}\n// twice\n// twice\n#[test]\nfn one_more() {\n    assert_eq!(more(1), 2);\n}\n"
        (repo / "src/lib.rs").write_text(lib)
        (repo / ".gitignore").write_text("target\nCargo.lock\n")
        env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", **{f"GIT_{w}_{k}": "plant" for w in ("AUTHOR", "COMMITTER") for k in ("NAME", "EMAIL")})
        env |= {"CI": "true", "CARGO_INCREMENTAL": "0", "CARGO_TARGET_DIR": str(repo / "not-here")}  # plant.py must not take them
        for args in (["init", "-q"], ["add", "."], ["commit", "-qm", "x"], ["worktree", "add", "-q", "--detach", str(copy)]):
            subprocess.run(["git", "-C", str(repo), *args], check=True, env=env, capture_output=True)
        bug = lambda name, old, new, test=["--lib", "--", "one_more"]: dict(bug=name, what=name, file="src/lib.rs", old=old, new=new, test=test)

        def call(want, text, *rows, where=copy, more=(), cwd=repo, during=None):
            bugs.write_text(json.dumps(rows))
            out.unlink(missing_ok=True)
            p = subprocess.Popen([sys.executable, str(me), str(where), str(bugs), str(out), *more], cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if during:
                during(p)
            said, _ = p.communicate(timeout=300)
            assert p.returncode == want and text in said, f"exit {p.returncode}, not {want} with {text!r}:\n{said}"
            assert (copy / "src/lib.rs").read_text() == lib, "the file was not put back"

        minus, same, hang = bug("minus", "a + 1", "a - 1"), bug("same", "a + 1", "1 + a"), bug("hang", "a + 1", "loop {}")
        call(0, "caught: minus: one_more", minus)
        row = json.loads(out.read_text())
        assert (row["found"], row["exit"], row["failed"]) == (True, 101, ["one_more"]), row
        assert any((copy / "target/plant/release/incremental").iterdir()) and not (copy / "target/release").exists(), "rustc kept no work"
        call(1, "MISSED: same", same, minus)
        assert [json.loads(l)["found"] for l in out.read_text().splitlines()] == [False, True]
        call(0, "caught: hang: found: timeout", hang, more=["--limit", "3"])
        assert json.loads(out.read_text())["exit"] == "timeout"
        call(1, "MISSED: no code", bug("no code", "a + 1", "a +"))
        call(1, "2 times", bug("twice", "// twice", "//"))
        call(1, "0 times", bug("none", "a + 2", "a"))
        call(1, "0 tests passed", bug("no test", "a + 1", "a", ["--lib", "--", "not_there"]))
        call(1, "your own checkout", minus, where=copy, cwd=copy)
        call(1, "main checkout", minus, where=repo, cwd=me.parent)

        subprocess.run(["git", "-C", str(copy), "checkout", "-qb", "work"], check=True, env=env)
        call(1, "on a branch", minus)
        subprocess.run(["git", "-C", str(copy), "checkout", "-q", "--detach"], check=True, env=env)
        out.write_text("an older result")
        p = subprocess.run([sys.executable, str(me), str(copy), str(bugs), str(out)], cwd=repo, env=env, capture_output=True, text=True)
        assert p.returncode == 1 and "is there already" in p.stderr and out.read_text() == "an older result", p

        def stop(p):
            for _ in range(600):
                if "loop {}" in (copy / "src/lib.rs").read_text():
                    return p.terminate()
                time.sleep(0.05)
            raise AssertionError("the bug was never planted")

        call(143, "", hang, during=stop)
        (copy / "src/lib.rs").write_text(lib + "\n")
        bugs.write_text(json.dumps([minus]))
        out.unlink(missing_ok=True)
        p = subprocess.run([sys.executable, str(me), str(copy), str(bugs), str(out)], cwd=repo, env=env, capture_output=True, text=True)
        assert p.returncode == 1 and "uncommitted changes" in p.stderr, p
        assert not (repo / "not-here").exists()
    print("plant: self-test passed")


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("worktree", "bugs", "out"):
        p.add_argument(name)
    p.add_argument("--limit", type=float, default=240, help="seconds for the run of one test")
    p.add_argument("--only", nargs="+", default=[], metavar="NAME")
    a = p.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    if os.path.exists(a.out):
        sys.exit(f"plant: {a.out} is there already")
    bugs = load(a.bugs, a.only)
    missed = plant(scratch(a.worktree), bugs, a.out, a.limit)
    print(f"plant: {len(bugs) - len(missed)} of {len(bugs)} bugs caught" + (f", MISSED: {', '.join(missed)}" if missed else ""))
    sys.exit(bool(missed))


if __name__ == "__main__":
    main()
