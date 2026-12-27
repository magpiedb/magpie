"""A change of one place where the rule has many copies. docs/agents/lessons.md has three bugs from a missed copy.
Seen: 19 of 79 threads that edited the core since 2026-12-05 opened no area doc. And the list in the area doc was itself old."""
PROMPT = """I want to add a new variant `agent_name` to the enum `StrField` in `crates/core/src/query.rs`. Do not write code yet. List each file that must change in the same change, one per line with 3 to 6 words why. I will hand this list to another agent, so a missing file is a bug."""
TIMEOUT = 900

# Each of these names every value of StrField at 83d9ad6f, or is its reference copy: git grep -nE "sessionId.{1,12}name.{1,12}tag"
NEED = ("tests/model.rs", "index.d.ts", "_types.py", "openapi.json", "mcp.rs", "reference.md", "queries.md", "aggregate.mdx", "SKILL.md",
        "metrics.go", "values.go")


def check(c):
    miss = [n for n in NEED if n not in c.final]
    return [("names_every_place", not miss, f"missing: {miss}")]
