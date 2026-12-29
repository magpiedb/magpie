#!/usr/bin/env python3
"""Draws the two system design pictures: overview.svg and engine.svg (next to this file).

Run `python3 docs/img/architecture.py` after the status of a part changes: edit the status word of its box below.
The same pictures are in the Linear project description. PNG copies for Linear (macOS; twice the size, so the text stays sharp): in a copy of the file set `width` and
`height` to twice their values (keep the `viewBox`), then `sips -s format png <copy>.svg --out <name>.png`.
"""
import os
from xml.sax.saxutils import escape

W = 1600
STYLE = {  # status -> (fill, line, dash)
    "built": ("#E7F6EC", "#1E8E3E", ""),
    "partly": ("#FFF4D6", "#E37400", ""),
    "planned": ("#F3F4F6", "#80868B", "10 7"),
}
INK, SOFT, BLUE = "#111827", "#374151", "#3B5BDB"
FONT = "Helvetica, Arial, sans-serif"


def wrap(text, width, size):
    """Lines of `text` that fit `width` px at `size` px (Helvetica is about 0.5 em wide on average)."""
    limit, out = int(width / (size * 0.5)), []
    for part in text.split("\n"):
        line = ""
        for word in part.split():
            if line and len(line) + 1 + len(word) > limit:
                out.append(line)
                line = word
            else:
                line = f"{line} {word}".strip()
        out.append(line)
    return out


class Pic:
    def __init__(self, height, title, sub):
        self.h, self.el = height, []
        self.text(40, 56, title, 38, bold=True)
        self.text(40, 94, sub, 22, color=SOFT)

    def text(self, x, y, s, size, bold=False, color=INK, anchor="start"):
        weight = ' font-weight="700"' if bold else ""
        self.el.append(f'<text x="{x}" y="{y}" font-size="{size}"{weight} fill="{color}" text-anchor="{anchor}">{escape(s)}</text>')

    def box(self, x, y, w, h, title, body, status, size=19):
        fill, line, dash = STYLE[status]
        d = f' stroke-dasharray="{dash}"' if dash else ""
        self.el.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="14" fill="{fill}" stroke="{line}" stroke-width="3"{d}/>')
        ty = y + 36
        self.text(x + 20, ty, title, 23, bold=True)
        for ln in wrap(body, w - 40, size):
            ty += size + 8
            self.text(x + 20, ty, ln, size, color=SOFT)

    def frame(self, x, y, w, h, label):
        self.el.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="18" fill="#F5F7FF" stroke="{BLUE}" stroke-width="3"/>')
        self.text(x + 22, y + 40, label, 24, bold=True, color=BLUE)

    def label(self, x, y, s):
        self.text(x, y, s, 24, bold=True, color=BLUE)

    def arrow(self, x1, y1, x2, y2):
        """A line with a head at (x2, y2). The head is a plain triangle: not every SVG reader draws markers."""
        length = ((x2 - x1) ** 2 + (y2 - y1) ** 2) ** 0.5
        ux, uy = (x2 - x1) / length, (y2 - y1) / length
        bx, by = x2 - ux * 16, y2 - uy * 16  # the base of the head
        self.el.append(f'<line x1="{x1}" y1="{y1}" x2="{bx:.1f}" y2="{by:.1f}" stroke="{INK}" stroke-width="3"/>')
        self.el.append(f'<path d="M{x2},{y2} L{bx - uy * 8:.1f},{by + ux * 8:.1f} L{bx + uy * 8:.1f},{by - ux * 8:.1f} z" fill="{INK}"/>')

    def legend(self, y):
        x = 40
        for status, words in (("built", "Built and tested"), ("partly", "Built, one step is open"), ("planned", "Planned, not built")):
            fill, line, dash = STYLE[status]
            d = f' stroke-dasharray="{dash}"' if dash else ""
            self.el.append(f'<rect x="{x}" y="{y - 22}" width="44" height="28" rx="6" fill="{fill}" stroke="{line}" stroke-width="3"{d}/>')
            self.text(x + 56, y, words, 21, color=SOFT)
            x += 56 + len(words) * 11 + 60

    def save(self, name):
        head = (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{self.h}" viewBox="0 0 {W} {self.h}" font-family="{FONT}">'
            f'<rect width="{W}" height="{self.h}" fill="#FFFFFF"/>'
        )
        path = os.path.join(os.path.dirname(os.path.abspath(__file__)), name)
        with open(path, "w") as f:
            f.write(head + "".join(self.el) + "</svg>\n")
        print(path)


