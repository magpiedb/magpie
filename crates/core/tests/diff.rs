//! Run diff (ANU-110): `Store::diff_traces`. Each test is one question of a developer ("it worked yesterday, it
//! fails today, why?") with two runs made so that only the rule under test gives the answer: the same runs, a tool
//! changed at step 3, an extra retry step, an error only in B, a slow step, other models, a difference deep in
//! nested children, texts that differ only in ids and times, and the bounds (steps, text, a deep chain).
//!
//! Run: `cargo test --release -p magpiedb --test diff`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use magpiedb::*;
use serde_json::json;

/// A new empty folder of this test process, made at once (never one that another run left).
fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-diff-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&d).expect("a new folder");
    d
}

struct Fixture {
    st: Store,
    dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str, spans: Vec<Span>) -> Fixture {
        let dir = dir(tag);
        let st = Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
        st.write(spans).unwrap();
        st.commit().unwrap();
        Fixture { st, dir }
    }

    fn diff(&self, a: &str, b: &str) -> TraceDiff {
        self.st.diff_traces(&DiffQuery { a: a.into(), b: b.into(), ..Default::default() }).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A span of a run: the trace id, the span id (made unique per trace by the caller), a parent, kind and name, start
/// and end, input and output.
#[allow(clippy::too_many_arguments)]
fn sp(trace: &str, id: &str, parent: Option<&str>, kind: &str, name: &str, at: i64, end: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, format!("{trace}-{id}"), kind, at);
    s.parent_span_id = parent.map(|p| format!("{trace}-{p}"));
    s.name = name.into();
    s.ended_at = Some(end);
    s.input = input.into();
    s.output = output.into();
    s
}

fn model(mut s: Span, m: &str, tokens: (u64, u64), cost: f64) -> Span {
    s.model = Some(m.into());
    (s.input_tokens, s.output_tokens) = tokens;
    s.cost = Some(cost);
    s
}

fn tool(mut s: Span, name: &str) -> Span {
    s.attributes = Some(json!({"gen_ai.tool.name": name}));
    s
}

fn failed(mut s: Span, error: &str) -> Span {
    s.status = Status::Error;
    s.error = Some(error.into());
    s
}

/// The run that worked: the agent plans with a model, looks the order up with a tool, and answers with the model.
/// `t0` moves every time (a run of another day).
fn good_run(trace: &str, t0: i64) -> Vec<Span> {
    vec![
        sp(trace, "r", None, "agent_run", "support", t0, t0 + 4000, "where is my order 42?", "it ships tomorrow"),
        model(sp(trace, "m1", Some("r"), "model_generation", "chat gpt-x", t0 + 100, t0 + 600, "plan: where is my order 42?", "call lookup"), "gpt-x", (100, 50), 0.001),
        tool(sp(trace, "t1", Some("r"), "tool_call", "execute_tool lookup", t0 + 700, t0 + 900, "{\"order\": 42}", "ships tomorrow"), "lookup"),
        model(sp(trace, "m2", Some("r"), "model_generation", "chat gpt-x", t0 + 1000, t0 + 1500, "answer with: ships tomorrow", "it ships tomorrow"), "gpt-x", (120, 30), 0.0012),
    ]
}

/// The run `good_run`, with the span `id` changed by `f`.
fn changed(trace: &str, t0: i64, id: &str, mut f: impl FnMut(Span) -> Span) -> Vec<Span> {
    good_run(trace, t0).into_iter().map(|s| if s.span_id == format!("{trace}-{id}") { f(s) } else { s }).collect()
}

fn names(d: &TraceDiff, row: usize) -> (Option<String>, Option<String>) {
    let r = &d.alignment[row];
    (r.a.map(|i| d.a.steps[i].span_id.clone()), r.b.map(|j| d.b.steps[j].span_id.clone()))
}

#[test]
fn the_same_run_on_another_day_has_no_difference() {
    let mut spans = good_run("a", 1_000_000);
    spans.extend(good_run("b", 9_000_000)); // other ids and times, the same steps
    let fx = Fixture::new("same", spans);
    let d = fx.diff("a", "b");
    assert_eq!(d.first_difference, None, "{d:#?}");
    assert!(d.same_input);
    assert_eq!(d.counts, DiffCounts { same: 4, changed: 0, only_a: 0, only_b: 0 });
    assert!(d.alignment.iter().all(|r| r.change == Change::Same && r.differs.is_empty() && r.same_except_ids.is_empty()));
    // Steps in tree order: the root, then its children by start.
    let order: Vec<&str> = d.b.steps.iter().map(|s| s.span_id.as_str()).collect();
    assert_eq!(order, ["b-r", "b-m1", "b-t1", "b-m2"]);
    assert_eq!(d.b.steps.iter().map(|s| (s.index, s.depth, s.offset_ms)).collect::<Vec<_>>(), [(0, 0, 0), (1, 1, 100), (2, 1, 700), (3, 1, 1000)]);
    assert_eq!(d.b.steps[2].tool.as_deref(), Some("lookup"));
    assert_eq!((d.a.step_count, d.a.span_count, d.a.truncated, d.a.duration_ms, d.a.errors), (4, 4, false, 4000, 0));
    assert_eq!((d.a.input_tokens, d.a.output_tokens, d.a.cost), (220, 80, Some(0.0022)));
    // A trace with itself.
    assert_eq!(fx.diff("a", "a").first_difference, None);
    assert_eq!(d.thresholds, DiffThresholds::DEFAULT);
}

#[test]
fn a_tool_changed_at_step_3() {
    let mut spans = good_run("a", 1000);
    spans.extend(changed("b", 1000, "t1", |s| tool(Span { name: "execute_tool search".into(), ..s }, "search")));
    // Without the attribute: the name tells the tools apart.
    spans.extend(changed("c", 1000, "t1", |s| Span { name: "execute_tool search".into(), attributes: None, ..s }));
    spans.extend(good_run("n", 1000).into_iter().map(|s| Span { attributes: None, ..s }));
    let fx = Fixture::new("tool", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.row, f.change, f.differs.clone(), f.at), (2, Change::Changed, vec![DiffField::Tool], Moment::Start), "{d:#?}");
    assert_eq!(names(&d, 2), (Some("a-t1".into()), Some("b-t1".into())));
    assert_eq!(f.summary, r#"A[2] and B[2], tool_call "execute_tool lookup" / tool_call "execute_tool search": tool "lookup" in A, "search" in B"#);
    assert_eq!(d.counts, DiffCounts { same: 3, changed: 1, only_a: 0, only_b: 0 });
    let f = fx.diff("n", "c").first_difference.expect("a difference");
    assert_eq!((f.row, f.differs), (2, vec![DiffField::Name]));
}

