//! Sums per group (`Store::aggregate_query`, ANU-53, group.rs) against a plain reference, on random data large
//! enough for every path of group.rs: a table of term ordinals per segment, the merge of the groups of all segments
//! cut into parts on the search threads, a group by hash (attributes, time buckets, two keys), the saved sums with
//! the spans of the edges of the hours.
//!
//! The data has the cases of a real store: many distinct users (more than the parallel merge needs), spans with no
//! user (the group `Missing`), ties of the sums at the cut of `limit`, spans with two equal tags, attribute values
//! that the mask policy changes (emails become `[EMAIL]` before the write log), traces deleted and spans replaced
//! (deleted documents in the segments), and new commits on an open store (a live store), then a read-only open.
//!
//! The reference is the rule of the docs, written again in the simplest way: every live span, its keys, its sums,
//! then the rows by key, a stable sort by the value, the cut.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;
use serde_json::json;

const HOUR: i64 = 3_600_000;
const T0: i64 = 1_790_000_000_000;
/// Users: more than `PARALLEL_GROUPS` (50,000) of group.rs, so a group by user merges on the threads.
const USERS: u64 = 90_000;

/// A folder of its own, made at once with a name no other run has; removed only by this test.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-group-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// xorshift: the same data on every run, with no crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const MODELS: [&str; 4] = ["m-small", "m-large", "m-mini", "m-code"];
const TIERS: [&str; 3] = ["gold", "silver", "bronze"];

/// A span of trace `t`. Costs are small whole nano-dollars: many sums tie.
fn span(rng: &mut Rng, t: u64, i: u64) -> Span {
    let at = T0 + rng.below(10 * 24) as i64 * HOUR + rng.below(HOUR as u64) as i64;
    let kind = if rng.below(3) == 0 { "tool_call" } else { "model_generation" };
    let mut s = Span::new(format!("t{t}"), format!("s{i}"), kind, at);
    // A few heavy users and many light ones; some spans with no user.
    s.user_id = match rng.below(20) {
        0 => None,
        1..=5 => Some(format!("user_{}", rng.below(40))),
        _ => Some(format!("user_{}", rng.below(USERS))),
    };
    s.model = (kind == "model_generation").then(|| MODELS[rng.below(4) as usize].to_string());
    s.tags = (0..rng.below(4)).map(|_| format!("tag{}", rng.below(30))).collect(); // two equal tags sometimes
    s.cost = (rng.below(4) != 0).then(|| rng.below(20) as f64 / 1e9);
    s.input_tokens = rng.below(50);
    s.output_tokens = rng.below(30);
    s.ended_at = (rng.below(5) != 0).then(|| at + rng.below(5_000) as i64);
    if rng.below(10) == 0 {
        s.status = Status::Error;
    }
    let mut attrs = serde_json::Map::new();
    if rng.below(4) != 0 {
        attrs.insert("tier".into(), json!(TIERS[rng.below(3) as usize]));
    }
    if rng.below(3) == 0 {
        attrs.insert("acct".into(), json!(rng.below(200) as i64 - 100));
    }
    if rng.below(4) == 0 {
        // an email (masked to "[EMAIL]") or a plain handle (kept)
        let v = if rng.below(2) == 0 { format!("u{}@example.com", rng.below(9)) } else { format!("handle{}", rng.below(5)) };
        attrs.insert("contact".into(), json!(v));
    }
    s.attributes = (!attrs.is_empty()).then(|| serde_json::Value::Object(attrs));
    s
}

/// The value of a span for a metric, as the docs give it.
fn metric(s: &Span, m: Metric) -> u128 {
    (match m {
        Metric::CostNanos => s.cost.map_or(0, |c| (c * 1e9).round() as u64),
        Metric::InputTokens => s.input_tokens,
        Metric::TotalTokens => s.input_tokens + s.output_tokens,
        Metric::DurationMs => s.ended_at.map_or(0, |e| (e - s.started_at) as u64),
        Metric::ErrorCount => u64::from(s.status == Status::Error || s.error.is_some()),
        other => panic!("not in this test: {other:?}"),
    }) as u128
}

