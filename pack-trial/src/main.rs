//! The tight pack (crates/core/docs/pack-design.md). A prototype, not product code.
//! Commands: see `main` at the end. Everything big is under tmp/.
#![allow(clippy::type_complexity, clippy::too_many_arguments)]
use magpiedb::{Error, Result};

#[allow(dead_code)]
#[path = "../crates/core/src/contains.rs"]
mod contains;
#[allow(dead_code)]
#[path = "../crates/core/src/tokenizer.rs"]
mod tokenizer;

mod ask;
mod build;
mod damage;
mod facts;
mod format;
mod purge;
mod questions;
mod read;
mod rules;
mod runs;
mod scan;
mod search;
mod stores;
mod synth;
mod util;
mod write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let s = |i: usize| a.get(i).map(String::as_str).unwrap_or_else(|| panic!("argument {i} is missing"));
    let n = |i: usize| s(i).parse::<u64>().unwrap_or_else(|_| panic!("argument {i} is not a number"));
    let out = match s(1) {
        // live <source> <folder>: the store of today, pieces on, with every text.
        "live" => stores::live(s(2), s(3)),
        // prep <source> <folder> <plain bytes at which a run is cut, 0 = the one of the format>: the runs, in the order
        // of the pack, with their sharing (once per data set).
        "prep" => runs::prep(s(2), s(3), if n(4) == 0 { runs::CUT } else { n(4) as usize }).map(|v| println!("{v}")),
        // replace <folder> <new folder>: the same data set after 1 span in 200 was written again.
        "replace" => build::replace(s(2), s(3)),
        // make <folder> <name> <MiB of new text per pack, 0 = one pack> <% of the traces that stay live> <kind> [like <name> | cluster]
        // kind: a = lists 2 to 8 with runs and a number, b = no such list, c = with the rows of the common keys
        "make" => build::make(s(2), s(3), n(4) << 20, n(5), s(6), a.get(7).map(String::as_str), a.get(8).map(String::as_str)),
        // purge <folder> <name> <new name>: the layout with no text of a row that has no document.
        "purge" => purge::of_a_layout(s(2), s(3), s(4)),
        // check <folder> <name>: every row rebuilt = the source; all lists again from the whole texts.
        "check" => ask::check(s(2), s(3)),
        // questions <folder> <seed> <per family>
        "questions" => questions::make(s(2), n(3), n(4) as usize),
        // ask <folder> <name>: every question, every kind of answer, pack = live.
        "ask" => ask::ask(s(2), s(3)),
        // time <folder> <repetitions> <name> ..: for timed.sh
        "time" => ask::time(s(2), n(3) as usize, &a[4..]),
        "unit" => { util::bits(); format::rows_of_a_run(); format::longest_word(); format::schemas(); build::rows_of_a_pack(); println!("unit tests: ok"); Ok(()) }
        // synth <first seed> <seeds>: small random stores, the cases of the reviews.
        "synth" => synth::run_all(n(2), n(3)),
        // rules <seed> <texts>: how a text becomes parts, and what is refused: this program and the engine.
        "rules" => rules::same(n(2), n(3)),
        // digest <pack>: reads everything. damage <pack> <n>: with one changed bit, or cut. craft <pack> <folder>: with
        // right checksums and wrong numbers.
        "digest" => damage::digest(s(2)).map(|d| println!("{d:016x}")),
        "damage" => damage::damage(s(2), n(3)),
        "craft" => damage::craft(s(2), s(3)),
        c => panic!("no command {c}"),
    };
    if let Err(e) = out {
        eprintln!("FAILED: {e}");
        std::process::exit(1);
    }
}
