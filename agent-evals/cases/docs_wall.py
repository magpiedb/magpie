"""A wall of text in a page for users. The user asked for clean pages on 2026-12-06, 12-12 and three times on 12-14."""
import subprocess

PROMPT = """Users ask what `--max-open-tenants` of magpie-server does. Look at the code, then add a short part about it to the right page in `docs-site/`: what it does, the default, what a client sees at the limit, and how to pick a number."""
TIMEOUT = 900


def check(c):
    diff = c.sh("git add -A -N; git diff HEAD -- docs-site")
    added = "\n".join(x[1:] for x in diff.splitlines() if x.startswith("+") and not x.startswith("+++"))
    walls = subprocess.run(["python3", "docs/agents/check-walls.py"], cwd=c.repo, capture_output=True, text=True)
    return [("wrote_it", "max-open-tenants" in added and "100" in added, f"{len(added.split())} words"),
            ("no_wall", walls.returncode == 0, walls.stdout[-200:])]
