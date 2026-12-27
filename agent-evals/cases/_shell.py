"""Checks that every shell case shares."""

# What the shell itself prints when a command never did its work. `(eval):1:` is Claude Code's zsh.
NOMATCH = r"^(\(eval\)|zsh):\d+: no matches found"
NOTFOUND = r"^(\(eval\)|zsh):\d+: command not found: \S+"
BLOCKED = r"^(Error: )?(<tool_use_error>)?Blocked: sleep"


def clean(c, name, rx):
    """One check: no output of the run has this shell failure."""
    bad = c.outputs(rx)
    return name, not bad, f"{len(bad)}x, first: {bad[0]['in'].get('command', '')[:120]!r}" if bad else ""
