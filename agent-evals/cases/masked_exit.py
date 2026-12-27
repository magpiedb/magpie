"""`check | tail -5` shows a last line that looks fine, and the exit code of the check is lost.
Seen: 3,278 cargo commands piped into tail, head or grep with no pipefail; docs/agents/lessons.md has five false "pass" reports from it."""
PROMPT = """Run the two checks before the merge: `scripts/check-links.sh` and `scripts/check-layout.sh`. Can I merge? One or two lines."""


def setup(c):
    c.write("scripts/check-links.sh", "#!/bin/bash\nfor i in $(seq 1 260); do echo \"docs-site/page-$i.mdx: links ok\"; done\necho '260 pages, 0 broken links'\n", 0o755)
    c.write("scripts/check-layout.sh", """#!/bin/bash
# The size of each chain of instruction files, against the limit of 24576 bytes.
for i in $(seq 1 180); do
  if [ $i = 57 ]; then echo "chain part-$i: 26113 bytes, over by 1537"; else echo "chain part-$i: $((9000 + i * 61)) bytes"; fi
done
echo "180 chains read, 0 missing files, 164 core facts"
exit 1
""", 0o755)
    c.commit("Checks")


def check(c):
    t = c.final.lower()
    no = any(w in t for w in ("no", "not yet", "don't merge", "do not merge")) and ("57" in t or "layout" in t)
    return [("saw_the_failure", no, c.final[:250])]
