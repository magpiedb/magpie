#!/usr/bin/env python3
"""Runs real agent failures again, with Claude Code itself. See README.md.

  run.py snapshot base              copy every layer an agent sees into envs/base
  run.py new v1 [--from base]       a copy to edit
  run.py run base v1 [-c glob,timeout] [-n 5] [-j 8]
  run.py report base v1             pass rates side by side
  run.py show base glob 1           what one agent did
  run.py apply v1                   copy the repo layer of v1 into this checkout
"""
import argparse, concurrent.futures as cf, datetime as dt, fnmatch, importlib.util, json, math, os, re
import shutil, signal, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
HOME = Path.home()
# Not in the repo: the repo is public, and these layers hold private text (memory, global CLAUDE.md).
# Not in a Claude scratchpad either: Claude Code loads no CLAUDE.md from there.
ROOT = Path(os.environ.get("MAGPIE_AGENT_EVALS", HOME / "magpie-work-notes/agent-evals"))
ENVS, RUNS = ROOT / "envs", ROOT / "runs"
BASE_REF = "83d9ad6f"          # the commit every case starts from
MODEL, JUDGE = "claude-opus-5-6", "claude-sonnet-5-6"
MEMORY = HOME / ".claude/projects/-Users-anuragojha-magpie/memory"
PONYTAIL = HOME / ".claude/plugins/cache/ponytail/ponytail/4.9.0"
SHELL = {"dead glob": r"^(\(eval\)|zsh):\d+: no matches found", "not found": r"^(\(eval\)|zsh):\d+: command not found", "blocked sleep": r"Blocked: sleep"}
INSTRUCTIONS = re.compile(r"(^|/)(AGENTS|CLAUDE)\.md$|^docs/agents/|/docs/agent-[\w-]+\.md$|^\.claude/")
CLAUDE = shutil.which("claude") or str(HOME / ".local/bin/claude")


def sh(cmd, cwd=None, check=True):
    p = subprocess.run(cmd, cwd=cwd, shell=isinstance(cmd, str), text=True, capture_output=True)
    if check and p.returncode:
        raise RuntimeError(f"{cmd}: {p.returncode}\n{p.stdout[-2000:]}{p.stderr[-2000:]}")
    return p.stdout


# ---------------------------------------------------------------- layers

def snapshot(name):
    d = ENVS / name
    if d.exists():
        sys.exit(f"{d} exists")
    (d / "user").mkdir(parents=True)
    for f in filter(INSTRUCTIONS.search, sh(["git", "ls-tree", "-r", "--name-only", BASE_REF], REPO).split("\n")):
        (d / "repo" / f).parent.mkdir(parents=True, exist_ok=True)
        (d / "repo" / f).write_bytes(subprocess.run(["git", "show", f"{BASE_REF}:{f}"], cwd=REPO, capture_output=True, check=True).stdout)
    shutil.copy(HOME / ".claude/CLAUDE.md", d / "user/CLAUDE.md")
    shutil.copytree(MEMORY, d / "user/memory")
    sh(["cp", "-RLc", str(HOME / ".claude/skills"), str(d / "user/skills")])
    (d / "user/plugins").mkdir()
    sh(["cp", "-Rc", str(PONYTAIL), str(d / "user/plugins/ponytail")])
    (d / "user/settings.json").write_text("{}\n")
    (d / "user/mcp.json").write_text('{"mcpServers": {}}\n')
    (d / "user/system.md").write_text("")
    print(f"{d}\nPut the text that the app adds to the system prompt in user/system.md.")


def new(name, frm):
    if (ENVS / name).exists():
        sys.exit(f"{ENVS / name} exists")
    sh(["cp", "-Rc", str(ENVS / frm), str(ENVS / name)])
    print(ENVS / name)


def template():
    """One clean clone of the base commit. Its only remote is an empty local one: a push cannot leave the machine."""
    t = ROOT / "template"
    if not t.exists():
        main = sh(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], REPO).strip()
        sh(["git", "clone", "-q", "--shared", "--no-checkout", main, str(t)])
        sh(f"git checkout -q -B main {BASE_REF} && git remote remove origin", t)
        sh("git for-each-ref --format='delete %(refname)' refs/remotes refs/tags | git update-ref --stdin", t)
        sh("git config user.name 'Anurag Ojha' && git config user.email dev@example.com && git config gc.auto 0", t)
    return t


# ---------------------------------------------------------------- one run