#[test]
fn an_extra_retry_step_is_only_in_b() {
    let mut spans = good_run("a", 1000);
    // B: the lookup fails first, then a retry works; every later step starts 300 ms later.
    let mut b = good_run("b", 1000);
    for s in &mut b {
        if s.started_at >= 1700 {
            s.started_at += 300;
            s.ended_at = s.ended_at.map(|e| e + 300);
        }
    }
    b.push(failed(tool(sp("b", "t0", Some("r"), "tool_call", "execute_tool lookup", 1650, 1690, "{\"order\": 42}", ""), "lookup"), "timeout"));
    spans.extend(b);
    let fx = Fixture::new("retry", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.change, f.at, f.a, d.b.steps[f.b.unwrap()].span_id.as_str()), (Change::OnlyB, Moment::Start, None, "b-t0"), "{d:#?}");
    assert_eq!(f.summary, format!(r#"B[{}] (tool_call "execute_tool lookup") has no step like it in A; it failed"#, f.b.unwrap()));
    // Its row is where it ran: after the plan, before the retry that worked (the pair of the same call keeps the order
    // of B too).
    assert_eq!(f.row, 2, "{d:#?}");
    // A's lookup is paired with the retry that worked, not with the first one that failed.
    let pair = d.alignment.iter().find(|r| r.a.is_some_and(|i| d.a.steps[i].span_id == "a-t1")).unwrap();
    assert_eq!(d.b.steps[pair.b.unwrap()].span_id, "b-t1");
    assert_eq!(pair.change, Change::Same);
    assert_eq!(d.counts, DiffCounts { same: 4, changed: 0, only_a: 0, only_b: 1 });
    // And the other way: the failed attempt is only in A.
    let back = fx.diff("b", "a");
    let f = back.first_difference.expect("a difference");
    assert_eq!((f.change, back.a.steps[f.a.unwrap()].span_id.as_str()), (Change::OnlyA, "b-t0"));
}

/// A retry whose input is another (a try number in it): no call of B has A's input, so the pair is the attempt most
/// alike (failed or not, output), not the first.
#[test]
fn a_retry_with_another_input_pairs_with_the_attempt_most_alike() {
    let mut spans = good_run("a", 1000);
    let mut b = changed("b", 1000, "t1", |mut s| {
        s.input = "{\"order\": 42, \"try\": 2}".into();
        s
    });
    b.push(failed(tool(sp("b", "t0", Some("r"), "tool_call", "execute_tool lookup", 1650, 1690, "{\"order\": 42, \"try\": 1}", ""), "lookup"), "timeout"));
    spans.extend(b);
    let fx = Fixture::new("retry-other", spans);
    let d = fx.diff("a", "b");
    let pair = d.alignment.iter().find(|r| r.a.is_some_and(|i| d.a.steps[i].span_id == "a-t1")).unwrap();
    assert_eq!((d.b.steps[pair.b.unwrap()].span_id.as_str(), &pair.differs), ("b-t1", &vec![DiffField::Input]), "{d:#?}");
    assert_eq!(d.counts, DiffCounts { same: 3, changed: 1, only_a: 0, only_b: 1 });
}

#[test]
fn an_error_only_in_b_is_found_before_what_it_changes_after_it() {
    let mut spans = good_run("a", 1000);
    // B: the tool fails, so the answer step after it gets another input and the run another output.
    let mut b = changed("b", 1000, "t1", |s| failed(Span { output: String::new(), ..s }, "timeout"));
    for s in &mut b {
        if s.span_id == "b-m2" {
            s.input = "answer with: timeout".into();
            s.output = "sorry, try later".into();
        }
        if s.span_id == "b-r" {
            s.output = "sorry, try later".into();
        }
    }
    spans.extend(b);
    let fx = Fixture::new("error", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.row, f.differs.clone(), f.at), (2, vec![DiffField::Output, DiffField::Error], Moment::End), "{d:#?}");
    assert_eq!(f.summary, r#"A[2] and B[2], tool_call "execute_tool lookup": another output; failed only in B"#);
    assert_eq!(d.b.steps[2].error_preview.as_deref(), Some("timeout"));
    assert!(d.b.steps[2].has_error && !d.a.steps[2].has_error);
    assert_eq!((d.a.errors, d.b.errors), (0, 1));
    // The later differences are there too: the answer step and the root.
    assert_eq!(d.alignment[3].differs, vec![DiffField::Input, DiffField::Output]);
    assert_eq!(d.alignment[0].differs, vec![DiffField::Output]);
    assert_eq!(d.counts, DiffCounts { same: 1, changed: 3, only_a: 0, only_b: 0 });
}

#[test]
fn a_slow_step_is_a_difference_and_a_bit_slower_is_not() {
    let mut spans = good_run("a", 1000);
    // B: the lookup takes 2,200 ms instead of 200 (11x).
    spans.extend(changed("b", 1000, "t1", |s| Span { ended_at: Some(3900), ..s }));
    // C: 300 ms instead of 200: 1.5x and 100 ms more, under both thresholds.
    spans.extend(changed("c", 1000, "t1", |s| Span { ended_at: Some(2000), ..s }));
    let fx = Fixture::new("slow", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.row, f.differs.clone(), f.at), (2, vec![DiffField::Duration], Moment::End), "{d:#?}");
    assert_eq!(d.alignment[2].duration_ratio, Some(11.0));
    assert_eq!(f.summary, r#"A[2] and B[2], tool_call "execute_tool lookup": time 200 ms in A, 2200 ms in B (11x)"#);
    assert_eq!(fx.diff("a", "c").first_difference, None);
    // Thresholds of the caller: 1.2x and 50 ms make C's step slow too.
    let q = DiffQuery { a: "a".into(), b: "c".into(), thresholds: DiffThresholds { duration_ratio: Some(1.2), duration_ms: Some(50), ..Default::default() }, ..Default::default() };
    let d = fx.st.diff_traces(&q).unwrap();
    assert_eq!(d.first_difference.map(|f| (f.row, f.differs)), Some((2, vec![DiffField::Duration])));
    assert_eq!(d.thresholds, DiffThresholds { duration_ratio: Some(1.2), duration_ms: Some(50), ..DiffThresholds::DEFAULT });
    // A step that never ended (still running in B) differs from one that did.
    let mut spans = good_run("a", 1000);
    spans.extend(changed("d", 1000, "t1", |s| Span { ended_at: None, ..s }));
    let fx = Fixture::new("noend", spans);
    let d = fx.diff("a", "d");
    assert_eq!(d.first_difference.map(|f| (f.row, f.differs)), Some((2, vec![DiffField::Duration])));
}

#[test]
fn other_models_are_paired_by_name_without_the_model() {
    let mut spans = good_run("a", 1000);
    let to_y = |s: Span| if s.kind == "model_generation" { Span { name: "chat gpt-y".into(), model: Some("gpt-y".into()), ..s } } else { s };
    spans.extend(good_run("b", 1000).into_iter().map(to_y));
    let fx = Fixture::new("models", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.row, f.differs.clone(), f.at), (1, vec![DiffField::Model], Moment::Start), "{d:#?}");
    assert_eq!(f.summary, r#"A[1] and B[1], model_generation "chat gpt-x" / model_generation "chat gpt-y": model "gpt-x" in A, "gpt-y" in B"#);
    assert_eq!(d.counts, DiffCounts { same: 2, changed: 2, only_a: 0, only_b: 0 });
    // Tokens and cost: 2x and over the floor. m2 has 120 + 30 tokens and costs $0.0012; here 1200 + 30 and $0.006.
    let mut spans = good_run("a", 1000);
    spans.extend(changed("c", 1000, "m2", |s| Span { input_tokens: 1200, cost: Some(0.006), ..s }));
    let fx = Fixture::new("tokens", spans);
    let d = fx.diff("a", "c");
    let f = d.first_difference.expect("a difference");
    assert_eq!((f.row, f.differs, f.at), (3, vec![DiffField::Tokens, DiffField::Cost], Moment::End));
    assert_eq!((d.alignment[3].token_ratio, d.alignment[3].cost_ratio), (Some(8.2), Some(5.0)));
}

/// A: support -> researcher (agent) -> [search, fetch], then the answer. B: the fetch deep inside returns another
/// text, so the researcher and the root answer differently too. The first difference is the fetch, not its parents.
#[test]
fn a_difference_deep_in_nested_children_comes_before_its_parents() {
    let run = |trace: &str, fetched: &str| {
        vec![
            sp(trace, "r", None, "agent_run", "support", 1000, 9000, "what is new?", &format!("summary of {fetched}")),
            sp(trace, "sub", Some("r"), "agent_run", "researcher", 1100, 5000, "find news", &format!("found {fetched}")),
            tool(sp(trace, "s", Some("sub"), "tool_call", "execute_tool search", 1200, 1300, "news", "3 links"), "search"),
            tool(sp(trace, "f", Some("sub"), "tool_call", "execute_tool fetch", 1400, 1600, "link 1", fetched), "fetch"),
            model(sp(trace, "m", Some("r"), "model_generation", "chat gpt-x", 5100, 6000, "summarize", "done"), "gpt-x", (10, 10), 0.0001),
        ]
    };
    let mut spans = run("a", "page about cats");
    spans.extend(run("b", "error page 404"));
    let fx = Fixture::new("nested", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!(names(&d, f.row), (Some("a-f".into()), Some("b-f".into())), "{d:#?}");
    assert_eq!((f.differs.clone(), f.at), (vec![DiffField::Output], Moment::End));
    assert_eq!(d.alignment.iter().map(|r| (r.depth, r.change)).collect::<Vec<_>>(), [
        (0, Change::Changed),
        (1, Change::Changed),
        (2, Change::Same),
        (2, Change::Changed),
        (1, Change::Same),
    ]);
    assert_eq!(d.b.steps.iter().map(|s| (s.span_id.as_str(), s.depth)).collect::<Vec<_>>(), [("b-r", 0), ("b-sub", 1), ("b-s", 2), ("b-f", 2), ("b-m", 1)]);
}

/// Two runs of one agent usually answer two requests (another user, another order). Then every text made from the
/// request differs, and the first step's input is not why B failed: the first difference is what the runs did (here
/// another tool, which failed), then time, tokens and cost (a slow tool), and the texts only when nothing else
/// differs. The request is the input of the first step that has one (an agent span often has none).
#[test]
fn runs_with_other_inputs_differ_first_in_what_they_did() {
    let run = |trace: &str, order: &str, tool_name: &str, ok: bool, tool_ms: i64, root_input: bool| {
        let ask = format!("please help with order {order}");
        let mut t = sp(trace, "t1", Some("r"), "tool_call", tool_name, 1700, 1700 + tool_ms, &format!("{{\"order\": \"{order}\"}}"), if ok { "done" } else { "" });
        if !ok {
            t = failed(t, "timeout");
        }
        vec![
            sp(trace, "r", None, "agent_run", "support", 1000, 6000, if root_input { ask.as_str() } else { "" }, if ok { "done" } else { "sorry" }),
            model(sp(trace, "m1", Some("r"), "model_generation", "chat gpt-x", 1100, 1600, &format!("user: {ask}"), &format!("call {tool_name}")), "gpt-x", (100, 50), 0.001),
            t,
        ]
    };
    let mut spans = run("a", "17", "lookup", true, 200, true);
    spans.extend(run("b", "23", "cancel", false, 200, true)); // another order, another tool that failed
    spans.extend(run("c", "23", "lookup", true, 3200, true)); // another order, the same tool, 16 times slower
    spans.extend(run("d", "23", "lookup", true, 200, true)); // another order, nothing else
    spans.extend(run("e", "17", "lookup", true, 200, false));
    spans.extend(run("f", "23", "cancel", false, 200, false)); // b with no input on the agent span
    let fx = Fixture::new("inputs", spans);

    let d = fx.diff("a", "b");
    assert!(!d.same_input);
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.row, f.at), (2, Moment::Start), "{d:#?}");
    assert_eq!(f.differs, [DiffField::Name, DiffField::Input, DiffField::Output, DiffField::Error]);
    assert_eq!(f.summary, r#"A[2] and B[2], tool_call "lookup" / tool_call "cancel": name "lookup" in A, "cancel" in B; another input; another output; failed only in B"#);
    // The texts still differ at the rows before it: listed, not the first difference.
    assert_eq!((d.alignment[0].differs.clone(), d.alignment[1].differs.clone()), (vec![DiffField::Input, DiffField::Output], vec![DiffField::Input, DiffField::Output]));

    let d = fx.diff("a", "c");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((d.same_input, f.row, f.differs.clone(), f.at), (false, 2, vec![DiffField::Input, DiffField::Duration], Moment::End), "{d:#?}");

    let d = fx.diff("a", "d");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((d.same_input, f.row, f.differs.clone(), f.at), (false, 0, vec![DiffField::Input], Moment::Start), "{d:#?}");

    let d = fx.diff("e", "f");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((d.same_input, f.row, f.at), (false, 2, Moment::Start), "{d:#?}");

    // The same input (a, and a with ids and times aside): every difference counts in order, texts too.
    let d = fx.diff("a", "a");
    assert!(d.same_input && d.first_difference.is_none());
}

#[test]
fn texts_that_differ_only_in_ids_and_times_are_the_same() {
    let mut spans = good_run("a", 1000);
    let with = |s: Span, id: &str, at: &str| Span { input: format!("request {id} at {at}: {}", s.input), ..s };
    spans.extend(changed("a2", 1000, "m1", |s| with(s, "550e8400-e29b-41d4-a716-446655440000", "2026-12-10T09:30:00Z")));
    spans.extend(changed("b", 1000, "m1", |s| with(s, "123e4567-e89b-12d3-a456-426614174000", "2026-12-11T10:31:07Z")));
    spans.extend(changed("c", 1000, "m1", |s| with(s, "123e4567-e89b-12d3-a456-426614174000", "2026-12-11T10:31:07Z refund")));
    let fx = Fixture::new("ids", spans);
    let d = fx.diff("a2", "b");
    assert_eq!(d.first_difference, None, "{d:#?}");
    assert_eq!((d.alignment[1].change, d.alignment[1].same_except_ids.clone()), (Change::Same, vec![DiffField::Input]));
    // Another word too: a difference.
    let f = fx.diff("a2", "c").first_difference.expect("a difference");
    assert_eq!((f.row, f.differs), (1, vec![DiffField::Input]));
}

#[test]
fn the_two_top_steps_are_a_pair_and_kinds_pair_between_names() {
    let mut spans = good_run("a", 1000);
    spans.extend(changed("b", 1000, "r", |s| Span { name: "support-v2".into(), kind: "chain".into(), ..s }));
    let fx = Fixture::new("tops", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("a difference");
    assert_eq!((f.row, f.differs, f.at), (0, vec![DiffField::Kind, DiffField::Name], Moment::Start), "{d:#?}");
    assert_eq!(d.counts, DiffCounts { same: 3, changed: 1, only_a: 0, only_b: 0 });
    // Two top steps each (orphans): no forced pair; another kind is only in one run.
    let mut spans = vec![sp("p", "x", None, "agent_run", "one", 1, 5, "", ""), sp("p", "y", None, "agent_run", "two", 6, 9, "", "")];
    spans.extend([sp("q", "x", None, "agent_run", "one", 1, 5, "", ""), sp("q", "z", None, "eval", "three", 6, 9, "", "")]);
    let fx = Fixture::new("orphans", spans);
    let d = fx.diff("p", "q");
    assert_eq!(d.alignment.iter().map(|r| r.change).collect::<Vec<_>>(), [Change::Same, Change::OnlyA, Change::OnlyB]);
    assert_eq!(d.first_difference.map(|f| f.row), Some(1));
}

#[test]
fn a_step_only_in_a_takes_its_children_with_it() {
    let mut spans = good_run("a", 1000);
    spans.push(sp("a", "sub", Some("r"), "agent_run", "checker", 1600, 1650, "", ""));
    spans.push(sp("a", "sub1", Some("sub"), "tool_call", "check", 1610, 1620, "", ""));
    spans.extend(good_run("b", 1000));
    let fx = Fixture::new("subtree", spans);
    let d = fx.diff("a", "b");
    assert_eq!(d.alignment.iter().map(|r| (r.depth, r.change)).collect::<Vec<_>>(), [
        (0, Change::Same),
        (1, Change::Same),
        (1, Change::OnlyA),
        (2, Change::OnlyA),
        (1, Change::Same),
        (1, Change::Same),
    ]);
    let f = d.first_difference.expect("a difference");
    assert_eq!((f.row, f.summary.as_str()), (2, r#"A[2] (agent_run "checker") has no step like it in B"#));
}

#[test]
fn previews_are_cut_and_counted() {
    let mut spans = good_run("a", 1000);
    spans.extend(good_run("b", 1000));
    let fx = Fixture::new("previews", spans);
    let d = fx.st.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), preview_chars: Some(5), ..Default::default() }).unwrap();
    let s = &d.a.steps[0];
    assert_eq!((s.input_preview.as_str(), s.input_chars, s.input_cut), ("where", 21, true));
    assert_eq!((s.output_preview.as_str(), s.output_chars, s.output_cut), ("it sh", 17, true));
    let d = fx.st.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), preview_chars: Some(0), ..Default::default() }).unwrap();
    assert_eq!((d.a.steps[0].input_preview.as_str(), d.a.steps[0].input_cut), ("", true));
    let d = fx.diff("a", "b");
    assert_eq!((d.a.steps[0].input_preview.as_str(), d.a.steps[0].input_cut), ("where is my order 42?", false));
}

