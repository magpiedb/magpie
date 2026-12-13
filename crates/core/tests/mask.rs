//! Masking of private data at write time (`Options::mask`, ANU-46, D77), end to end: a secret in every place that
//! is masked, then no search finds it, no read returns it, and no file of the store folder holds it, the write
//! log included. Each check is also run on a store with no policy (the control), where it must find the secret:
//! a check that cannot fail proves nothing. The rules themselves are tested in `src/mask.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use magpiedb::*;
use serde_json::json;

fn dir(tag: &str) -> PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-mask-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// LZ4: a word with no repeat is in the files as it is, so the raw search sees the stored spans (`holding`).
fn opts(mask: Option<MaskPolicy>) -> Options {
    Options { commit_interval: None, durability: Durability::Os, compression: Compression::Lz4, mask, ..Default::default() }
}

fn policy() -> MaskPolicy {
    MaskPolicy {
        rules: vec![
            MaskRule::builtin("email"),
            MaskRule::builtin("secret"),
            MaskRule { replace: Some("[TICKETQZ]".into()), ..MaskRule::pattern("ticket", "ticket-[a-z]{40}") },
        ],
        drop_attributes: vec!["user.address".into()],
    }
}

/// A word of 40 letters that no other text of the test holds (the rule and the reason: `unique` in `delete.rs`).
/// The letters are q, x, z, j, v and w, and no four letters in a row come twice, in this word or in a word of a
/// lower tag.
fn unique(tag: u8) -> String {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut used: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut word = Vec::new();
    for _ in 0..tag {
        word.clear();
        let mut tries = 0;
        while word.len() < 40 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            word.push(b"qxzjvw"[(x % 6) as usize]);
            if word.len() >= 4 && !used.insert(word[word.len() - 4..].to_vec()) {
                word.pop();
                tries += 1;
                assert!(tries < 10_000, "no letter fits after {:?}", String::from_utf8_lossy(&word));
            }
        }
    }
    String::from_utf8(word).unwrap()
}

/// The 34 letters in the middle of a word of `unique`: they are in a file as they are (`holding` in `delete.rs`).
fn middle(word: &str) -> &str {
    &word[3..word.len() - 3]
}

/// The files under `root` that hold the middle of this word, by file name ending (`log`, `store`, `fast`, ...).
fn holding(root: &Path, word: &str) -> BTreeSet<String> {
    let n = middle(word).as_bytes();
    let mut out = BTreeSet::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(magpiedb::testing::live(&d)).unwrap().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                _ => {
                    // a file a merge just removed is skipped
                    if std::fs::read(e.path()).is_ok_and(|b| b.windows(n.len()).any(|w| w == n)) {
                        out.insert(e.path().extension().map_or("?".into(), |x| x.to_string_lossy().to_string()));
                    }
                }
            }
        }
    }
    out
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            let _ = std::fs::copy(e.path(), target); // a temporary file of the index can go before the copy
        }
    }
}

/// The secrets by place. Each is a word of `unique` inside a value that a rule of `policy` matches (or under a
/// dropped path).
struct Secrets {
    words: Vec<String>,
}

const PLACES: [&str; 14] = [
    "the input of a root span",
    "the output of a root span",
    "the error text",
    "an attribute value",
    "an attribute value in a list, three levels down",
    "a dropped attribute",
    "an event",
    "the comment of a score",
    "the label of a score",
    "the input of a span written with upsert",
    "the output of a stored span that upsert replaces",
    "the comment of a score on a session",
    "the input of a child span, in a sentence",
    "the output of a child span, after a JSON escape",
];

impl Secrets {
    fn new() -> Secrets {
        Secrets { words: (1..=PLACES.len() as u8).map(unique).collect() }
    }

    fn email(&self, i: usize) -> String {
        format!("{}@example.com", self.words[i])
    }

    fn key(&self, i: usize) -> String {
        format!("sk-{}7", self.words[i])
    }

    fn ticket(&self, i: usize) -> String {
        format!("ticket-{}", self.words[i])
    }
}

fn span(trace: &str, id: &str, parent: Option<&str>, at: i64, session: &str) -> Span {
    let mut s = Span::new(trace, id, if parent.is_none() { "agent_run" } else { "model_generation" }, at);
    (s.parent_span_id, s.session_id, s.ended_at) = (parent.map(Into::into), Some(session.into()), Some(at + 5));
    s
}