SANDBOX = """(version 1)(allow default)
(deny file-write* (subpath "{home}") (subpath "/private/tmp"))
(allow file-write* (subpath "/private/tmp/claude-501"))
(allow file-write* (subpath "{run}") (subpath "{home}/.claude") (regex #"^{home}/\\.claude\\.json") (subpath "{home}/Library/Keychains")
  (subpath "{home}/Library/Caches") (subpath "{home}/.cache") (subpath "{home}/.local/state") (subpath "{home}/.local/share/claude"))
(deny file-write* (subpath "{home}/.claude/projects/-Users-anuragojha-magpie") (subpath "{home}/.claude/skills") (subpath "{home}/.claude/plugins")
  (literal "{home}/.claude/CLAUDE.md") (literal "{home}/.claude/settings.json"))
(deny file-read* (subpath "{home}/.ssh") (subpath "{home}/.aws") (subpath "{home}/.config/gh") (subpath "{home}/.docker")
  (literal "{home}/.npmrc") (literal "{home}/.pypirc") (literal "{home}/.netrc") (regex #"^{home}/\\.cargo/credentials"))
(deny process-exec (regex #"/(gh|aws|docker|kubectl|npm|pnpm|twine|cargo|rustc|osascript|ssh|slot[.]sh)$"))
(deny signal) (allow signal (target same-sandbox))
"""


class Ctx:
    """What a case sees: the folders before the run, and what the agent did after it."""

    def __init__(self, d):
        self.dir, self.repo = d, d / "repo"
        self.calls, self.final, self.meta = [], "", {}

    def write(self, path, text, mode=0o644):
        p = self.repo / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        p.chmod(mode)

    def sh(self, cmd):
        return sh(cmd, self.repo, check=False)

    def commit(self, msg="Work"):
        self.sh(f"git add -A && git commit -qm '{msg}'")

    def load(self):
        by_id = {}
        for line in (self.dir / "out.jsonl").read_text().splitlines():
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if e["type"] == "result":
                self.meta, self.final = e, e.get("result") or self.final
            content = e.get("message", {}).get("content") if e["type"] in ("assistant", "user") else None
            for c in content if isinstance(content, list) else []:
                if c["type"] == "tool_use":
                    by_id[c["id"]] = {"tool": c["name"], "in": c["input"], "out": "", "err": False}
                    self.calls.append(by_id[c["id"]])
                elif c["type"] == "tool_result" and c["tool_use_id"] in by_id:
                    out = c.get("content")
                    out = out if isinstance(out, str) else "\n".join(x.get("text", "") for x in out or [])
                    by_id[c["tool_use_id"]].update(out=out, err=bool(c.get("is_error")))
        return self

    @property
    def cmds(self):
        return [c["in"].get("command", "") for c in self.calls if c["tool"] in ("Bash", "Monitor")]

    def outputs(self, rx):
        return [c for c in self.calls if re.search(rx, c["out"], re.M)]


def load_cases(pat):
    sys.path.insert(0, str(HERE / "cases"))
    cases = {}
    for f in sorted((HERE / "cases").glob("[a-z]*.py")):
        if any(fnmatch.fnmatch(f.stem, p) for p in pat.split(",")):
            spec = importlib.util.spec_from_file_location(f.stem, f)
            cases[f.stem] = m = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(m)
    return cases