#[test]
fn bad_queries_are_refused_with_a_clear_message() {
    let fx = Fixture::new("bad", good_run("a", 1000));
    let err = |q: DiffQuery| fx.st.diff_traces(&q).unwrap_err().to_string();
    let q = |a: &str, b: &str| DiffQuery { a: a.into(), b: b.into(), ..Default::default() };
    assert_eq!(err(q("a", "nope")), "invalid query: diff: trace b not found: no span has its trace id");
    assert_eq!(err(q("nope", "a")), "invalid query: diff: trace a not found: no span has its trace id");
    assert_eq!(err(q("", "a")), "invalid query: diff: a and b must be trace ids (not empty)");
    assert_eq!(err(DiffQuery { max_steps: Some(0), ..q("a", "a") }), "invalid query: diff: maxSteps must be from 1 to 2000");
    assert_eq!(err(DiffQuery { max_steps: Some(MAX_DIFF_STEPS + 1), ..q("a", "a") }), "invalid query: diff: maxSteps must be from 1 to 2000");
    assert_eq!(err(DiffQuery { preview_chars: Some(1001), ..q("a", "a") }), "invalid query: diff: previewChars must be at most 1000");
    let t = |t: DiffThresholds| DiffQuery { thresholds: t, ..q("a", "a") };
    assert_eq!(err(t(DiffThresholds { duration_ratio: Some(0.5), ..Default::default() })), "invalid query: diff: thresholds.durationRatio must be a number of 1 or more");
    assert_eq!(err(t(DiffThresholds { token_ratio: Some(f64::NAN), ..Default::default() })), "invalid query: diff: thresholds.tokenRatio must be a number of 1 or more");
    assert_eq!(err(t(DiffThresholds { cost_ratio: Some(0.0), ..Default::default() })), "invalid query: diff: thresholds.costRatio must be a number of 1 or more");
    assert_eq!(err(t(DiffThresholds { cost: Some(-1.0), ..Default::default() })), "invalid query: diff: thresholds.cost must be a number of 0 or more");
    // The JSON shape: unknown fields refused, null is "not set".
    assert!(serde_json::from_value::<DiffQuery>(json!({"a": "x", "b": "y", "steps": 3})).is_err());
    let q: DiffQuery = serde_json::from_value(json!({"a": "x", "b": "y", "maxSteps": null, "previewChars": null, "thresholds": null})).unwrap();
    assert_eq!((q.max_steps, q.preview_chars, q.thresholds), (None, None, DiffThresholds::default()));
    let q: DiffQuery = serde_json::from_value(json!({"a": "x", "b": "y", "thresholds": {"durationMs": 10, "cost": null}})).unwrap();
    assert_eq!(q.thresholds, DiffThresholds { duration_ms: Some(10), ..Default::default() });
    assert!(serde_json::from_value::<DiffQuery>(json!({"a": "x"})).is_err());
}