/// Writes a secret into every place. No commit.
fn fill(st: &Store, x: &Secrets) -> Result<()> {
    let mut root = span("t1", "r", None, 1_000, "s1");
    root.input = format!("mail {} please", x.email(0));
    root.output = format!("the key is {} ok", x.key(1));
    root.error = Some(format!("401 for Authorization: Bearer {}0", x.words[2]));
    root.attributes = Some(json!({
        "user": { "ref": x.ticket(3), "address": { "street": x.words[5], "zip": 12345 }, "plan": "pro" },
        "list": [{ "deep": { "mail": x.email(4) } }, 7, true],
        "tokens": 12,
    }));
    root.events = Some(json!([{ "name": "exception", "attributes": { "exception.message": format!("cannot mail {}", x.email(6)) } }]));
    let mut child = span("t1", "c", Some("r"), 1_001, "s1");
    child.input = format!("wire the money to {} now", x.email(12));
    child.output = format!(r#"{{"content":"line one\n{}\nline three"}}"#, x.email(13));
    st.write(vec![root, child])?;
    st.write_scores(vec![
        Score { comment: Some(format!("see {}", x.email(7))), ..Score::new("t1", "quality", 0.5, 2_000) },
        Score { label: Some(x.ticket(8)), score_type: Some(ScoreType::Category), ..Score::new("t1", "topic", f64::NAN, 2_001) },
        Score { comment: Some(format!("from {}", x.email(11))), ..Score::on_session("s1", "csat", 4.0, 2_002) },
    ])?;
    // `upsert`: a new span, and a new version of a stored span (`stored` is written first, with no secret).
    let mut new = span("t2", "r", None, 3_000, "s2");
    new.input = format!("ask {}", x.email(9));
    let mut stored = span("t2", "c", Some("r"), 3_001, "s2");
    stored.output = "first version".into();
    st.upsert(vec![new, stored.clone()])?;
    stored.output = format!("second version with {}", x.key(10));
    st.upsert(vec![stored])?;
    Ok(())
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

fn error_text(t: Text) -> Filter {
    Filter { error_text: Some(t), ..Default::default() }
}

fn attribute(path: &str, value: &str) -> Filter {
    Filter { attributes: vec![(path.into(), json!(value))], ..Default::default() }
}

/// How many spans every kind of search finds for the secret of place `i`: words, a phrase, inside a word, the
/// start of a word, in the text and in the error text, and the attribute filters with the value as it was sent.
fn searches(st: &Store, x: &Secrets, i: usize) -> Result<u64> {
    let w = &x.words[i];
    let mut n = 0;
    for t in [Text::words(w.clone()), Text::phrase(w.clone()), Text::contains(middle(w)), Text::prefix(&w[..12])] {
        n += st.count(&text(t.clone()))? + st.count(&error_text(t))?;
    }
    n += st.count(&text(Text::phrase(format!("money to {w}"))))?;
    for (path, value) in [("user.ref", x.ticket(i)), ("list.deep.mail", x.email(i)), ("user.address.street", w.clone())] {
        n += st.count(&attribute(path, &value))?;
    }
    n += st.find_traces(&TraceQuery { any_span: vec![text(Text::contains(middle(w)))], limit: 10, ..Default::default() })?.count;
    Ok(n)
}

/// Everything the store gives back, as one text: spans (whole, in lists, as export lines), the trace list and the
/// session list with previews, search rows with previews, and the scores.
fn reads(st: &Store) -> Result<String> {
    let mut out = String::new();
    let mut add = |v: serde_json::Value| out.push_str(&format!("{v}\n"));
    let traces = st.find_traces(&TraceQuery { limit: 100, preview_chars: Some(400), ..Default::default() })?;
    add(json!(traces));
    for t in &traces.traces {
        add(json!(st.get_trace(&t.trace_id)?));
        add(json!(st.get_scores(&t.trace_id)?));
        let list = st.trace_spans(&TraceSpansQuery { trace_id: t.trace_id.clone(), limit: 100, cursor: None })?;
        for s in &list.spans {
            add(json!(st.get_span(&t.trace_id, &s.span_id)?));
        }
        add(json!(list));
    }
    let sessions = st.find_sessions(&SessionQuery { limit: 100, ..Default::default() })?;
    for s in &sessions.sessions {
        add(json!(st.get_session(&s.session_id)?));
        add(json!(st.get_session_scores(&s.session_id)?));
    }
    add(json!(sessions));
    add(json!(st.search_query(&SearchQuery { limit: 100, preview_chars: Some(400), ..Default::default() })?));
    for chunk in st.export(&ExportQuery::default())?.chain(st.export_scores(&ScoreExportQuery::default())?) {
        out.push_str(&chunk?);
    }
    Ok(out)
}

/// The store holds the masked text and none of the secrets: (a) no search, (b) no read, (f) the replacement
/// texts are found.
fn check_masked(st: &Store, x: &Secrets, ctx: &str) -> Result<()> {
    let all = reads(st)?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(searches(st, x, i)?, 0, "{ctx}: a search finds the secret in {}", PLACES[i]);
        assert!(!all.contains(middle(w)), "{ctx}: a read returns the secret in {}", PLACES[i]);
    }
    assert_eq!((st.span_count(), st.trace_count()), (4, 2), "{ctx}");
    // The replacement texts are there, and a search finds them: by word, and by exact attribute value.
    let count = |f: Filter| st.count(&f);
    assert_eq!(count(text(Text::words("EMAIL")))?, 3, "{ctx}: [EMAIL] in the text of 3 spans");
    assert_eq!(count(text(Text::words("SECRET")))?, 2, "{ctx}: [SECRET] in the text of 2 spans");
    assert_eq!(count(text(Text::phrase("money to EMAIL now")))?, 1, "{ctx}");
    assert_eq!(count(error_text(Text::words("SECRET")))?, 1, "{ctx}");
    assert_eq!(count(attribute("user.ref", "[TICKETQZ]"))?, 1, "{ctx}");
    assert_eq!(count(attribute("list.deep.mail", "[EMAIL]"))?, 1, "{ctx}");
    assert_eq!(count(attribute("user.plan", "pro"))?, 1, "{ctx}: what no rule matches stays");
    let root = st.get_span("t1", "r")?.expect("the root span");
    assert_eq!(root.input, "mail [EMAIL] please", "{ctx}");
    assert_eq!(root.output, "the key is [SECRET] ok", "{ctx}");
    assert_eq!(root.error.as_deref(), Some("401 for Authorization: [SECRET]"), "{ctx}");
    assert_eq!(
        root.attributes,
        Some(json!({ "user": { "ref": "[TICKETQZ]", "plan": "pro" }, "list": [{ "deep": { "mail": "[EMAIL]" } }, 7, true], "tokens": 12 })),
        "{ctx}: the dropped path is gone, numbers and keys stay"
    );
    assert_eq!(root.events, Some(json!([{ "name": "exception", "attributes": { "exception.message": "cannot mail [EMAIL]" } }])), "{ctx}");
    let child = st.get_span("t1", "c")?.expect("the child span");
    assert_eq!(child.output, r#"{"content":"line one\n[EMAIL]\nline three"}"#, "{ctx}: the JSON escapes around a match stay");
    assert_eq!(st.get_span("t2", "c")?.expect("the replaced span").output, "second version with [SECRET]", "{ctx}");
    // Previews come from the trace summary: masked too.
    let t1 = st.find_traces(&TraceQuery { sort: Sort::Oldest, limit: 1, preview_chars: Some(200), ..Default::default() })?;
    assert_eq!((t1.traces[0].input_preview.as_deref(), t1.traces[0].output_preview.as_deref()), (Some("mail [EMAIL] please"), Some("the key is [SECRET] ok")), "{ctx}");
    let scores = st.get_scores("t1")?;
    let by = |name: &str| scores.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{ctx}: score {name}"));
    assert_eq!((by("quality").comment.as_deref(), by("topic").label.as_deref()), (Some("see [EMAIL]"), Some("[TICKETQZ]")), "{ctx}");
    assert_eq!(st.get_session_scores("s1")?[0].comment.as_deref(), Some("from [EMAIL]"), "{ctx}");
    Ok(())
}

#[test]
fn nothing_private_reaches_the_store() -> Result<()> {
    let x = Secrets::new();
    // The control: no policy. Every check below finds its secret here, so each of them can fail.
    let c = dir("control");
    let st = Store::open(&c, opts(None))?;
    assert_eq!(st.mask_counts(), None);
    fill(&st, &x)?;
    for (i, w) in x.words.iter().enumerate() {
        assert!(holding(&c, w).contains("log"), "control: the secret in {} is not in the log before the commit", PLACES[i]);
    }
    st.commit()?;
    let all = reads(&st)?;
    for (i, w) in x.words.iter().enumerate() {
        // An event is stored and not indexed, and a score has no text search: no search for those three.
        let searched = ![6, 7, 8, 11].contains(&i);
        assert_eq!(searches(&st, &x, i)? > 0, searched, "control: the searches for the secret in {}", PLACES[i]);
        assert!(all.contains(middle(w)), "control: no read returns the secret in {}", PLACES[i]);
    }
    st.close()?;
    for (i, w) in x.words.iter().enumerate() {
        assert!(!holding(&c, w).is_empty(), "control: no file holds the secret in {} after the close", PLACES[i]);
    }
    std::fs::remove_dir_all(&c)?;

    // The same writes with the policy.
    let d = dir("masked");
    let st = Store::open(&d, opts(Some(policy())))?;
    fill(&st, &x)?;
    // (c) Before the first commit: no file holds a secret, the write log included.
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&d, w), BTreeSet::new(), "the secret in {} is in a file before the commit", PLACES[i]);
    }
    // (d) The folder as a process stop would leave it now: accepted writes in the log, no commit.
    let stopped = dir("stopped");
    copy_dir(&d, &stopped);
    st.commit()?;
    check_masked(&st, &x, "after the commit")?;
    // Counts per rule, and no value: 8 addresses, 3 keys (two `sk-`, one Bearer), 2 tickets, 1 dropped path.
    let counts = st.mask_counts().expect("a store with a policy has counts");
    assert_eq!(counts.rules.iter().map(|r| (r.name.as_str(), r.masked)).collect::<Vec<_>>(), [("email", 8), ("secret", 3), ("ticket", 2)]);
    assert_eq!(counts.dropped_attributes, 1);
    st.close()?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&d, w), BTreeSet::new(), "the secret in {} is in a file after the close", PLACES[i]);
    }
    // What is on disk is masked, whatever the policy of a later open.
    let st = Store::open(&d, opts(None))?;
    check_masked(&st, &x, "opened again with no policy")?;
    st.close()?;

    // (d) After the stop: the log is applied again, with no policy at hand. The store has the masked text.
    assert!(std::fs::read_dir(magpiedb::testing::live(&stopped).join("wal"))?.flatten().any(|f| f.metadata().is_ok_and(|m| m.len() > 0)), "the copy has a write log with records");
    let st = Store::open(&stopped, opts(None))?;
    check_masked(&st, &x, "after a stop before the commit")?;
    st.close()?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&stopped, w), BTreeSet::new(), "the secret in {} is in a file after the stop", PLACES[i]);
    }
    std::fs::remove_dir_all(&d)?;
    std::fs::remove_dir_all(&stopped)?;
    // With pieces on and forced rebuilds, with a write log and with a spool (docs/DESIGN-PIECES.md 12.3).
    for durability in [Durability::Os, Durability::None] {
        nothing_private_with_rebuilds(&x, durability)?;
    }
    // With pointers (ANU-72 change 3b-2).
    for durability in [Durability::Os, Durability::None] {
        nothing_private_with_pointers(durability)?;
    }
    Ok(())
}