/// The value of an attribute after the mask policy of the store (`builtin: email`): an email becomes `[EMAIL]`.
fn masked(v: &serde_json::Value) -> GroupKey {
    match v {
        serde_json::Value::String(s) if s.contains('@') => GroupKey::Str("[EMAIL]".into()),
        serde_json::Value::String(s) => GroupKey::Str(s.clone()),
        serde_json::Value::Number(n) => GroupKey::Num(Num::Int(n.as_i64().unwrap())),
        serde_json::Value::Bool(b) => GroupKey::Bool(*b),
        other => panic!("not in this test: {other}"),
    }
}

/// The groups of a span for a key.
fn keys(s: &Span, by: &GroupBy) -> Vec<GroupKey> {
    let one = |v: &Option<String>| vec![v.clone().map_or(GroupKey::Missing, GroupKey::Str)];
    match by {
        GroupBy::All => vec![GroupKey::All],
        GroupBy::Field(StrField::UserId) => one(&s.user_id),
        GroupBy::Field(StrField::Model) => one(&s.model),
        GroupBy::Field(StrField::Kind) => one(&Some(s.kind.clone())),
        GroupBy::Field(StrField::Tag) => {
            let tags: BTreeSet<&String> = s.tags.iter().collect();
            if tags.is_empty() { vec![GroupKey::Missing] } else { tags.into_iter().map(|t| GroupKey::Str(t.clone())).collect() }
        }
        GroupBy::Attribute(path) => {
            let v = s.attributes.as_ref().and_then(|a| a.get(path));
            vec![v.map_or(GroupKey::Missing, masked)]
        }
        GroupBy::Time { bucket_ms } => vec![GroupKey::Time(s.started_at.div_euclid(*bucket_ms) * bucket_ms)],
        other => panic!("not in this test: {other:?}"),
    }
}

fn nearest_rank(mut v: Vec<u64>, p: f64) -> Option<u64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len() as f64;
    let rank = ((p / 100.0 * n).ceil() as usize).max(1);
    Some(v[rank - 1])
}

#[derive(Default, Clone)]
struct Group {
    count: u64,
    sums: Vec<u128>,
    durations: Vec<u64>,
}

/// One row of the reference, before the cut: (key, key2, count, sums, exact percentiles of the duration).
type Row = (GroupKey, Option<GroupKey>, u64, Vec<u128>, Vec<Option<u64>>);

/// The rows of a sort: by key, then a stable sort by the value (no value last), then the cut.
fn sorted<T>(mut rows: Vec<(GroupKey, T)>, value: impl Fn(&T) -> Option<u128>, sort: Option<GroupSort>, limit: Option<usize>) -> Vec<(GroupKey, T)> {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(GroupSort { order, .. }) = sort {
        rows.sort_by(|a, b| match (value(&a.1), value(&b.1)) {
            (Some(x), Some(y)) if order == Order::Desc => y.cmp(&x),
            (Some(x), Some(y)) => x.cmp(&y),
            (x, y) => y.is_some().cmp(&x.is_some()),
        });
    }
    rows.truncate(limit.unwrap_or(usize::MAX));
    rows
}