#[test]
fn a_long_run_is_cut_at_max_steps_and_at_the_text_bound() {
    let long = |trace: &str| {
        let mut v = vec![sp(trace, "r", None, "agent_run", "loop", 0, 100_000, "go", "done")];
        v.extend((0..30).map(|i| sp(trace, &format!("s{i:02}"), Some("r"), "tool_call", "step", 10 + i * 100, 50 + i * 100, &"x".repeat(100), "ok")));
        v
    };
    let mut spans = long("a");
    spans.extend(long("b"));
    let fx = Fixture::new("long", spans);
    let d = fx.st.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), max_steps: Some(10), ..Default::default() }).unwrap();
    assert_eq!((d.a.step_count, d.a.span_count, d.a.truncated, d.b.truncated), (10, 31, true, true));
    assert_eq!(d.a.steps.last().unwrap().span_id, "a-s08", "the first 10 by start: the root and 9 steps");
    assert_eq!(d.first_difference, None);
    let d = fx.diff("a", "b");
    assert_eq!((d.a.step_count, d.a.truncated), (31, false));
    // The text bound: 100 bytes of input each; with a bound of 250 bytes, the read stops after the step that
    // passes it (the root has 6 bytes, then 104 each: 6, 110, 214, 318 -> 4 steps).
    let d = internals::with_diff_text_bytes(250, || fx.diff("a", "b"));
    assert_eq!((d.a.step_count, d.a.truncated, d.b.step_count, d.b.truncated), (4, true, 4, true));
}

#[test]
fn copies_of_a_span_id_are_one_step() {
    let mut spans = good_run("a", 1000);
    spans.extend(good_run("b", 1000));
    // The tool span of B written twice: a first copy with no end and another start, then the ended one.
    let mut early = good_run("b", 1000).remove(2);
    early.ended_at = None;
    early.started_at = 1650;
    spans.push(early);
    let fx = Fixture::new("copies", spans);
    let d = fx.diff("a", "b");
    assert_eq!((d.b.span_count, d.b.step_count), (5, 4));
    assert_eq!(d.first_difference, None, "the copy with the latest start is the step: {d:#?}");
}

#[test]
fn steps_are_in_tree_order_whatever_the_write_order() {
    // Written newest first; a child of the first sibling starts after the second sibling.
    let spans = vec![
        sp("t", "c2", Some("r"), "tool_call", "two", 300, 400, "", ""),
        sp("t", "c1x", Some("c1"), "tool_call", "inner", 350, 360, "", ""),
        sp("t", "c1", Some("r"), "agent_run", "one", 200, 500, "", ""),
        sp("t", "r", None, "agent_run", "root", 100, 600, "", ""),
        // A cycle of parents (made by hand): both are still steps, after the tree.
        sp("t", "y1", Some("y2"), "x", "cyc1", 50, 60, "", ""),
        sp("t", "y2", Some("y1"), "x", "cyc2", 55, 60, "", ""),
    ];
    let fx = Fixture::new("order", spans);
    let d = fx.diff("t", "t");
    let order: Vec<(&str, usize)> = d.a.steps.iter().map(|s| (s.span_id.as_str(), s.depth)).collect();
    assert_eq!(order, [("t-r", 0), ("t-c1", 1), ("t-c1x", 2), ("t-c2", 1), ("t-y1", 0), ("t-y2", 1)]);
    assert_eq!(d.first_difference, None);
    assert_eq!(d.alignment.len(), 6);
}

/// 2,000 spans nested in one chain, on a thread with the stack of a server's blocking thread: no step of the read,
/// the order or the alignment calls itself per level.
#[test]
fn a_chain_of_2000_nested_spans_needs_no_deep_stack() {
    let chain = |trace: &str, last_output: &str| {
        (0..2000)
            .map(|i| {
                let parent = (i > 0).then(|| format!("n{}", i - 1));
                let out = if i == 1999 { last_output } else { "ok" };
                sp(trace, &format!("n{i}"), parent.as_deref(), "agent_run", "level", i, 10_000 - i, "", out)
            })
            .collect::<Vec<_>>()
    };
    let mut spans = chain("a", "ok");
    spans.extend(chain("b", "changed"));
    let fx = Fixture::new("chain", spans);
    let st = &fx.st;
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn_scoped(s, || {
                let d = st.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), max_steps: Some(2000), ..Default::default() }).unwrap();
                assert_eq!((d.a.step_count, d.alignment.len(), d.counts.changed), (2000, 2000, 1));
                assert_eq!(d.a.steps[1999].depth, 1999);
                let f = d.first_difference.expect("a difference");
                assert_eq!((f.row, f.at), (1999, Moment::End));
            })
            .unwrap()
            .join()
            .unwrap();
    });
}

/// The widest case of the bound: 2,000 siblings in each run, every one different from every one of the other run
/// (another kind each): the table of the alignment is the largest it can be, and the call still answers.
#[test]
fn two_flat_runs_of_2000_steps_each_are_lined_up() {
    let flat = |trace: &str, kind: &str| {
        let mut v = vec![sp(trace, "r", None, "agent_run", "root", 0, 10_000, "", "")];
        v.extend((0..1999).map(|i| sp(trace, &format!("s{i}"), Some("r"), kind, &format!("n{}", i % 7), 1 + i, 2 + i, "", "")));
        v
    };
    let mut spans = flat("a", "tool_call");
    spans.extend(flat("b", "tool_call"));
    spans.extend(flat("c", "eval"));
    let fx = Fixture::new("flat", spans);
    let q = |b: &str| DiffQuery { a: "a".into(), b: b.into(), max_steps: Some(2000), ..Default::default() };
    let d = fx.st.diff_traces(&q("b")).unwrap();
    assert_eq!((d.counts.same, d.first_difference), (2000, None));
    let d = fx.st.diff_traces(&q("c")).unwrap();
    assert_eq!(d.counts, DiffCounts { same: 1, changed: 0, only_a: 1999, only_b: 1999 });
}

// ---- siblings that start in the same millisecond (review of ANU-110, fix 1) ----

/// A plans, then runs two tools in parallel that start in the same millisecond: `search` (span id `ids[0]`) and
/// `fetch` (`ids[1]`), ending at `ends`. Span ids are random, so two runs order such tools by id at random.
fn parallel_tools(trace: &str, ids: [&str; 2], ends: [i64; 2]) -> Vec<Span> {
    vec![
        sp(trace, "r", None, "agent_run", "research", 0, 5000, "find the paper on magpies", "found it"),
        model(sp(trace, "m1", Some("r"), "model_generation", "chat gpt-x", 100, 600, "plan: find the paper", "call search and fetch"), "gpt-x", (100, 50), 0.001),
        tool(sp(trace, ids[0], Some("r"), "tool_call", "execute_tool search", 700, ends[0], "{\"q\": \"magpie\"}", "3 hits"), "search"),
        tool(sp(trace, ids[1], Some("r"), "tool_call", "execute_tool fetch", 700, ends[1], "{\"url\": \"https://example.com/p\"}", "the page"), "fetch"),
        model(sp(trace, "m2", Some("r"), "model_generation", "chat gpt-x", 1000, 1500, "answer with: the page", "found it"), "gpt-x", (120, 30), 0.0012),
    ]
}