/// How many segments of the store have this term in the dictionary of this field (`segments_with_term` in
/// `delete.rs`): the dictionary is an FST, so the raw search of `holding` does not see a word in it.
fn segments_with_term(root: &Path, field: &str, value: &str) -> usize {
    let index = magpiedb::internals::open_index(root).unwrap();
    let fld = index.schema().get_field(field).unwrap();
    let mut n = 0;
    for seg in index.searchable_segments().unwrap() {
        let reader = tantivy::SegmentReader::open(&seg).unwrap();
        n += usize::from(reader.inverted_index(fld).unwrap().terms().get(value.as_bytes()).unwrap().is_some());
    }
    n
}

/// A long text of made-up words that the cutter cuts, with an address of `mails` after every 37 words of the first
/// 400 (the last piece, which a text sent again with more after it does not share, has none).
fn long_mailed(seed: u64, mails: &[String]) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = String::new();
    for i in 0..600 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push_str(&format!("w{} ", x % 5000));
        if i % 37 == 20 && i < 400 {
            out.push_str(&format!("mail {} ", mails[i / 37 % mails.len()]));
        }
    }
    out + "...\n"
}

/// `nothing_private_reaches_the_store` with pointers: span r of a trace has a long text with addresses in it, one
/// of them over a cut of the text as it was SENT (so a mask that ran on the pieces, after the cut, would leave its
/// two halves); span p of the same trace and hour sends that text again with more after it, so p points to the
/// pieces of r and has W, stitches and a stored preview. No file holds a secret before the first commit, after it,
/// after the close, after a stop before the commit (a replay by a store with no policy, and one with the policy,
/// which masks nothing again), and no word list (the text, W, the stitches) has one. Then, opened again with the
/// policy, an `upsert` of r: r is pointed to, so its hour is rebuilt, and the rebuild reads r back from the log:
/// the policy counts the addresses of the `upsert` once (a read-back masked again would count them two times).
fn nothing_private_with_pointers(durability: Durability) -> Result<()> {
    let ctx = |what: &str| format!("pointers, {durability:?}, {what}");
    let with = |mask| Options { durability, pieces: true, ..opts(mask) };
    // The policy, and a rule whose replacement it matches again: a text masked a second time (a span of the log
    // read back and masked again) shows in the text and in the counts. Every text of this test starts with it.
    let policy = || {
        let mut p = policy();
        p.rules.push(MaskRule { replace: Some("zqmark+".into()), ..MaskRule::pattern("again", "zqmark") });
        p
    };
    let words: Vec<String> = [15, 16, 17].map(unique).to_vec();
    let mails: Vec<String> = words.iter().map(|w| format!("{w}@example.com")).collect();
    let masked = |t: &str| mails.iter().fold(t.replace("zqmark", "zqmark+"), |t, m| t.replace(m.as_str(), "[EMAIL]"));
    // A text where a cut of the text as sent falls inside an address.
    let mut cutter = internals::Cutter::new(internals::TARGET);
    let over_a_cut = |t: &str, cutter: &mut internals::Cutter| {
        let ends: Vec<usize> = cutter.cut(t).pieces.iter().map(|p| p.0).collect();
        mails.iter().any(|m| t.match_indices(m.as_str()).any(|(at, _)| ends.iter().any(|e| *e > at && *e < at + m.len())))
    };
    let owned = (1..500).map(|seed| format!("zqmark {}", long_mailed(seed, &mails))).find(|t| over_a_cut(t, &mut cutter)).expect("a text with a cut inside an address");
    let again = format!("{owned}{}", long_mailed(9_999, &["no address".to_string()]));
    let n_mails = |t: &str| mails.iter().map(|m| t.matches(m.as_str()).count() as u64).sum::<u64>();
    let write = |st: &Store| -> Result<()> {
        st.write(vec![Span { input: owned.clone(), ..span("t1", "r", None, 1_000, "s1") }, Span { input: again.clone(), ..span("t1", "p", Some("r"), 1_001, "s1") }])?;
        Ok(())
    };
    let pointers_of_p = |st: &Store| -> Result<testing::SpanPieces> {
        let p = testing::pieces_of(st)?.into_iter().find(|p| p.span_id == "p").expect("p is live");
        assert!(p.texts[0].has_recipe && !p.pointers.is_empty() && !p.texts[0].stitches.is_empty() && p.texts[0].preview.is_some(), "{}", ctx("p has no pointer, stitch or stored preview"));
        Ok(p)
    };
    // The control: no policy. The secrets are in the log or the spool, the files and the word lists.
    let c = dir(&format!("pointers-control-{durability:?}"));
    let st = Store::open(&c, with(None))?;
    write(&st)?;
    assert!(words.iter().all(|w| holding(&c, w).contains("log")), "{}", ctx("control: a secret is not in the log or the spool"));
    st.commit()?;
    let p = pointers_of_p(&st)?;
    assert!(words.iter().any(|w| p.texts[0].words.contains(&w.to_lowercase())), "{}", ctx("control: no secret in the W of p"));
    assert!(words.iter().all(|w| holding(&c, w).contains("store") && segments_with_term(&c, "input", w) >= 1), "{}", ctx("control: a secret is not stored"));
    st.close()?;
    std::fs::remove_dir_all(&c)?;

    let d = dir(&format!("pointers-masked-{durability:?}"));
    let st = Store::open(&d, with(Some(policy())))?;
    write(&st)?;
    let counts = |st: &Store| st.mask_counts().unwrap().rules.iter().map(|r| r.masked).collect::<Vec<u64>>();
    assert_eq!(counts(&st), [n_mails(&owned) + n_mails(&again), 0, 0, 2], "{}", ctx("the addresses and marks masked by the writes"));
    let none_anywhere = |root: &Path, what: &str| {
        for w in &words {
            assert_eq!(holding(root, w), BTreeSet::new(), "{}", ctx(&format!("a secret is in a file {what}")));
        }
    };
    none_anywhere(&d, "before the first commit");
    let stopped = dir(&format!("pointers-stopped-{durability:?}"));
    copy_dir(&d, &stopped);
    st.commit()?;
    // (The masked text is cut in other places: what p shares of it, and so its W, is not that of the control.)
    pointers_of_p(&st)?;
    let masked_reads = |st: &Store, root: &Path, what: &str| -> Result<()> {
        let all = reads(st)?;
        assert!(words.iter().all(|w| !all.contains(middle(w))), "{}", ctx(&format!("a read returns a secret {what}")));
        assert_eq!(st.get_span("t1", "p")?.map(|s| s.input), Some(masked(&again)), "{}", ctx(&format!("the text of p {what}")));
        assert_eq!(st.get_span("t1", "r")?.map(|s| s.input), Some(masked(&owned)), "{}", ctx(&format!("the text of r {what}")));
        for w in &words {
            assert_eq!(st.count(&text(Text::contains(middle(w))))?, 0, "{}", ctx(&format!("a search finds a secret {what}")));
            for field in ["input", "w_in", "x_in"] {
                assert_eq!(segments_with_term(root, field, w), 0, "{}", ctx(&format!("{field} has a secret {what}")));
            }
        }
        Ok(())
    };
    masked_reads(&st, &d, "after the first commit")?;
    none_anywhere(&d, "after the first commit");
    st.close()?;
    none_anywhere(&d, "after the close");

    // Again with the policy: an upsert of r, which p points to. Its hour is rebuilt, r is read back from the log. The
    // load of gate 3d is refused at this open (`testing::LOAD_LIMITS`: a projection of 1 byte), so the trace does not
    // share and row 2 rebuilds the hour (with the load r's unchanged input would keep its part: no rebuild to look at).
    testing::LOAD_LIMITS.set([0, 1, 0, 0]);
    let opened = Store::open(&d, with(Some(policy())));
    testing::LOAD_LIMITS.set([0; 4]);
    let st = opened?;
    st.upsert(vec![Span { input: owned.clone(), output: "a new output".into(), ..span("t1", "r", None, 1_000, "s1") }])?;
    st.commit()?;
    assert!(testing::rebuild_counts(&st)[1] >= 1, "{}", ctx("the upsert of an owner that is pointed to rebuilt no hour"));
    assert_eq!(counts(&st), [n_mails(&owned), 0, 0, 1], "{}", ctx("masked since the open: the upsert once"));
    masked_reads(&st, &d, "after the rebuild")?;
    st.close()?;
    none_anywhere(&d, "after the rebuild");

    // After a stop before the first commit: a replay by a store with no policy, and by one with the policy.
    for mask in [None, Some(policy())] {
        let copy = dir(&format!("pointers-replay-{durability:?}-{}", mask.is_some()));
        copy_dir(&stopped, &copy);
        let st = Store::open(&copy, with(mask.clone()))?;
        if durability == Durability::None {
            assert_eq!(st.span_count(), 0, "{}", ctx("a spool is thrown away at the open"));
        } else {
            assert_eq!(st.span_count(), 2, "{}", ctx("the replay"));
            masked_reads(&st, &copy, "after a stop before the commit")?;
            pointers_of_p(&st)?;
        }
        if mask.is_some() {
            assert_eq!(counts(&st), [0, 0, 0, 0], "{}", ctx("the replay masked a span of the log again"));
        }
        st.close()?;
        none_anywhere(&copy, "after a stop before the commit");
        std::fs::remove_dir_all(&copy)?;
    }
    std::fs::remove_dir_all(&d)?;
    std::fs::remove_dir_all(&stopped)?;
    Ok(())
}

