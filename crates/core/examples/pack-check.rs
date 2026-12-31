//! The tool `check` of the tight pack (ANU-157, gate 2): the check before a publish, for one pack file.
//!
//! ```sh
//! cargo run --release -p magpiedb --example pack-check -- <file.pack> [<rows.ndjson>]
//! ```
//!
//! With the file alone it tests the form of the file, and its lists, blocks and masks against its own texts. With
//! `rows.ndjson` it also compares every row and the times of the frames: one line for each row of the pack, in the
//! order of the rows: a span as JSON (`input`, `output`, `startedAt`), or an empty line for a row with no document.
//!
//! It prints numbers only, never a text of the pack. Exit 0: the file is right. Exit 1: it is not, with the reason.
//! Not in the published crate (`exclude` in `Cargo.toml`): no store uses packs yet.

use std::io::BufRead;
use std::path::Path;
use std::process::ExitCode;

use magpiedb::internals::pack::check::{check, check_alone, Text};
use magpiedb::internals::pack::format::{Fault, Footer, Res};

fn run(file: &Path, rows: Option<&Path>) -> Res<String> {
    let tmp = std::env::temp_dir();
    let c = match rows {
        None => check_alone(file, &tmp)?,
        Some(rows) => {
            // The id and the generation are those of the file: the tool has no store that names another.
            let bytes = std::fs::File::open(file)?;
            let foot = Footer::read(bytes.metadata()?.len(), |at, n| {
                use std::io::{Read, Seek, SeekFrom};
                let (mut b, mut f) = (vec![0; n], &bytes);
                f.seek(SeekFrom::Start(at))?;
                f.read_exact(&mut b)?;
                Ok(b)
            })?;
            let mut lines = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(rows)?).split(b'\n');
            let c = check(file, &tmp, foot.id, foot.generation, foot.rows, &mut |row: u32| {
                let Some(line) = lines.next() else { return Err(Fault::Differs(format!("the source has no line for row {row}"))) };
                let line = line?;
                if line.iter().all(u8::is_ascii_whitespace) {
                    return Ok(None);
                }
                // JSON from outside goes through the reader of the engine (D105).
                let s: magpiedb::Span = magpiedb::internals::read_json(&line).map_err(|e| Fault::Differs(format!("the line of row {row} of the source is no span: {e}")))?;
                Ok(Some(Text { input: s.input, output: s.output, started_at: s.started_at }))
            })?;
            // The tool reads the source line by line, so it knows only now if the source has rows that the pack has not.
            if lines.next().is_some() {
                return Err(Fault::Differs(format!("the source has more lines than the {} rows of the pack", c.rows)));
            }
            c
        }
    };
    Ok(serde_json::json!({
        "rows": c.rows, "empty_rows": c.empty_rows, "runs": c.runs, "frames": c.frames, "whole_text": c.whole_text, "words": c.words, "common_words": c.common_words,
        "word_rows": c.word_rows, "lists": c.lists.iter().map(|l| serde_json::json!({"keys": l[0], "common": l[1], "rows_of_common_keys": l[2], "runs_of_other_keys": l[3]})).collect::<Vec<_>>(),
        "lists_not_read": c.lists_not_read, "popular_blocks": c.blocks, "rows_of_popular_blocks": c.block_rows, "compared_with_a_source": rows.is_some()
    })
    .to_string())
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() || a.len() > 2 || a[0].starts_with('-') {
        eprintln!("usage: pack-check <file.pack> [<rows.ndjson>]");
        return ExitCode::from(2);
    }
    match run(Path::new(&a[0]), a.get(1).map(Path::new)) {
        Ok(numbers) => {
            println!("{numbers}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("FAILED: {e}");
            ExitCode::from(1)
        }
    }
}