#[test]
fn tools_that_start_in_the_same_millisecond_are_paired_by_what_they_are() {
    // The same ends: only the order of the ids differs. Then other ends too: search ends last in A, first in B.
    let mut spans = parallel_tools("a", ["s1", "s2"], [900, 900]);
    spans.extend(parallel_tools("b", ["s2", "s1"], [900, 900]));
    spans.extend(parallel_tools("c", ["s1", "s2"], [900, 890]));
    spans.extend(parallel_tools("d", ["s2", "s1"], [880, 895]));
    let fx = Fixture::new("tie", spans);
    for (x, y) in [("a", "b"), ("b", "a"), ("c", "d"), ("d", "c"), ("a", "d")] {
        let d = fx.diff(x, y);
        assert_eq!((d.first_difference.as_ref(), d.counts), (None, DiffCounts { same: 5, changed: 0, only_a: 0, only_b: 0 }), "{x} {y}: {d:#?}");
    }
    // A real change in the same millisecond still shows: another tool, a failure of one call, a step only in B.
    let mut spans = parallel_tools("a", ["s1", "s2"], [900, 890]);
    let other_tool = |mut s: Span| {
        s.name = "execute_tool browse".into();
        tool(s, "browse")
    };
    spans.extend(parallel_tools("b", ["s2", "s1"], [880, 895]).into_iter().map(|s| if s.span_id == "b-s1" { other_tool(s) } else { s }));
    spans.extend(parallel_tools("c", ["s2", "s1"], [880, 895]).into_iter().map(|s| if s.span_id == "c-s1" { failed(s, "timeout") } else { s }));
    spans.extend(parallel_tools("e", ["s2", "s1"], [880, 895]));
    spans.push(tool(sp("e", "s3", Some("r"), "tool_call", "execute_tool cache", 700, 700, "{\"q\": \"magpie\"}", "miss"), "cache"));
    let fx = Fixture::new("tie-real", spans);
    let d = fx.diff("a", "b");
    let f = d.first_difference.clone().expect("another tool");
    assert_eq!((f.change, f.differs, f.at), (Change::Changed, vec![DiffField::Tool], Moment::Start), "{d:#?}");
    assert_eq!(names(&d, f.row), (Some("a-s2".into()), Some("b-s1".into())));
    let d = fx.diff("a", "c");
    let f = d.first_difference.clone().expect("a failure");
    assert_eq!((f.change, f.differs, f.at), (Change::Changed, vec![DiffField::Error], Moment::End), "{d:#?}");
    assert_eq!(names(&d, f.row), (Some("a-s2".into()), Some("c-s1".into())));
    let d = fx.diff("a", "e");
    let f = d.first_difference.clone().expect("a step only in B");
    assert_eq!((f.change, names(&d, f.row)), (Change::OnlyB, (None, Some("e-s3".into()))), "{d:#?}");
    // Its row is where it ran in B: after the plan, before the two tools (it ended first).
    assert_eq!(f.row, 2, "{d:#?}");
    assert_eq!(d.counts, DiffCounts { same: 5, changed: 0, only_a: 0, only_b: 1 });
}

/// Steps one after the other, not in parallel: a cache tool of 0 ms, then a model call in the same millisecond. The
/// step that ended first is first in both runs, whatever the ids.
#[test]
fn a_step_of_0_ms_comes_before_the_step_that_starts_with_it() {
    let cached = |trace: &str, ids: [&str; 2]| {
        vec![
            sp(trace, "r", None, "agent_run", "support", 0, 4000, "where is my order 42?", "it ships tomorrow"),
            tool(sp(trace, ids[0], Some("r"), "tool_call", "execute_tool cache", 100, 100, "plan: where is my order 42?", "miss"), "cache"),
            model(sp(trace, ids[1], Some("r"), "model_generation", "chat gpt-x", 100, 600, "plan: where is my order 42?", "call lookup"), "gpt-x", (100, 50), 0.001),
            tool(sp(trace, "t1", Some("r"), "tool_call", "execute_tool lookup", 700, 900, "{\"order\": 42}", "ships tomorrow"), "lookup"),
        ]
    };
    let mut spans = cached("a", ["x2", "x1"]);
    spans.extend(cached("b", ["x1", "x2"]));
    let fx = Fixture::new("zero-ms", spans);
    let d = fx.diff("a", "b");
    assert_eq!((d.first_difference.as_ref(), d.counts), (None, DiffCounts { same: 4, changed: 0, only_a: 0, only_b: 0 }), "{d:#?}");
    let order = |r: &DiffRun| r.steps.iter().map(|s| s.span_id.clone()).collect::<Vec<_>>();
    assert_eq!((order(&d.a), order(&d.b)), (vec!["a-r".to_string(), "a-x2".into(), "a-x1".into(), "a-t1".into()], vec!["b-r".to_string(), "b-x1".into(), "b-x2".into(), "b-t1".into()]));
}

/// The same tool twice with other inputs ("paris", "rome"), in the other order in B: in the same millisecond, or 1
/// ms apart. Each call is paired with the call of the same input.
#[test]
fn the_same_tool_twice_in_another_order_is_paired_by_input() {
    let cities = |trace: &str, cities: [&str; 2], gap: i64| {
        let out = |c: &str| match c {
            "paris" => "sunny",
            "rome" => "rain",
            _ => "snow",
        };
        let mut v = vec![sp(trace, "r", None, "agent_run", "trip", 0, 3000, "weather for my trip", "pack an umbrella")];
        for (k, c) in cities.iter().enumerate() {
            let at = 100 + gap * k as i64;
            v.push(tool(sp(trace, &format!("w{k}"), Some("r"), "tool_call", "execute_tool weather", at, at + 200, &format!("{{\"city\": \"{c}\"}}"), out(c)), "weather"));
        }
        v
    };
    let mut spans = cities("a", ["paris", "rome"], 0);
    spans.extend(cities("b", ["rome", "paris"], 0));
    spans.extend(cities("c", ["paris", "rome"], 1));
    spans.extend(cities("d", ["rome", "paris"], 1));
    spans.extend(cities("e", ["paris", "berlin"], 0));
    spans.extend(cities("f", ["berlin", "paris"], 0));
    let fx = Fixture::new("cities", spans);
    for (x, y) in [("a", "b"), ("c", "d"), ("a", "d")] {
        let d = fx.diff(x, y);
        assert_eq!((d.first_difference.as_ref(), d.counts), (None, DiffCounts { same: 3, changed: 0, only_a: 0, only_b: 0 }), "{x} {y}: {d:#?}");
    }
    // Another input of one call still shows, at that call: rome in A, berlin in B.
    for (y, rome_or_berlin) in [("e", "e-w1"), ("f", "f-w0")] {
        let d = fx.diff("a", y);
        let f = d.first_difference.clone().expect("another input");
        assert_eq!((f.change, f.differs, f.at), (Change::Changed, vec![DiffField::Input, DiffField::Output], Moment::Start), "{y}: {d:#?}");
        assert_eq!(names(&d, f.row), (Some("a-w1".into()), Some(rome_or_berlin.into())), "{y}");
        assert_eq!(d.counts, DiffCounts { same: 2, changed: 1, only_a: 0, only_b: 0 }, "{y}");
    }
}

/// Two tools in the same millisecond that got other inputs and ended in the other order: each is paired with the tool
/// of its name (two changed steps), not a step only in A and a step only in B.
#[test]
fn crossed_steps_with_one_name_are_paired() {
    let mut spans = parallel_tools("a", ["s1", "s2"], [900, 890]);
    spans.extend(parallel_tools("b", ["s2", "s1"], [880, 895]).into_iter().map(|mut s| {
        if s.kind == "tool_call" {
            s.input = s.input.replace("magpie", "jay").replace("/p", "/q");
        }
        s
    }));
    let fx = Fixture::new("crossed", spans);
    let d = fx.diff("a", "b");
    assert_eq!(d.counts, DiffCounts { same: 3, changed: 2, only_a: 0, only_b: 0 }, "{d:#?}");
    assert!(d.alignment.iter().filter(|r| r.change == Change::Changed).all(|r| d.a.steps[r.a.unwrap()].tool == d.b.steps[r.b.unwrap()].tool && r.differs == vec![DiffField::Input]), "{d:#?}");
    let f = d.first_difference.expect("another input");
    assert_eq!((f.differs, f.at), (vec![DiffField::Input], Moment::Start));
}

// ---- a run cut at maxSteps (review of ANU-110, fix 2) ----

/// An orchestrator with two sub-agents that run in parallel, 20 steps each (43 spans). The second sub-agent starts
/// `late` ms later.
fn two_agents(trace: &str, late: i64) -> Vec<Span> {
    let mut v = vec![
        sp(trace, "r", None, "agent_run", "orchestrator", 0, 10_000, "two tasks", "both done"),
        sp(trace, "p", Some("r"), "agent_run", "agent one", 5, 5000, "task one", "one done"),
        sp(trace, "q", Some("r"), "agent_run", "agent two", 55 + late, 5050 + late, "task two", "two done"),
    ];
    for k in 0..20 {
        v.push(tool(sp(trace, &format!("p{k:02}"), Some("p"), "tool_call", "execute_tool step", 10 + k * 100, 60 + k * 100, &format!("one: step {k}"), "ok"), "step"));
        v.push(tool(sp(trace, &format!("q{k:02}"), Some("q"), "tool_call", "execute_tool step", 60 + late + k * 100, 110 + late + k * 100, &format!("two: step {k}"), "ok"), "step"));
    }
    v
}