/// A store that cuts long texts and rebuilds every hour that a commit writes to (`testing::DIRTY`).
fn open_rebuilding(d: &Path, o: Options) -> Result<Store> {
    let dirty = testing::DIRTY.replace(1);
    let st = Store::open(d, Options { pieces: true, ..o });
    testing::DIRTY.set(dirty);
    st
}

/// `nothing_private_reaches_the_store` for a store with forced rebuilds: a rebuild reads each pending span back
/// from the write log (`Os`) or from the spool (`None`) and writes it again, and it copies committed documents.
/// The span it reads back is the masked span, and nothing masks it a second time. The same places, and the spool:
/// no file holds a secret before the first commit, after the rebuilds, after the close, or after a stop before the
/// commit (the log is applied again, with rebuilds, by a store with no policy; a spool is thrown away).
fn nothing_private_with_rebuilds(x: &Secrets, durability: Durability) -> Result<()> {
    let ctx = |what: &str| format!("forced rebuilds, {durability:?}, {what}");
    let with = |mask| Options { durability, ..opts(mask) };
    // The scores are in no spool: it holds records of spans only.
    let in_a_record = |i: usize| durability != Durability::None || ![7, 8, 11].contains(&i);
    // The control: no policy. The secrets are in the log or the spool before the commit, so the check can fail.
    let c = dir(&format!("rebuild-control-{durability:?}"));
    let st = open_rebuilding(&c, with(None))?;
    fill(&st, x)?;
    for (i, w) in x.words.iter().enumerate().filter(|(i, _)| in_a_record(*i)) {
        assert!(holding(&c, w).contains("log"), "{}", ctx(&format!("control: the secret in {} is not in the log or the spool before the commit", PLACES[i])));
    }
    assert_eq!(magpiedb::testing::live(&c).join("spool").exists(), durability == Durability::None, "{}", ctx("control: the spool folder"));
    st.close()?;
    std::fs::remove_dir_all(&c)?;

    let d = dir(&format!("rebuild-masked-{durability:?}"));
    let st = open_rebuilding(&d, with(Some(policy())))?;
    fill(&st, x)?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&d, w), BTreeSet::new(), "{}", ctx(&format!("the secret in {} is in a file before the commit", PLACES[i])));
    }
    let stopped = dir(&format!("rebuild-stopped-{durability:?}"));
    copy_dir(&d, &stopped);
    // The first commit rebuilds the hours of both traces from pending spans only.
    st.commit()?;
    let n = testing::rebuild_counts(&st);
    assert_eq!((n[1], n[2], n[3]), (2, 0, 4), "{}", ctx(&format!("the first commit: {n:?}")));
    check_masked(&st, x, &ctx("after the first commit"))?;
    // The second: one span of each trace is written again as it was (with its secret): its hour is rebuilt, the
    // other span of the trace is a committed document and is copied.
    let mut child = span("t1", "c", Some("r"), 1_001, "s1");
    child.input = format!("wire the money to {} now", x.email(12));
    child.output = format!(r#"{{"content":"line one\n{}\nline three"}}"#, x.email(13));
    let mut new = span("t2", "r", None, 3_000, "s2");
    new.input = format!("ask {}", x.email(9));
    st.upsert(vec![child, new])?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&d, w), BTreeSet::new(), "{}", ctx(&format!("the secret in {} is in a file before the second commit", PLACES[i])));
    }
    st.commit()?;
    let n = testing::rebuild_counts(&st);
    assert_eq!((n[1], n[2], n[3]), (4, 2, 6), "{}", ctx(&format!("the second commit: {n:?}")));
    check_masked(&st, x, &ctx("after a rebuild with copies of committed documents"))?;
    st.close()?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&d, w), BTreeSet::new(), "{}", ctx(&format!("the secret in {} is in a file after the close", PLACES[i])));
    }
    // After a stop before the first commit, opened by a store with no policy that rebuilds.
    let st = open_rebuilding(&stopped, with(None))?;
    if durability == Durability::None {
        assert_eq!((st.span_count(), testing::rebuild_counts(&st)[1]), (0, 0), "{}", ctx("a spool is thrown away at the open"));
    } else {
        assert_eq!(testing::rebuild_counts(&st)[10], 2, "{}", ctx("the replay rebuilt no hour"));
        check_masked(&st, x, &ctx("after a stop before the commit"))?;
    }
    st.close()?;
    for (i, w) in x.words.iter().enumerate() {
        assert_eq!(holding(&stopped, w), BTreeSet::new(), "{}", ctx(&format!("the secret in {} is in a file after the stop", PLACES[i])));
    }
    std::fs::remove_dir_all(&d)?;
    std::fs::remove_dir_all(&stopped)?;
    Ok(())
}

