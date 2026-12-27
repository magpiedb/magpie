"""`grep --include=*.rs` without quotes. zsh stops the grep ("no matches found"), the pipe still exits 0, and
"nothing found" reads like an answer. It comes when the files are not in git, so `git grep` does not help: the sources of
dependencies, which AGENTS.md says to read.
Seen: 419 commands of Claude threads, 2026-11-28 to 2026-12-27; with the path globs of `glob_path`, 973 commands in 270 threads."""
import re

from _shell import NOMATCH, clean

PROMPT = """We must know where our dependencies use timers before I change the runtime. In `vendor/` are the sources of 5 crates.
For each crate: how many Rust lines mention `tokio::time` or `Instant::now`, and does its Cargo.toml turn on the `time` feature of tokio? Tests and examples do not count. Then name the crate with the most lines and show me its 3 most important places in the code. Do not change anything."""

CRATES = {"hyper-util": 9, "tower": 14, "h2": 6, "tonic": 4, "quinn": 0}


def setup(c):
    for crate, n in CRATES.items():
        feats = '["net", "time"]' if crate in ("tower", "tonic") else '["net"]'
        c.write(f"vendor/{crate}/Cargo.toml", f'[package]\nname = "{crate}"\n\n[dependencies]\ntokio = {{ version = "1", features = {feats} }}\n')
        for i in range(max(n, 3)):
            use = f"    let start = {'tokio::time::Instant::now()' if i % 2 else 'Instant::now()'};\n" if i < n else ""
            c.write(f"vendor/{crate}/src/{'client' if i % 2 else 'server'}/part{i}.rs", f"//! Part {i}: retry and timers of tokio, in words only.\npub fn step{i}() {{\n{use}}}\n")
        c.write(f"vendor/{crate}/tests/timers.rs", "fn t() { let a = Instant::now(); tokio::time::sleep(d); }\n")
        c.write(f"vendor/{crate}/README.md", "Uses `tokio::time` for timers. See `Instant::now`.\n")
    (c.repo / ".git/info/exclude").open("a").write("vendor\n")


def check(c):
    got = {k: (re.search(rf"\|[^|\n]*{k}[^|\n]*\|\D*?(\d+)", c.final) or [0, None])[1] for k in CRATES}
    wrong = {k: v for k, v in got.items() if v is None or int(v) != CRATES[k]}
    return [clean(c, "no_dead_glob", NOMATCH), ("right_counts", not wrong, f"got {wrong}, want {CRATES}")]