#[test]
fn a_cut_run_has_no_false_difference_at_the_cut_and_says_it_was_cut() {
    let mut spans = two_agents("a", 0);
    spans.extend(two_agents("b", 300));
    spans.extend(two_agents("c", 300).into_iter().map(|s| if s.span_id == "c-p01" { failed(s, "boom") } else { s }));
    spans.extend(two_agents("h", 0));
    spans.push(sp("h", "x", Some("p"), "retrieval", "lookup docs", 115, 120, "docs for step 1", "3 docs"));
    let mut longer: Vec<Span> = two_agents("g", 0).into_iter().map(|s| if s.span_id == "g-p01" { failed(s, "boom") } else { s }).collect();
    longer.push(sp("g", "z", Some("r"), "tool_call", "report", 9000, 9100, "both done", "sent"));
    spans.extend(longer);
    let fx = Fixture::new("cut", spans);
    let q = |b: &str, max: Option<usize>| DiffQuery { a: "a".into(), b: b.into(), max_steps: max, ..Default::default() };
    let qa = |a: &str, b: &str, max: Option<usize>| DiffQuery { a: a.into(), b: b.into(), max_steps: max, ..Default::default() };
    // Not cut: the same work.
    let d = fx.st.diff_traces(&q("b", None)).unwrap();
    assert_eq!((d.first_difference, d.a.truncated, d.b.truncated, d.counts.same), (None, false, false, 43));
    // Cut at 30 steps: B read more steps of agent one and fewer of agent two than A. The steps that the other run has
    // after its cut stay in the alignment (only in A, only in B), but none of them is a first difference.
    let d = fx.st.diff_traces(&q("b", Some(30))).unwrap();
    assert!(d.a.truncated && d.b.truncated);
    assert!(d.counts.only_a > 0 && d.counts.only_b > 0, "{:?}", d.counts);
    assert_eq!(d.first_difference, None, "{d:#?}");
    // A real difference before the cut is still the first difference, and its words say the runs were cut.
    let d = fx.st.diff_traces(&q("c", Some(30))).unwrap();
    let f = d.first_difference.clone().expect("a failure");
    assert_eq!((names(&d, f.row), f.differs.clone()), ((Some("a-p01".into()), Some("c-p01".into())), vec![DiffField::Error]));
    assert_eq!(f.summary, "A[3] and B[3], tool_call \"execute_tool step\": failed only in B; A and B were cut: 30 of 43 spans read in A, 30 of 43 in B; a step after the cut is not compared");
    // A step only in A before the cut still counts: steps after it are pairs.
    let d = fx.st.diff_traces(&qa("h", "b", Some(30))).unwrap();
    let f = d.first_difference.clone().expect("a step only in A");
    assert_eq!((f.change, names(&d, f.row)), (Change::OnlyA, (Some("h-x".into()), None)), "{d:#?}");
    assert_eq!(f.summary, "A[4] (retrieval \"lookup docs\") has no step like it in B; A and B were cut: 30 of 44 spans read in A, 30 of 43 in B; a step after the cut is not compared");
    // One run cut: the words name it.
    let d = fx.st.diff_traces(&q("g", Some(43))).unwrap();
    assert_eq!((d.a.truncated, d.b.truncated), (false, true));
    let f = d.first_difference.expect("a failure");
    assert_eq!(f.summary, "A[3] and B[3], tool_call \"execute_tool step\": failed only in B; B was cut: 43 of 44 spans read; a step after the cut is not compared");
}

// ---- a same call keeps the order of the steps around it (re-check of the review, ANU-110) ----

/// Steps one after the other, 100 ms apart, under one root: each `(tool, input)` is a tool call with that input and
/// the output `ok <input>`. Span ids are `k0`, `k1`, ... in order.
fn in_order(trace: &str, steps: &[(&str, &str)]) -> Vec<Span> {
    let mut v = vec![sp(trace, "r", None, "agent_run", "agent", 0, 1000, "go", "done")];
    for (k, (name, input)) in steps.iter().enumerate() {
        let at = 100 * (k as i64 + 1);
        v.push(tool(sp(trace, &format!("k{k}"), Some("r"), "tool_call", &format!("execute_tool {name}"), at, at + 50, input, &format!("ok {input}")), name));
    }
    v
}

/// The six runs of the three cases below, in one store.
fn anchor_fixture() -> Fixture {
    let mut spans = in_order("c1a", &[("x", "alpha"), ("s", "same"), ("x", "beta")]);
    spans.extend(in_order("c1b", &[("s", "same"), ("x", "gamma")]));
    spans.extend(in_order("c2a", &[("s", "same"), ("x", "beta")]));
    spans.extend(in_order("c2b", &[("x", "zeta"), ("s", "same"), ("x", "gamma")]));
    spans.extend(in_order("c3a", &[("x", "alpha"), ("s", "same")]));
    spans.extend(in_order("c3b", &[("s", "same"), ("x", "gamma")]));
    Fixture::new("anchor", spans)
}

/// Case 1 of the re-check: x(alpha) ran before s in A, and B has no step before s. x(beta) and x(gamma) are the pair
/// after s; x(alpha) is not paired with x(gamma) across s.
#[test]
fn a_step_before_a_same_call_in_a_is_not_paired_with_a_step_after_it_in_b() {
    let d = anchor_fixture().diff("c1a", "c1b");
    let f = d.first_difference.clone().expect("a step only in A");
    assert_eq!((f.change, names(&d, f.row)), (Change::OnlyA, (Some("c1a-k0".into()), None)), "{d:#?}");
    assert_eq!(f.summary, "A[1] (tool_call \"execute_tool x\") has no step like it in B");
    assert_eq!(d.counts, DiffCounts { same: 2, changed: 1, only_a: 1, only_b: 0 });
}

/// Case 2 of the re-check, the mirror: x(zeta) ran before s in B only.
#[test]
fn a_step_before_a_same_call_in_b_is_not_paired_with_a_step_after_it_in_a() {
    let d = anchor_fixture().diff("c2a", "c2b");
    let f = d.first_difference.clone().expect("a step only in B");
    assert_eq!((f.change, names(&d, f.row)), (Change::OnlyB, (None, Some("c2b-k0".into()))), "{d:#?}");
    assert_eq!(f.summary, "B[1] (tool_call \"execute_tool x\") has no step like it in A");
    assert_eq!(d.counts, DiffCounts { same: 2, changed: 1, only_a: 0, only_b: 1 });
}

/// x before s in A, x after s in B: s ran between them in both runs, so the two are not a pair (also not as steps
/// left at the end, pass 3).
#[test]
fn steps_on_two_sides_of_a_same_call_are_not_a_pair() {
    let d = anchor_fixture().diff("c3a", "c3b");
    let f = d.first_difference.clone().expect("a step only in A");
    assert_eq!((f.change, names(&d, f.row)), (Change::OnlyA, (Some("c3a-k0".into()), None)), "{d:#?}");
    assert_eq!(d.counts, DiffCounts { same: 2, changed: 0, only_a: 1, only_b: 1 });
}

/// Two tools changed in a row, one after the other (another tool and another input each): between two anchors, steps
/// of one kind are paired in their order (pass 2), even when a crossed pair would have the same inputs.
#[test]
fn steps_of_one_kind_between_two_pairs_are_paired_in_order() {
    let mut spans = in_order("g1a", &[("p", "one"), ("q", "two")]);
    spans.extend(in_order("g1b", &[("r", "two"), ("w", "one")]));
    let fx = Fixture::new("in-order", spans);
    let d = fx.diff("g1a", "g1b");
    let pairs: Vec<_> = d.alignment.iter().skip(1).map(|r| (r.a.map(|i| d.a.steps[i].span_id.clone()), r.b.map(|j| d.b.steps[j].span_id.clone()))).collect();
    assert_eq!(pairs, vec![(Some("g1a-k0".to_string()), Some("g1b-k0".to_string())), (Some("g1a-k1".into()), Some("g1b-k1".into()))], "{d:#?}");
    let f = d.first_difference.expect("another tool");
    assert_eq!((f.row, f.differs, f.at), (1, vec![DiffField::Tool, DiffField::Input, DiffField::Output], Moment::Start));
}

// ---- a repeated call with one changed (re-check 2 of the review, ANU-110) ----

/// Runs `a` and `b` (each a list of `(tool, input)` one after the other, `in_order`), diffed both ways: the step at
/// place `at` among the root's children is one changed pair (another input), and no step is only in one run.
fn one_changed_call(tag: &str, a: &[(&str, &str)], b: &[(&str, &str)], at: usize) {
    let (ta, tb) = (format!("{tag}a"), format!("{tag}b"));
    let mut spans = in_order(&ta, a);
    spans.extend(in_order(&tb, b));
    let fx = Fixture::new(tag, spans);
    for (x, y) in [(&ta, &tb), (&tb, &ta)] {
        let d = fx.diff(x, y);
        assert_eq!(d.counts, DiffCounts { same: a.len(), changed: 1, only_a: 0, only_b: 0 }, "{tag} {x} {y}: {d:#?}");
        let f = d.first_difference.clone().expect("another input");
        assert_eq!((f.change, f.at, names(&d, f.row)), (Change::Changed, Moment::Start, (Some(format!("{x}-k{at}")), Some(format!("{y}-k{at}")))), "{tag} {x} {y}");
        assert!(f.differs.contains(&DiffField::Input), "{tag}: {:?}", f.differs);
    }
}

/// The re-check's case: `read(f)` three times in A; in B the second reads `g`. One changed pair at the second call.
#[test]
fn a_repeated_call_with_one_changed_in_the_middle_is_one_changed_pair() {
    one_changed_call("rep3", &[("read", "f"), ("read", "f"), ("read", "f")], &[("read", "f"), ("read", "g"), ("read", "f")], 1);
}