/// The answer of the reference for `q` over `live` (only exact percentiles of the duration).
fn reference(live: &BTreeMap<(String, String), Span>, q: &AggregateQuery) -> Vec<Row> {
    let (bucket, by) = match &q.then_by {
        None => (None, &q.group_by),
        Some(t) => match q.group_by {
            GroupBy::Time { bucket_ms } => (Some(bucket_ms), t),
            _ => panic!("then_by needs a time bucket"),
        },
    };
    let mut groups: BTreeMap<(GroupKey, Option<GroupKey>), Group> = BTreeMap::new();
    for s in live.values() {
        let f = &q.filter;
        if f.from.is_some_and(|x| s.started_at < x) || f.to.is_some_and(|x| s.started_at >= x) || f.kind.as_ref().is_some_and(|k| *k != s.kind) {
            continue;
        }
        for k in keys(s, by) {
            let key = match bucket {
                None => (k, None),
                Some(b) => (GroupKey::Time(s.started_at.div_euclid(b) * b), Some(k)),
            };
            let g = groups.entry(key).or_insert_with(|| Group { sums: vec![0; q.metrics.len()], ..Default::default() });
            g.count += 1;
            g.sums.iter_mut().zip(&q.metrics).for_each(|(x, m)| *x += metric(s, *m));
            if let Some(e) = s.ended_at {
                g.durations.push((e - s.started_at) as u64);
            }
        }
    }
    let pcts = |g: &Group| q.percentiles.iter().map(|p| nearest_rank(g.durations.clone(), p.p)).collect::<Vec<_>>();
    let value = |by: GroupSortBy, count: u64, sums: &[u128], pct: &[Option<u64>]| match by {
        GroupSortBy::Count => Some(count as u128),
        GroupSortBy::Sum(i) => Some(sums[i]),
        GroupSortBy::Percentile(i) => pct[i].map(u128::from),
    };
    let by_value = |x: &(u64, Vec<u128>, Vec<Option<u64>>)| q.sort.and_then(|s| value(s.by, x.0, &x.1, &x.2));
    if bucket.is_none() {
        let rows: Vec<(GroupKey, (u64, Vec<u128>, Vec<Option<u64>>))> =
            groups.iter().map(|((k, _), g)| (k.clone(), (g.count, g.sums.clone(), pcts(g)))).collect();
        return sorted(rows, by_value, q.sort, q.limit).into_iter().map(|(k, (c, s, p))| (k, None, c, s, p)).collect();
    }
    // Two keys: the series (one value of `then_by` over all buckets) are sorted and cut.
    let mut series: BTreeMap<GroupKey, Group> = BTreeMap::new();
    for ((_, k2), g) in &groups {
        let s = series.entry(k2.clone().unwrap()).or_insert_with(|| Group { sums: vec![0; q.metrics.len()], ..Default::default() });
        s.count += g.count;
        s.sums.iter_mut().zip(&g.sums).for_each(|(a, b)| *a += b);
        s.durations.extend(&g.durations);
    }
    let series: Vec<(GroupKey, (u64, Vec<u128>, Vec<Option<u64>>))> = series.iter().map(|(k, g)| (k.clone(), (g.count, g.sums.clone(), pcts(g)))).collect();
    let place: BTreeMap<GroupKey, usize> = sorted(series, by_value, q.sort, q.limit).into_iter().enumerate().map(|(i, (k, _))| (k, i)).collect();
    let mut rows: Vec<(usize, Row)> = groups
        .iter()
        .filter_map(|((k, k2), g)| place.get(k2.as_ref().unwrap()).map(|&i| (i, (k.clone(), k2.clone(), g.count, g.sums.clone(), pcts(g)))))
        .collect();
    rows.sort_by(|a, b| a.1 .0.cmp(&b.1 .0).then(a.0.cmp(&b.0)));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// The queries of the test: every shape that group.rs runs in its own way.
fn queries() -> Vec<(&'static str, AggregateQuery)> {
    let by_user = GroupBy::Field(StrField::UserId);
    let desc = |by| Some(GroupSort { by, order: Order::Desc });
    let asc = |by| Some(GroupSort { by, order: Order::Asc });
    let cost = vec![Metric::CostNanos, Metric::InputTokens];
    let q = |group_by: GroupBy, metrics: Vec<Metric>, sort, limit| AggregateQuery { group_by, metrics, sort, limit, ..Default::default() };
    let last_week = Filter { from: Some(T0 + 3 * 24 * HOUR), ..Default::default() };
    // A few of the users of each segment: their groups are put in order by a sort, not by a walk of the table.
    let one_hour = Filter { from: Some(T0 + 100 * HOUR), to: Some(T0 + 101 * HOUR), ..Default::default() };
    vec![
        ("top 10 users by cost", AggregateQuery { filter: last_week.clone(), ..q(by_user.clone(), cost.clone(), desc(GroupSortBy::Sum(0)), Some(10)) }),
        ("users of one hour, top 100 by count", AggregateQuery { filter: one_hour.clone(), ..q(by_user.clone(), cost.clone(), desc(GroupSortBy::Count), Some(100)) }),
        ("users of one hour by key, all", AggregateQuery { filter: one_hour, ..q(by_user.clone(), cost.clone(), None, None) }),
        ("top 1,000 users by cost (ties at the cut)", q(by_user.clone(), cost.clone(), desc(GroupSortBy::Sum(0)), Some(1_000))),
        ("top 30,000 users by input, ascending", q(by_user.clone(), cost.clone(), asc(GroupSortBy::Sum(1)), Some(30_000))),
        ("users by count, all", q(by_user.clone(), vec![], desc(GroupSortBy::Count), None)),
        ("users by key, all", q(by_user.clone(), cost.clone(), None, None)),
        ("users by key, first 77", q(by_user.clone(), cost.clone(), None, Some(77))),
        ("users, limit 0", q(by_user.clone(), cost.clone(), desc(GroupSortBy::Sum(0)), Some(0))),
        (
            "users by p90 of the duration",
            AggregateQuery {
                percentiles: vec![Percentile { p: 90.0, ..Default::default() }, Percentile { p: 50.0, ..Default::default() }],
                ..q(by_user.clone(), vec![Metric::DurationMs], desc(GroupSortBy::Percentile(0)), Some(500))
            },
        ),
        ("tags (two values on a span)", q(GroupBy::Field(StrField::Tag), vec![Metric::ErrorCount, Metric::CostNanos], desc(GroupSortBy::Sum(0)), None)),
        (
            "models from the saved sums and the edges",
            AggregateQuery {
                filter: Filter { kind: Some("model_generation".into()), from: Some(T0 + HOUR / 2), to: Some(T0 + 200 * HOUR + 77), ..Default::default() },
                ..q(GroupBy::Field(StrField::Model), vec![Metric::CostNanos, Metric::TotalTokens, Metric::ErrorCount], None, None)
            },
        ),
        ("attribute tier", q(GroupBy::Attribute("tier".into()), cost.clone(), None, None)),
        ("attribute acct (numbers)", q(GroupBy::Attribute("acct".into()), cost.clone(), asc(GroupSortBy::Sum(0)), Some(50))),
        ("attribute contact (masked)", q(GroupBy::Attribute("contact".into()), vec![Metric::CostNanos], None, None)),
        ("per hour", q(GroupBy::Time { bucket_ms: HOUR }, cost.clone(), None, None)),
        (
            "per day, top 25 users by cost (two keys)",
            AggregateQuery {
                then_by: Some(by_user.clone()),
                ..q(GroupBy::Time { bucket_ms: 24 * HOUR }, cost.clone(), desc(GroupSortBy::Sum(0)), Some(25))
            },
        ),
        ("per 6 hours, tiers by key (two keys)", AggregateQuery { then_by: Some(GroupBy::Attribute("tier".into())), ..q(GroupBy::Time { bucket_ms: 6 * HOUR }, cost, None, None) }),
    ]
}

fn check_all(st: &Store, live: &BTreeMap<(String, String), Span>, when: &str) {
    for (name, q) in queries() {
        let got: Vec<Row> = st
            .aggregate_query(&q)
            .unwrap_or_else(|e| panic!("{when}, {name}: {e}"))
            .into_iter()
            .map(|r| (r.key, r.key2, r.count, r.sums.into_iter().map(u128::from).collect(), r.percentiles))
            .collect();
        let want = reference(live, &q);
        if got != want {
            let i = got.iter().zip(&want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
            panic!("{when}, {name}: {} rows, want {}; first difference at row {i}: got {:?}, want {:?}", got.len(), want.len(), got.get(i), want.get(i));
        }
        assert!(!want.is_empty() || q.limit == Some(0), "{when}, {name}: the reference has no row: a weak case");
    }
}

/// Every shape against the reference: after writes in several commits, after deletes and replaced spans, after new
/// commits on the open store, and on a read-only open of the closed store.
#[test]
fn every_group_shape_is_the_reference() -> Result<()> {
    let dir = Dir::new("shapes");
    let mask: MaskPolicy = serde_json::from_value(json!({"rules": [{"builtin": "email"}]})).unwrap();
    let opts = || Options { durability: Durability::None, commit_interval: None, mask: Some(mask.clone()), ..Options::default() };
    let st = Store::open(&dir.0, opts())?;
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut live: BTreeMap<(String, String), Span> = BTreeMap::new();
    let (mut t, mut i) = (0u64, 0u64);
    let mut batch = |rng: &mut Rng, live: &mut BTreeMap<(String, String), Span>, spans: u64| -> Vec<Span> {
        let mut out = vec![];
        while (out.len() as u64) < spans {
            t += 1;
            for _ in 0..1 + rng.below(6) {
                i += 1;
                let s = span(rng, t, i);
                live.insert((s.trace_id.clone(), s.span_id.clone()), s.clone());
                out.push(s);
            }
        }
        out
    };
    // Six commits: six segments or more, so the groups of each segment are merged.
    for _ in 0..6 {
        st.write(batch(&mut rng, &mut live, 25_000))?;
        st.commit()?;
    }
    check_all(&st, &live, "after the writes");

    // Deleted traces and replaced spans: deleted documents in the segments.
    let traces: Vec<String> = live.keys().map(|k| k.0.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let gone: BTreeSet<&String> = traces.iter().step_by(37).collect();
    for tr in &gone {
        st.delete_trace(tr)?;
    }
    live.retain(|k, _| !gone.contains(&k.0));
    let keys: Vec<(String, String)> = live.keys().cloned().collect();
    let mut replaced = vec![];
    for (n, k) in keys.iter().enumerate().filter(|(n, _)| n % 41 == 0) {
        let mut s = span(&mut rng, 0, n as u64);
        (s.trace_id, s.span_id) = k.clone();
        live.insert(k.clone(), s.clone());
        replaced.push(s);
    }
    st.upsert(replaced)?;
    st.commit()?;
    let deleted: u32 = st.segments()?.iter().filter(|s| s.index == "spans").map(|s| s.deleted_docs).sum();
    check_all(&st, &live, "after deletes and replaced spans");

    // A live store: new spans in new commits, read by the same open store.
    for _ in 0..2 {
        st.write(batch(&mut rng, &mut live, 15_000))?;
        st.commit()?;
        check_all(&st, &live, "after a new commit");
    }
    let segments = st.segments()?.iter().filter(|s| s.index == "spans").count();
    st.close()?;

    let ro = Store::open(&dir.0, Options { read_only: true, ..Options::default() })?;
    check_all(&ro, &live, "read-only");
    drop(ro);

    // The data made the cases this test is for.
    let users: BTreeSet<&String> = live.values().filter_map(|s| s.user_id.as_ref()).collect();
    assert!(users.len() > 60_000, "{} users: too few for the merge on the threads", users.len());
    assert!(segments >= 2, "{segments} span segments: the merge of segments is not tested");
    assert!(deleted > 0, "no deleted document was seen: the deletes did not reach the segments before the check");
    assert!(testing::ORDS_TABLES.load(Relaxed) > 0, "no segment grouped by its table of term ordinals");
    assert!(testing::PARALLEL_MERGES.load(Relaxed) > 0, "no merge of the groups was cut into parts on the threads");
    Ok(())
}

/// A group whose sum does not fit 64 bits is an error, also when `limit` cuts its row.
#[test]
fn a_sum_over_64_bits_is_an_error_also_in_a_cut_row() -> Result<()> {
    let dir = Dir::new("overflow");
    let st = Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, ..Options::default() })?;
    let mut spans = vec![];
    for (n, user) in ["a", "b", "b", "c"].iter().enumerate() {
        let mut s = Span::new(format!("t{n}"), "s", "tool_call", T0 + n as i64);
        s.user_id = Some(user.to_string());
        s.input_tokens = u64::MAX / 2 + 1;
        spans.push(s);
    }
    st.write(spans)?;
    st.commit()?;
    let q = AggregateQuery {
        group_by: GroupBy::Field(StrField::UserId),
        metrics: vec![Metric::InputTokens],
        sort: Some(GroupSort { by: GroupSortBy::Count, order: Order::Asc }),
        limit: Some(1),
        ..Default::default()
    };
    match st.aggregate_query(&q) {
        Err(Error::InvalidQuery(m)) => assert!(m.contains("does not fit in 64 bits") && m.contains("\"b\""), "{m}"),
        other => panic!("{other:?}"),
    }
    Ok(())
}
