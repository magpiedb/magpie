// The look of the stop rule of gate 8 (docs/pack-design.md section 13, row 8): "the planted text in any file".
// It reads EVERY file under a store folder, and unpacks every part that it can:
//
// 1. the bytes as they are;
// 2. every zstd frame that starts anywhere in a file: the blocks of stored spans, of the packed index files, of the
//    columns, and the parts of a pack that are one packed block (start text, directory, tables, pages, blocks);
// 3. every pack file, through the reader of the engine: each row of each frame (a frame needs its start text), the
//    start text, every word of list 1, every popular block;
// 4. both indexes through Tantivy: every word of every word list, every stored document (a deleted one too), every
//    word of a text column.
//
// A test file includes this file. The planted words: `PLANTED`.

/// Made-up words that no other text of a test has. Each letter is in a word once, so no four letters come twice
/// and no packer writes a part of a word as a pointer to another part.
const PLANTED: [&str; 8] = [
    "zqxjkvbpgwfhmdlcrtnsye",
    "kvjqzxwbfpghdmclntrsya",
    "xjzqvkpbwgfmhlcdtrsnyo",
    "jzkqxvgwbpfhcmdlrntsyu",
    "vqzkjxbgpwhfdmlctnrsyi",
    "qkzxvjwgpbhfmcdlrstnye",
    "bqzjxkvwgpfhdmclrntsoa",
    "gqxzjvkbwpfhmdclnrtsyu",
];

/// What the look searches for a planted word: the word without its first three and its last three letters. A list
/// of words leaves out the first bytes that a word shares with the word before it, and a packer can write the ends
/// of a word as pointers.
fn needle(word: &str) -> Vec<u8> {
    word.as_bytes()[3..word.len() - 3].to_vec()
}

fn has(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

/// Every file under `root`, with its path from there. A file that is gone at the read is left out: Tantivy removes
/// temporary files at any time.
fn every_file(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => todo.push(path),
                Ok(_) => {
                    if let Ok(bytes) = std::fs::read(&path) {
                        out.push((path.strip_prefix(root).unwrap().to_string_lossy().to_string(), bytes));
                    }
                }
                Err(_) => {}
            }
        }
    }
    out.sort();
    out
}

/// What the look read: so a test can say that it did unpack something.
#[derive(Default, Debug)]
struct Looked {
    files: usize,
    zstd_frames: usize,
    packs: usize,
    pack_rows: usize,
    pack_words: usize,
    terms: usize,
    documents: usize,
}

/// The places under `root` that hold one of the words: "<how>: <file>: <word>".
fn found(root: &std::path::Path, words: &[&str]) -> (std::collections::BTreeSet<String>, Looked) {
    look_into(root, words, true)
}