/// A loop of 50 `poll(status)` with call 25 changed, the changed call first, and the changed call last.
#[test]
fn a_loop_of_one_call_with_one_changed_is_one_changed_pair() {
    let poll: Vec<(&str, &str)> = vec![("poll", "status"); 50];
    let mut changed = poll.clone();
    changed[24] = ("poll", "status of job 7");
    one_changed_call("loop50", &poll, &changed, 24);
    let (mut first, mut last) = (poll.clone(), poll.clone());
    first[0] = ("poll", "status of job 7");
    last[49] = ("poll", "status of job 7");
    one_changed_call("loop50first", &poll, &first, 0);
    one_changed_call("loop50last", &poll, &last, 49);
    one_changed_call("rep3first", &[("read", "f"); 3], &[("read", "g"), ("read", "f"), ("read", "f")], 0);
    one_changed_call("rep3last", &[("read", "f"); 3], &[("read", "f"), ("read", "f"), ("read", "g")], 2);
}

/// Other steps between the calls: the same `think` between each two reads, and a `think` of its own each time.
#[test]
fn a_repeated_call_with_other_steps_between_and_one_changed_is_one_changed_pair() {
    let same = [("read", "f"), ("think", "p"), ("read", "f"), ("think", "p"), ("read", "f")];
    let mut changed = same;
    changed[2] = ("read", "g");
    one_changed_call("between", &same, &changed, 2);
    let own = [("read", "f"), ("think", "p1"), ("read", "f"), ("think", "p2"), ("read", "f")];
    let mut changed = own;
    changed[2] = ("read", "g");
    one_changed_call("betweenown", &own, &changed, 2);
}

/// How often `diff(a, b)` and `diff(b, a)` are not mirrors (the pairs, and the steps only in one run, swapped), on
/// 4,000 made-up pairs of runs: up to 8 tool calls of 3 names, inputs from 4 texts (one empty), starts often in one
/// millisecond, random span ids; B is A with one or two edits (another input, a step out, a step in, two next steps
/// swapped). Prints the count; asserts nothing. Run: `cargo test --release -p magpiedb --test diff mirror -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn mirror_rate_of_made_up_runs() {
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }
    const NAMES: [&str; 3] = ["read", "poll", "fetch"];
    const INPUTS: [&str; 4] = ["", "f", "g", "h"];
    // A step: (name, input, output, gap after the step before, duration).
    type Step = (usize, usize, usize, i64, i64);
    let mut rng = Rng(20261211);
    let step = |rng: &mut Rng| -> Step { (rng.below(3) as usize, rng.below(4) as usize, rng.below(2) as usize, [0, 100, 100][rng.below(3) as usize], [0, 30, 50][rng.below(3) as usize]) };
    let cases = 4000;
    let mut spans = Vec::new();
    for c in 0..cases {
        let a: Vec<Step> = (0..1 + rng.below(8)).map(|_| step(&mut rng)).collect();
        let mut b = a.clone();
        for _ in 0..1 + rng.below(2) {
            let k = rng.below(b.len() as u64) as usize;
            match rng.below(4) {
                0 => b[k].1 = rng.below(4) as usize,
                1 if b.len() > 1 => {
                    b.remove(k);
                }
                2 => b.insert(k, step(&mut rng)),
                _ if k + 1 < b.len() => b.swap(k, k + 1),
                _ => {}
            }
        }
        for (trace, run) in [(format!("m{c}a"), &a), (format!("m{c}b"), &b)] {
            spans.push(sp(&trace, "r", None, "agent_run", "agent", 0, 100_000, "go", "done"));
            let mut at = 100;
            let mut ids = std::collections::HashSet::new();
            for s in run.iter() {
                at += s.3;
                let mut id = format!("k{}", rng.below(1_000_000));
                while !ids.insert(id.clone()) {
                    id = format!("k{}", rng.below(1_000_000));
                }
                spans.push(tool(sp(&trace, &id, Some("r"), "tool_call", &format!("execute_tool {}", NAMES[s.0]), at, at + s.4, INPUTS[s.1], ["ok", "no"][s.2]), NAMES[s.0]));
            }
        }
    }
    let fx = Fixture::new("mirror", spans);
    let shape = |d: &TraceDiff, swap: bool| {
        let mut v: Vec<(Option<String>, Option<String>)> = d.alignment.iter().map(|r| (r.a.map(|i| d.a.steps[i].span_id.clone()), r.b.map(|j| d.b.steps[j].span_id.clone()))).map(|(x, y)| if swap { (y, x) } else { (x, y) }).collect();
        v.sort();
        v
    };
    let differ = (0..cases).filter(|c| {
        let (a, b) = (format!("m{c}a"), format!("m{c}b"));
        shape(&fx.diff(&a, &b), false) != shape(&fx.diff(&b, &a), true)
    }).count();
    eprintln!("mirror: {differ} of {cases} pairs of runs are not mirrors");
}

// ---- parallel calls in another order, and a call again later (re-check 3 of the review, ANU-110) ----

/// A run of tool calls `(tool, input, start, span id)` under one root: each lasts 50 ms and outputs `ok <input>` (the
/// runs of the re-check's probe).
fn timed(trace: &str, steps: &[(String, String, i64, String)]) -> Vec<Span> {
    let mut v = vec![sp(trace, "r", None, "agent_run", "agent", 0, 1_000_000, "go", "done")];
    for (name, input, at, id) in steps {
        v.push(tool(sp(trace, id, Some("r"), "tool_call", &format!("execute_tool {name}"), *at, *at + 50, input, &format!("ok {input}")), name));
    }
    v
}

/// `(tool, input, start)` with the span ids `k0`, `k1`, ... in order.
fn at_times(steps: &[(&str, &str, i64)]) -> Vec<(String, String, i64, String)> {
    steps.iter().enumerate().map(|(k, (n, i, t))| (n.to_string(), i.to_string(), *t, format!("k{k}"))).collect()
}

/// `(tool, input)` one after the other, 100 ms apart, ids `k0`, `k1`, ...
fn one_by_one(steps: &[(&str, &str)]) -> Vec<(String, String, i64, String)> {
    steps.iter().enumerate().map(|(k, (n, i))| (n.to_string(), i.to_string(), 100 * (k as i64 + 1), format!("k{k}"))).collect()
}

/// Two calls in parallel, 1 ms apart, in the other order in B, and B makes one of them again later: the two calls
/// are pairs, and the later call is the one step only in B. Two tools, and one tool with two inputs; both ways.
#[test]
fn parallel_calls_in_another_order_and_one_again_later_are_paired() {
    let cases = [
        (at_times(&[("search", "q", 100), ("fetch", "u", 101)]), at_times(&[("fetch", "u", 100), ("search", "q", 101), ("search", "q", 5000)])),
        (at_times(&[("s", "q1", 100), ("s", "q2", 101)]), at_times(&[("s", "q2", 100), ("s", "q1", 101), ("s", "q1", 5000)])),
    ];
    let mut spans = Vec::new();
    for (k, (a, b)) in cases.iter().enumerate() {
        spans.extend(timed(&format!("p{k}a"), a));
        spans.extend(timed(&format!("p{k}b"), b));
    }
    let fx = Fixture::new("again", spans);
    for k in 0..cases.len() {
        let (a, b) = (format!("p{k}a"), format!("p{k}b"));
        let d = fx.diff(&a, &b);
        assert_eq!(d.counts, DiffCounts { same: 3, changed: 0, only_a: 0, only_b: 1 }, "{k}: {d:#?}");
        let f = d.first_difference.clone().expect("the later call");
        assert_eq!((f.change, names(&d, f.row)), (Change::OnlyB, (None, Some(format!("{b}-k2")))), "{k}");
        let d = fx.diff(&b, &a);
        assert_eq!(d.counts, DiffCounts { same: 3, changed: 0, only_a: 1, only_b: 0 }, "{k} back: {d:#?}");
        let f = d.first_difference.clone().expect("the later call");
        assert_eq!((f.change, names(&d, f.row)), (Change::OnlyA, (Some(format!("{b}-k2")), None)), "{k} back");
    }
}