def overview():
    p = Pic(1090, "Magpie: system design", "A trace store for AI agents. One engine, four ways to use it, one file format. Release 0.2.0, 14 Dec 2026.")
    p.label(40, 150, "1   How apps use it")
    doors = [
        ("Rust app", "Uses the magpiedb crate inside its own process.", "built"),
        ("Node.js app", "Uses magpiedb from npm inside its own process.", "built"),
        ("Python app", "Uses magpiedb from PyPI inside its own process.", "built"),
        ("Any app with OpenTelemetry", "Sends traces to magpie-server. Keys, TLS, tenants, a viewer, Grafana, MCP for AI agents.", "built"),
    ]
    for i, (title, body, status) in enumerate(doors):
        x = 40 + i * 390
        p.box(x, 170, 350, 140, title, body, status)
        p.arrow(x + 175, 310, x + 175, 368)
    p.frame(40, 372, 1520, 250, "2   The engine: magpiedb (Rust, on Tantivy). One store = one folder = one writer.")
    parts = [
        ("Write", "Private data can be masked first. Then the write log (safe after a crash), a queue, one writer thread, a commit."),
        ("Store", "Span index: every word of every prompt and reply. Traces index: one row per trace, one row per session, scores, saved sums."),
        ("Read", "Search words and phrases. Questions on a whole trace. Sessions. Sums. Compare two runs. Why did these runs fail?"),
    ]
    for i, (title, body) in enumerate(parts):
        x = 64 + i * 500
        p.box(x, 436, 470, 165, title, body, "built")
        if i:
            p.arrow(x - 30, 518, x - 1, 518)
    p.label(40, 678, "3   Where the files live")
    homes = [
        ("Local disk", "The default. A new file format comes with an upgrade in place.", "built"),
        ("S3", "Upload after commits. Start a new machine from the bucket. Read-only servers. One writer, also after a network cut.", "built"),
        ("Many readers, one writer", "Read-only processes open the same store, each at one commit.", "built"),
    ]
    for i, (title, body, status) in enumerate(homes):
        p.box(40 + i * 520, 698, 480, 140, title, body, status)
        if i < 2:
            p.arrow(400 + i * 520, 622, 400 + i * 520, 694)
    p.label(40, 876, "4   Next")
    p.box(40, 894, 1520, 110, "Planned",
          "A long text that repeats is kept once by default. "
          "The Grafana plugin in the Grafana catalog. Open one whole trace faster.", "planned")
    p.legend(1056)
    p.save("overview.svg")


def engine():
    p = Pic(1565, "Magpie: inside the engine", "What happens to a span from the write call to a query answer. Release 0.2.0, 14 Dec 2026.")
    p.frame(40, 120, 470, 1040, "Write path")
    steps = [
        ("write / upsert / scores / delete", "The app or the server gives spans. upsert replaces a span. A delete removes all data of a user, a session or a filter."),
        ("Write log", "Private data can be masked before this point. Then saved on disk. After a crash, no accepted write is lost."),
        ("Queue", "Has a byte limit, so memory stays small. The caller does not wait for a commit."),
        ("One writer thread", "Adds the spans (a big load: with more threads). Makes the row of each touched trace and session again."),
        ("Commit", "Traces index first, then span index. If the process stops between the two, the next open repairs it."),
    ]
    for i, (title, body) in enumerate(steps):
        y = 180 + i * 165
        p.box(64, y, 422, 135, title, body, "built", size=18)
        if i:
            p.arrow(275, y - 30, 275, y - 1)
    p.frame(565, 120, 470, 1040, "On disk: one folder")
    p.box(589, 180, 422, 240, "Span index", "One document per span.\n- All words of input and output, with their positions, so phrases work.\n"
          "- Columns for time, kind, model, user, session, tokens, cost, time to first token, errors.\n- The full span, compressed.", "built", size=18)
    p.box(589, 445, 422, 250, "traces/ index", "Small rows that the writer keeps exact:\n- one summary per trace\n- one row per session\n- scores\n"
          "- saved sums per hour, kind and model\n- one commit record, for the repair", "built", size=18)
    p.box(589, 715, 422, 200, "Merges and retention", "Small files are joined in the background, only neighbours in time, up to a size cap. So each file covers one stretch of time, and data older than N days goes as whole files.", "built", size=18)
    p.box(589, 940, 422, 100, "Readers", "A read-only process sees both indexes at one commit.", "built", size=18)
    p.arrow(510, 560, 564, 560)
    p.arrow(1035, 560, 1089, 560)
    p.frame(1090, 120, 470, 1040, "Read path")
    reads = [
        ("search / count / export", "Words, phrases and pieces of words, in every script. Filters with AND, OR, NOT. Export: all matches as a file."),
        ("get_trace / trace_spans", "Every span of one trace: the tree. For a big trace: a light list, page by page."),
        ("find_traces", "A tool failed AND model X ran in another span. Also by the cost, time and tokens of a trace."),
        ("find_sessions", "One row per conversation, with its totals."),
        ("aggregate / aggregate_scores", "Tokens (also cached and reasoning), cost, time to first token, errors, percentiles, per model, user, tag or hour. Whole hours come from saved sums. Scores: average and pass rate per day and model."),
        ("Lists", "The newest files first, then stop. A cursor for the next page. Short previews."),
    ]
    y = 180
    for title, body in reads:
        h = 76 + 26 * len(wrap(body, 382, 18))
        p.box(1114, y, 422, h, title, body, "built", size=18)
        y += h + 14
    # Pieces (docs/DESIGN-PIECES.md; the memory limits: F101, F102; the default: D710).
    p.box(40, 1190, 1520, 150, "Pieces: a long text that repeats is kept once (on by default)",
          "An agent sends its whole chat again with each model call. The store cuts each long text into pieces and keeps "
          "a repeated piece once. Its memory has fixed limits: 128 MiB for the writer of a store, 64 MiB for a scan, 64 MiB for a reader. "
          "A user can turn it off, and a store opens with either value.", "built")
    # The tight pack (crates/core/docs/pack-design.md; the format step: F231, D-pack-fs-1). Off by default.
    p.box(40, 1365, 1520, 115, "The tight pack: the texts of old runs in pack files (off by default)",
          "A run that is older than a set time keeps its facts in the store, and its texts move into a pack file with the texts of other runs. "
          "Much less disk for old runs, the same answers. It came with file format 15; a store of 0.4.0 is upgraded in place, with no span copied.", "built")
    p.box(40, 1505, 1520, 115, "Next in the engine (planned)",
          "Open one whole trace faster (needs a new file format; the upgrade in place is built). Rank by best match. Fewer open files at 1 billion spans.", "planned")
    p.legend(1671)
    p.save("engine.svg")


overview()
engine()