/// `found`. `indexes` false: without part 4, which opens the segments that `meta.json` names one after the other. For a
/// folder whose store works meanwhile: a merge can remove a segment between the two.
fn look_into(root: &std::path::Path, words: &[&str], indexes: bool) -> (std::collections::BTreeSet<String>, Looked) {
    use magpiedb::internals::pack::{format, read::Pack};
    let needles: Vec<(String, Vec<u8>)> = words.iter().map(|w| (w.to_string(), needle(w))).collect();
    let mut out = std::collections::BTreeSet::new();
    let mut looked = Looked::default();
    let mut see = |how: &str, file: &str, bytes: &[u8]| {
        for (word, n) in &needles {
            if has(bytes, n) {
                out.insert(format!("{how}: {file}: {word}"));
            }
        }
    };
    for (name, bytes) in every_file(root) {
        looked.files += 1;
        // 1. As they are.
        see("the bytes", &name, &bytes);
        // 2. Every zstd frame, wherever it starts.
        for at in 0..bytes.len().saturating_sub(3) {
            if bytes[at..at + 4] != format::ZSTD {
                continue;
            }
            let mut plain = Vec::new();
            if let Ok(mut d) = zstd::stream::read::Decoder::with_buffer(&bytes[at..]) {
                d = d.single_frame();
                // A frame that needs a start text, or bytes that only look like a frame: what came out is read too.
                let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut d, 256 << 20), &mut plain);
            }
            if !plain.is_empty() {
                looked.zstd_frames += 1;
                see("a packed block", &name, &plain);
            }
        }
        // 3. A pack file, whatever its name is.
        if !bytes.ends_with(format::MAGIC) {
            continue;
        }
        let Ok(foot) = format::Footer::read(bytes.len() as u64, |at, n| Ok(bytes[at as usize..at as usize + n].to_vec())) else { continue };
        let pack = match Pack::open(Box::new(bytes.clone()), foot.id, foot.generation) {
            Ok(pack) => pack,
            Err(e) => panic!("{name} ends as a pack and no reader takes it: {e}"),
        };
        looked.packs += 1;
        see("the start text of a pack", &name, pack.start());
        for frame in 0..pack.frames().len() {
            let texts = pack.frame(frame).unwrap_or_else(|e| panic!("{name}: frame {frame}: {e}"));
            for row in texts.rows() {
                looked.pack_rows += 1;
                see("a row of a pack", &name, texts.rest(row).unwrap());
                see("a row of a pack", &name, texts.output(row).unwrap());
            }
        }
        let mut words_seen = Vec::new();
        pack.all_lists(|word, _, _| words_seen.push(word.to_vec()), |_, _, _, _, _| {}).unwrap_or_else(|e| panic!("{name}: its lists: {e}"));
        for word in &words_seen {
            looked.pack_words += 1;
            see("a word of a pack", &name, word);
        }
        for block in 0..pack.blocks() {
            see("a popular block of a pack", &name, pack.block_text(block).as_bytes());
        }
    }
    if !indexes {
        return (out, looked);
    }
    // 4. Both indexes, through Tantivy.
    let live = magpiedb::internals::live_folder(root).unwrap_or_else(|_| root.to_path_buf());
    for (which, dir) in [("spans", live.clone()), ("traces", live.join("traces"))] {
        let Ok(index) = magpiedb::internals::open_index(&dir) else { continue };
        let schema = index.schema();
        for segment in index.searchable_segments().unwrap() {
            let name = format!("{which} segment {}", segment.id().short_uuid_string());
            let seg = tantivy::SegmentReader::open(&segment).unwrap();
            for (field, entry) in schema.fields() {
                if !entry.is_indexed() {
                    continue;
                }
                let Ok(inv) = seg.inverted_index(field) else { continue };
                let mut terms = inv.terms().stream().unwrap();
                while terms.advance() {
                    looked.terms += 1;
                    see("a word of a word list", &name, terms.key());
                }
            }
            let stored = seg.get_store_reader(1).unwrap();
            for doc in 0..seg.max_doc() {
                let d: tantivy::TantivyDocument = stored.get(doc).unwrap();
                looked.documents += 1;
                see("a stored document", &name, tantivy::Document::to_json(&d, &schema).as_bytes());
            }
            for (_, entry) in schema.fields().filter(|(_, e)| e.is_fast()) {
                let column = entry.name();
                for handle in seg.fast_fields().dynamic_column_handles(column).unwrap_or_default() {
                    let column_words = match handle.open() {
                        Ok(tantivy::columnar::DynamicColumn::Str(c)) => {
                            let mut all = Vec::new();
                            let mut stream = c.dictionary().stream().unwrap();
                            while stream.advance() {
                                all.push(stream.key().to_vec());
                            }
                            all
                        }
                        Ok(tantivy::columnar::DynamicColumn::Bytes(c)) => {
                            let mut all = Vec::new();
                            let mut stream = c.dictionary().stream().unwrap();
                            while stream.advance() {
                                all.push(stream.key().to_vec());
                            }
                            all
                        }
                        _ => Vec::new(),
                    };
                    for word in column_words {
                        looked.terms += 1;
                        see(&format!("a word of the column {column}"), &name, &word);
                    }
                }
            }
        }
    }
    (out, looked)
}