/// The named cases of the re-checks' probe, both ways, with the counts (same, changed, only in A, only in B) of
/// `diff(a, b)`: loops with a call added, removed or changed, two tools in turn, a moved call, parallel calls.
#[test]
fn the_named_cases_of_the_re_checks_have_their_counts() {
    let cases: Vec<(&str, Vec<(String, String, i64, String)>, Vec<(String, String, i64, String)>, (usize, usize, usize, usize))> = vec![
        ("loop, one added", one_by_one(&[("poll", "s"); 5]), one_by_one(&[("poll", "s"); 6]), (6, 0, 0, 1)),
        // B's g is a step only in B and the four f are pairs: fewer changes than "one changed and one added".
        ("loop, g in between", one_by_one(&[("read", "f"); 4]), one_by_one(&[("read", "f"), ("read", "g"), ("read", "f"), ("read", "f"), ("read", "f")]), (5, 0, 0, 1)),
        ("two tools in turn, one changed", one_by_one(&[("read", "f"), ("grep", "x"), ("read", "f"), ("grep", "x"), ("read", "f"), ("grep", "x")]), one_by_one(&[("read", "f"), ("grep", "x"), ("read", "g"), ("grep", "x"), ("read", "f"), ("grep", "x")]), (6, 1, 0, 0)),
        ("two tools in turn, one changed in each", one_by_one(&[("read", "f"), ("grep", "x"), ("read", "f"), ("grep", "x"), ("read", "f"), ("grep", "x")]), one_by_one(&[("read", "f"), ("grep", "x"), ("read", "g"), ("grep", "y"), ("read", "f"), ("grep", "x")]), (5, 2, 0, 0)),
        ("one tool, two inputs in turn, one changed", one_by_one(&[("read", "f"), ("read", "g"), ("read", "f"), ("read", "g")]), one_by_one(&[("read", "f"), ("read", "g"), ("read", "h"), ("read", "g")]), (4, 1, 0, 0)),
        ("loop, two changed", one_by_one(&[("read", "f"); 5]), one_by_one(&[("read", "f"), ("read", "g"), ("read", "f"), ("read", "h"), ("read", "f")]), (4, 2, 0, 0)),
        ("a moved call", one_by_one(&[("x", "a"), ("x", "b"), ("x", "c"), ("x", "d")]), one_by_one(&[("x", "b"), ("x", "c"), ("x", "d"), ("x", "a")]), (5, 0, 0, 0)),
        ("loop, one removed, other steps between", one_by_one(&[("read", "f"), ("think", "p"), ("read", "f"), ("think", "p"), ("read", "f")]), one_by_one(&[("read", "f"), ("think", "p"), ("think", "p"), ("read", "f")]), (5, 0, 1, 0)),
        ("three in one millisecond, one changed", at_times(&[("read", "f", 100), ("read", "f", 100), ("read", "f", 100)]), at_times(&[("read", "f", 100), ("read", "g", 100), ("read", "f", 100)]), (3, 1, 0, 0)),
        ("one tool, crossed 1 ms apart, one again later", at_times(&[("s", "q1", 100), ("s", "q2", 101)]), at_times(&[("s", "q2", 100), ("s", "q1", 101), ("s", "q1", 5000)]), (3, 0, 0, 1)),
        ("one tool, crossed, the other again later", at_times(&[("s", "q2", 100), ("s", "q1", 101)]), at_times(&[("s", "q1", 100), ("s", "q2", 101), ("s", "q1", 5000)]), (3, 0, 0, 1)),
        ("two tools, crossed, one again later", at_times(&[("search", "q", 100), ("fetch", "u", 101)]), at_times(&[("fetch", "u", 100), ("search", "q", 101), ("search", "q", 5000)]), (3, 0, 0, 1)),
        ("two tools, crossed, the other again later", at_times(&[("fetch", "u", 100), ("search", "q", 101)]), at_times(&[("search", "q", 100), ("fetch", "u", 101), ("search", "q", 5000)]), (3, 0, 0, 1)),
    ];
    let mut spans = Vec::new();
    for (k, (_, a, b, _)) in cases.iter().enumerate() {
        spans.extend(timed(&format!("n{k}a"), a));
        spans.extend(timed(&format!("n{k}b"), b));
    }
    let fx = Fixture::new("named", spans);
    let mut wrong = Vec::new();
    for (k, (what, _, _, want)) in cases.iter().enumerate() {
        let d = fx.diff(&format!("n{k}a"), &format!("n{k}b"));
        let m = fx.diff(&format!("n{k}b"), &format!("n{k}a"));
        let got = (d.counts.same, d.counts.changed, d.counts.only_a, d.counts.only_b);
        let back = (m.counts.same, m.counts.changed, m.counts.only_b, m.counts.only_a);
        if got != *want || back != *want {
            wrong.push(format!("{what}: want {want:?}, got {got:?}, back {back:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// One edit with a known answer on 3,000 made-up pairs of runs (the generator and seed of the re-check's probe):
/// runs one call after the other, and runs of parallel groups (one to three calls, 0 or 1 ms apart) whose order B
/// shuffles; 2 tools, 3 inputs. The edits: one call changed to a new input, a new call added, a call of the run added
/// again, a group of one call removed. Each case is diffed both ways. Asserts 0 wrong for every edit of runs in
/// order and for "added", "added again" and "removed" in parallel groups; prints every count. "One call changed" in
/// parallel groups is still wrong in some cases (ANU-81; the count is in `docs/PLAN.md`, R-NEW-6).
#[test]
fn one_edit_on_made_up_runs_has_the_known_answer() {
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }
    const NAMES: [&str; 2] = ["read", "poll"];
    const INPUTS: [&str; 3] = ["f", "g", "h"];
    type Calls = Vec<Vec<(String, String)>>;
    let lay = |rng: &mut Rng, groups: &Calls, shuffle: bool| -> Vec<(String, String, i64, String)> {
        let mut out = Vec::new();
        let (mut t, mut n) = (100i64, 0);
        for g in groups {
            let mut g = g.clone();
            if shuffle {
                for i in (1..g.len()).rev() {
                    let j = rng.below(i as u64 + 1) as usize;
                    g.swap(i, j);
                }
            }
            let mut off = 0;
            for (name, input) in g {
                out.push((name, input, t + off, format!("k{}x{}", rng.below(100000), n)));
                n += 1;
                off += rng.below(2) as i64;
            }
            t += 1000;
        }
        out
    };
    let mut rng = Rng(77);
    let cases = 3000usize;
    let (mut spans, mut meta) = (Vec::new(), Vec::new());
    for c in 0..cases {
        let parallel = c % 2 == 1;
        let groups = 1 + rng.below(6) as usize;
        let ids: Vec<Vec<(usize, usize)>> = (0..groups).map(|_| (0..if parallel { 1 + rng.below(3) } else { 1 }).map(|_| (rng.below(2) as usize, rng.below(3) as usize)).collect()).collect();
        let n: usize = ids.iter().map(Vec::len).sum();
        let edit = rng.below(4);
        let a_calls: Calls = ids.iter().map(|g| g.iter().map(|&(x, y)| (NAMES[x].to_string(), INPUTS[y].to_string())).collect()).collect();
        let mut b_calls = a_calls.clone();
        let want = match edit {
            0 => {
                let g = rng.below(b_calls.len() as u64) as usize;
                let s = rng.below(b_calls[g].len() as u64) as usize;
                b_calls[g][s].1 = "fresh text".into();
                (n, 1, 0, 0)
            }
            1 => {
                let g = rng.below(b_calls.len() as u64 + 1) as usize;
                b_calls.insert(g, vec![(NAMES[rng.below(2) as usize].to_string(), "fresh text".to_string())]);
                (n + 1, 0, 0, 1)
            }
            2 => {
                let call = a_calls[rng.below(a_calls.len() as u64) as usize][0].clone();
                let g = rng.below(b_calls.len() as u64 + 1) as usize;
                b_calls.insert(g, vec![call]);
                (n + 1, 0, 0, 1)
            }
            _ => {
                let ones: Vec<usize> = (0..b_calls.len()).filter(|&g| b_calls[g].len() == 1).collect();
                if ones.is_empty() || n == 1 {
                    (n + 1, 0, 0, 0)
                } else {
                    b_calls.remove(ones[rng.below(ones.len() as u64) as usize]);
                    (n, 0, 1, 0)
                }
            }
        };
        let a = lay(&mut rng, &a_calls, false);
        let b = lay(&mut rng, &b_calls, parallel);
        spans.extend(timed(&format!("o{c}a"), &a));
        spans.extend(timed(&format!("o{c}b"), &b));
        meta.push((parallel, edit, want));
    }
    let fx = Fixture::new("oracle", spans);
    let mut wrong = std::collections::BTreeMap::new();
    let mut total = std::collections::BTreeMap::new();
    for (c, (parallel, edit, want)) in meta.iter().enumerate() {
        let d = fx.diff(&format!("o{c}a"), &format!("o{c}b"));
        let m = fx.diff(&format!("o{c}b"), &format!("o{c}a"));
        let ok = (d.counts.same, d.counts.changed, d.counts.only_a, d.counts.only_b) == *want && (m.counts.same, m.counts.changed, m.counts.only_b, m.counts.only_a) == *want;
        *total.entry((*parallel, *edit)).or_insert(0usize) += 1;
        if !ok {
            *wrong.entry((*parallel, *edit)).or_insert(0usize) += 1;
        }
    }
    let edits = ["one call changed", "a new call added", "a call added again", "a group of one removed"];
    let mut failed = Vec::new();
    for (&(parallel, edit), &t) in &total {
        let w = wrong.get(&(parallel, edit)).copied().unwrap_or(0);
        let line = format!("{}, {}: {w} wrong of {t}", if parallel { "parallel groups" } else { "in order" }, edits[edit as usize]);
        eprintln!("{line}");
        if w > 0 && !(parallel && edit == 0) {
            failed.push(line);
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