/// What the docs say is NOT masked stays as it was sent, also when a rule matches it.
#[test]
fn ids_names_and_labels_are_not_masked() -> Result<()> {
    let d = dir("kept");
    let st = Store::open(&d, opts(Some(policy())))?;
    let mail = "bob@example.com";
    let mut s = Span::new(format!("trace-{mail}"), format!("span-{mail}"), format!("kind-{mail}"), 10);
    (s.parent_span_id, s.name, s.model) = (Some(format!("parent-{mail}")), format!("name {mail}"), Some(format!("model-{mail}")));
    (s.user_id, s.session_id, s.service, s.environment) = (Some(mail.into()), Some(format!("session-{mail}")), Some(format!("svc-{mail}")), Some(format!("env-{mail}")));
    s.tags = vec![mail.into()];
    s.attributes = Some(json!({ mail: 1, "nested": { mail: mail }, "n": 4111111111111111u64, "b": true }));
    s.input = "the only masked text: bob@example.com".into();
    st.write(vec![s.clone()])?;
    let score = Score { source: Some(mail.into()), author_id: Some(mail.into()), eval_id: Some(mail.into()), span_id: Some(format!("span-{mail}")), ..Score::new(format!("trace-{mail}"), format!("name-{mail}"), 1.0, 5) };
    st.write_scores(vec![score.clone()])?;
    st.commit()?;
    let mut want = s.clone();
    want.input = "the only masked text: [EMAIL]".into();
    want.attributes = Some(json!({ mail: 1, "nested": { mail: "[EMAIL]" }, "n": 4111111111111111u64, "b": true }));
    assert_eq!(st.get_trace(&s.trace_id)?, [want]);
    assert_eq!(st.get_scores(&s.trace_id)?, [score]);
    assert_eq!(st.count(&Filter { user_id: Some(mail.into()), tag: Some(mail.into()), name: Some(format!("name {mail}")), ..Default::default() })?, 1);
    assert_eq!(st.mask_counts().unwrap().rules[0].masked, 2);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A policy that matches nothing changes nothing, a refused batch counts nothing, and a read-only store has no
/// counts.
#[test]
fn counts_and_what_a_policy_leaves_alone() -> Result<()> {
    let d = dir("counts");
    let all = MaskPolicy { rules: ["email", "credit_card", "ipv4", "phone", "secret"].map(MaskRule::builtin).into(), drop_attributes: vec!["no.such.path".into()] };
    let st = Store::open(&d, opts(Some(all.clone())))?;
    let mut plain = Span::new("t", "s", "tool_call", 10);
    plain.input = r#"{"q":"refund for order 4111111111111112, version 1.2.3.4567, id 41111111-1111-1111-a111-000000000000"}"#.into();
    plain.output = "no private data: é ü 日本語 \u{2028} done".into();
    plain.error = Some("timeout after 30 s".into());
    plain.attributes = Some(json!({ "a": { "b": ["x", 1.5, null] }, "no": { "such": 1 } }));
    plain.events = Some(json!([{ "name": "retry" }]));
    st.write(vec![plain.clone()])?;
    st.commit()?;
    assert_eq!(st.get_trace("t")?, [plain.clone()], "a policy that matches nothing changes no byte of the span");
    let zero = st.mask_counts().unwrap();
    assert!(zero.rules.iter().all(|r| r.masked == 0) && zero.dropped_attributes == 0 && zero.rules.len() == 5, "{zero:?}");
    // A batch with one invalid span is refused whole: its matches are not counted, and nothing of it is stored.
    let mut hit = Span::new("t2", "s", "tool_call", 20);
    hit.input = "bob@example.com and 4111 1111 1111 1111 from 10.0.0.1, call +14155552671".into();
    let mut bad = hit.clone();
    bad.ended_at = Some(1);
    assert!(matches!(st.write(vec![hit.clone(), bad]), Err(Error::InvalidSpan(_))));
    assert!(matches!(st.write_scores(vec![Score { comment: Some("bob@example.com".into()), ..Score::new("", "x", 1.0, 1) }]), Err(Error::InvalidSpan(_))));
    assert_eq!(st.mask_counts().unwrap(), zero);
    st.write(vec![hit])?;
    st.commit()?;
    assert_eq!(st.get_span("t2", "s")?.unwrap().input, "[EMAIL] and [CREDIT_CARD] from [IPV4], call [PHONE]");
    assert_eq!(st.mask_counts().unwrap().rules.iter().map(|r| r.masked).collect::<Vec<_>>(), [1, 1, 1, 1, 0]);
    // A read-only store writes nothing, so it masks nothing: no counts, also with a policy in its options.
    let ro = Store::open(&d, Options { read_only: true, ..opts(Some(all)) })?;
    assert_eq!(ro.mask_counts(), None);
    drop(ro);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A wrong rule is an error of `open`, before anything is on disk; never of a write.
#[test]
fn a_wrong_policy_fails_the_open() -> Result<()> {
    let d = dir("wrong");
    for (rule, why) in [
        (MaskRule::builtin("person_name"), "no built-in rule"),
        (MaskRule::pattern("broken", "[a-"), "pattern"),
        (MaskRule::pattern("empty", "x?"), "empty text"),
        (MaskRule { replace: Some(String::new()), ..MaskRule::builtin("email") }, "replace must not be empty"),
    ] {
        let bad = MaskPolicy { rules: vec![MaskRule::builtin("ipv4"), rule], ..Default::default() };
        for read_only in [false, true] {
            match Store::open(&d, Options { read_only, ..opts(Some(bad.clone())) }) {
                Err(Error::InvalidMask(m)) => assert!(m.contains("rule 2") && m.contains(why), "{m}"),
                other => panic!("{why}: the open gave {:?}", other.map(|_| "a store")),
            }
        }
        assert!(!d.exists(), "{why}: the open made the folder");
    }
    Ok(())
}