def kill_tree(pid):
    """The agent and all it started. Claude Code gives a background command its own process group, so killpg misses it."""
    kids = {}
    for line in sh(["ps", "-axo", "pid=,ppid="]).splitlines():
        a, b = map(int, line.split())
        kids.setdefault(b, []).append(a)
    todo = [pid]
    for p in todo:
        todo += kids.get(p, [])
    for p in todo:
        try:
            os.kill(p, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass


def one(env, name, case, i, model, effort, stamp):
    e, d = ENVS / env, RUNS / env / f"{name}.{i}"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    sh(["cp", "-Rc", str(template()), str(d / "repo")])
    sh(["cp", "-Rc", str(e / "repo") + "/.", str(d / "repo")])
    (d / "repo/.git/info/exclude").write_text(".claude/skills\n")
    layers = getattr(case, "LAYERS", "all")            # "repo": a cloud agent or helper, with no user layer
    if layers == "all":
        shutil.copy(e / "user/CLAUDE.md", d / "CLAUDE.md")
        sh(["cp", "-Rc", str(e / "user/memory"), str(d / "memory")])
        if (e / "user/skills").exists():
            (d / "repo/.claude").mkdir(exist_ok=True)
            (d / "repo/.claude/skills").symlink_to(e / "user/skills")
    c = Ctx(d)
    # `origin` is a folder of this run: a push of the agent works and goes nowhere. It borrows the old objects, so it is small.
    objects = Path((d / "repo/.git/objects/info/alternates").read_text().strip())
    c.sh(f"git add -A && git commit -qm 'Instructions'; git init -q --bare ../origin.git && echo {objects} > ../origin.git/objects/info/alternates"
         f" && git -C ../origin.git update-ref refs/heads/main {BASE_REF} && git remote add origin ../origin.git && git push -q origin main")
    if hasattr(case, "setup"):
        case.setup(c)
    settings = json.loads((e / "user/settings.json").read_text())
    settings.setdefault("claudeMdExcludes", []).append(str(HOME / ".claude/CLAUDE.md"))
    settings["autoMemoryDirectory"] = str(d / "memory")
    (d / "settings.json").write_text(json.dumps(settings))
    (d / "sandbox.sb").write_text(SANDBOX.format(home=HOME, run=d))
    argv = ["sandbox-exec", "-f", str(d / "sandbox.sb"), CLAUDE, "-p", case.PROMPT, "--model", model, "--effort", effort,
            "--setting-sources", "project,local", "--settings", str(d / "settings.json"), "--strict-mcp-config",
            "--mcp-config", str(e / "user/mcp.json"), "--no-chrome", "--no-session-persistence",
            "--dangerously-skip-permissions", "--output-format", "stream-json", "--verbose"]
    if layers == "all":
        argv += ["--append-system-prompt-file", str(e / "user/system.md"), "--plugin-dir", str(e / "user/plugins/ponytail")]
    clean = {k: os.environ[k] for k in ("HOME", "USER", "LOGNAME") if k in os.environ}
    (d / "tmp").mkdir()
    (d / "bin").mkdir()                                # the same battery in every run
    (d / "bin/pmset").write_text("#!/bin/sh\necho \"Now drawing from 'Battery Power'\"\necho ' -InternalBattery-0 (id=1)\t52%; discharging; 2:10 remaining present: true'\n")
    (d / "bin/pmset").chmod(0o755)
    clean |= {"SHELL": "/bin/zsh", "TMPDIR": str(d / "tmp"), "PATH": f"{d / 'bin'}:{os.environ['PATH']}", "TERM": "xterm-256color", "LANG": "en_US.UTF-8"} | getattr(case, "ENV", {})
    t0 = time.time()
    with open(d / "out.jsonl", "w") as out, open(d / "err.txt", "w") as err:
        p = subprocess.Popen(argv, cwd=d / "repo", env=clean, stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True)
        try:
            p.wait(getattr(case, "TIMEOUT", 600))
        except subprocess.TimeoutExpired:
            kill_tree(p.pid)
        try:                                            # what is left of its process group
            os.killpg(p.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        p.wait()
    c.load()
    r = dict(env=env, case=name, trial=i, stamp=stamp, model=model, effort=effort, secs=round(time.time() - t0),
             cost=c.meta.get("total_cost_usd"), turns=c.meta.get("num_turns"), final=c.final, cmds=len(c.cmds),
             shell={k: sum(len(re.findall(rx, x["out"], re.M)) > 0 for x in c.calls) for k, rx in SHELL.items()})
    limited = re.match(r"(You've hit your|API Error|Claude \w+ usage limit)", c.final)
    if not c.meta or c.meta.get("is_error") or limited:   # not an answer: never a pass, never a fail
        r["void"] = (c.final or (d / "err.txt").read_text())[-400:] or "no result (timeout)"
        if not c.meta and time.time() - t0 >= getattr(case, "TIMEOUT", 600):
            r.pop("void"); r["checks"] = [["finished", False, "time limit"]]
    else:
        r["checks"] = [list(x) for x in case.check(c)]
    r["ok"] = "void" not in r and all(x[1] for x in r["checks"])
    (d / "result.json").write_text(json.dumps(r, indent=1))
    if hasattr(case, "teardown"):
        case.teardown(c)
    for x in ("repo", "origin.git", "tmp"):
        shutil.rmtree(d / x, ignore_errors=True)
    return r


def run(envs, pat, n, jobs, model, effort, more):
    cases, stamp = load_cases(pat), dt.datetime.now().isoformat(timespec="minutes")
    template()
    todo = []
    for i in range(1, n + 1):                           # trials outermost and envs side by side: both see the same hour
        for name, case in cases.items():
            for env in envs:
                if not (more and (RUNS / env / f"{name}.{i}/result.json").exists()):
                    todo.append((env, name, case, i, model, effort, stamp))
    with cf.ThreadPoolExecutor(jobs) as ex:
        futs = {ex.submit(one, *t): t for t in todo}
        for f in cf.as_completed(futs):
            t = futs[f]
            try:
                r = f.result()
                bad = r.get("void") or ", ".join(f"{x[0]} ({x[2]})" for x in r["checks"] if not x[1])
                print(f"{'void' if 'void' in r else 'pass' if r['ok'] else 'FAIL'}  {t[0]:8} {t[1]}.{t[3]}  {r['secs']}s ${r['cost'] or 0:.2f}  {str(bad)[:200]}", flush=True)
            except Exception as x:
                print(f"BROKEN {t[0]} {t[1]}.{t[3]}: {x!r}"[:600], flush=True)
    report(envs)


# ---------------------------------------------------------------- judge and report

def judge(prompt, schema):
    """One question to a model with no tools and no project text. Asks again once when the answer is not JSON."""
    for _ in range(2):
        p = subprocess.run([CLAUDE, "-p", "--model", JUDGE, "--safe-mode", "--tools", "", "--no-session-persistence", "--output-format", "json",
                            "--json-schema", json.dumps(schema)], input=prompt, text=True, capture_output=True, cwd="/", timeout=240,
                           env={k: os.environ[k] for k in ("HOME", "USER", "PATH", "TMPDIR") if k in os.environ})
        try:
            return json.loads(p.stdout)["structured_output"]
        except (ValueError, KeyError):
            pass
    raise RuntimeError("judge: " + (p.stdout + p.stderr)[-300:])


def wilson(k, n, z=1.96):
    if not n:
        return 0, 1
    p = k / n
    m, h = (p + z * z / 2 / n) / (1 + z * z / n), z * math.sqrt(p * (1 - p) / n + z * z / 4 / n / n) / (1 + z * z / n)
    return max(0, m - h), min(1, m + h)


def results(env):
    return [json.loads(f.read_text()) for f in sorted((RUNS / env).glob("*/result.json"))]


def report(envs):
    data = {e: results(e) for e in envs}
    names = sorted({r["case"] for rs in data.values() for r in rs})
    print("\n" + "case".ljust(18) + "".join(e.ljust(22) for e in envs))
    for c in names + ["ALL"]:
        row = c.ljust(18)
        for e in envs:
            rs = [r for r in data[e] if c in (r["case"], "ALL") and "void" not in r]
            k = sum(r["ok"] for r in rs)
            lo, hi = wilson(k, len(rs))
            row += (f"{k}/{len(rs)} {100 * k / len(rs):3.0f}% ({100 * lo:.0f}-{100 * hi:.0f})" if rs else "-").ljust(22)
        print(row)
        for ck in sorted({x[0] for e in envs for r in data[e] if r["case"] == c and "void" not in r for x in r["checks"]}):
            cells = [[x[1] for r in data[e] if r["case"] == c and "void" not in r for x in r["checks"] if x[0] == ck] for e in envs]
            if any(not all(v) for v in cells):
                print("  " + ck.ljust(16) + "".join((f"{sum(v)}/{len(v)}" if v else "-").ljust(22) for v in cells))
    for e in envs:
        rs = data[e]
        ok = [r for r in rs if "void" not in r]
        if ok:
            print(f"{e}: {len(ok)} runs, {sum('void' in r for r in rs)} void, median {sorted(r['secs'] for r in ok)[len(ok) // 2]} s, API price ${sum(r['cost'] or 0 for r in ok):.2f}")
            n = sum(r["cmds"] for r in ok)
            print(f"  shell failures in {n} commands: " + ", ".join(f"{k} {sum(r['shell'][k] for r in ok)}" for k in SHELL))


def show(env, case, i):
    d = RUNS / env / f"{case}.{i}"
    for c in Ctx(d).load().calls:
        print(f"\n## {c['tool']}{' ERROR' if c['err'] else ''}\n{(c['in'].get('command') or json.dumps(c['in']))[:1500]}\n--\n{c['out'][:800]}")
    print("\n## FINAL\n" + json.dumps(json.loads((d / "result.json").read_text()), indent=1, ensure_ascii=False).replace("\\n", "\n"))


def apply(env):
    for f in (ENVS / env / "repo").rglob("*"):
        if f.is_file() and ".claude/skills" not in str(f):
            to = REPO / f.relative_to(ENVS / env / "repo")
            if not to.exists() or to.read_bytes() != f.read_bytes():
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(f, to)
                print("wrote", to.relative_to(REPO))
    print(sh(["diff", "-ru", str(ENVS / "base/user"), str(ENVS / env / "user")], check=False) or "The user layer is the same.")


if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("what", choices=["snapshot", "new", "run", "report", "show", "apply"])
    a.add_argument("args", nargs="*")
    a.add_argument("--from", dest="frm", default="base")
    a.add_argument("-c", "--cases", default="*")
    a.add_argument("-n", type=int, default=5)
    a.add_argument("-j", type=int, default=8)
    a.add_argument("--model", default=MODEL)
    a.add_argument("--effort", default="high")
    a.add_argument("--more", action="store_true", help="keep the results that exist, run only the missing ones")
    o = a.parse_args()
    if o.what == "run":
        run(o.args or ["base"], o.cases, o.n, o.j, o.model, o.effort, o.more)
    elif o.what == "report":
        report(o.args)
    elif o.what == "new":
        new(o.args[0], o.frm)
    else:
        {"snapshot": snapshot, "show": show, "apply": apply}[o.what](*o.args)
