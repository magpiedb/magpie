//! A purge: the same rows of the same runs in a new file, and the text of a row with no document is not in it. Every
//! other row keeps its number, so the two columns of the store stay as they are.
use crate::build::Plan;
use crate::runs::{Run, Runs, Source, special};
use crate::scan::{NONE, ParsedRun};
use crate::search::Snap;
use crate::util::*;
use crate::write::Shape;
use std::io::Write;

/// The generation of the files that a purge writes here, and of the files before it. A layout after a purge has its plan
/// in a file of its own.
pub fn generation(dir: &std::path::Path) -> u32 { 1 + dir.join("plan.json").exists() as u32 }

/// A run again, as `runs.rs` `encode` writes it. A live row takes from the first live row that has the same pieces of
/// text (the nodes of its input from the root on) as many of them as it can: each piece that a live row has is written
/// once, no other one is. A dead row is empty: it takes nothing of the row before it, so it starts no tree.
fn again(r: &ParsedRun, live: impl Fn(usize) -> bool) -> [Vec<u8>; 3] {
    let nodes = &r.layout.nodes;
    let [mut head, mut tails, mut outs] = [vec![], vec![], vec![]];
    let (mut has, mut size) = (vec![NONE; nodes.len()], vec![0; r.layout.rows.len()]);
    for (i, x) in r.layout.rows.iter().enumerate() {
        let (mut path, mut n) = (vec![], x.node);
        while n != NONE { path.push(n as usize); n = nodes[n as usize].parent }
        path.reverse();
        if !live(i) {
            vput(&mut head, (i > 0) as u64);
            if i > 0 { vput(&mut head, size[i - 1]) }
            head.extend([0, 0]);
            continue;
        }
        let text = |l: &[usize]| l.iter().map(|n| (nodes[*n].to - nodes[*n].from) as u64).sum::<u64>();
        let (old, new) = path.split_at(path.iter().take_while(|n| has[**n] != NONE).count());
        match old.last().map(|n| has[*n] as usize) {
            Some(up) => { vput(&mut head, (i - up) as u64); vput(&mut head, size[up] - text(old)) }
            None => vput(&mut head, 0),
        }
        vput(&mut head, text(new));
        vput(&mut head, (x.out.1 - x.out.0) as u64);
        for n in new { has[*n] = i as u32; tails.extend(&r.tails[nodes[*n].from as usize..nodes[*n].to as usize]) }
        outs.extend(&r.outs[x.out.0 as usize..x.out.1 as usize]);
        size[i] = text(&path);
    }
    [head, tails, outs]
}

/// The packs of the layout `from` again, in the folder `to`. Gives what the checks need: the runs, in which a purged row
/// has the line (0, 0), and the plan.
pub fn purge(from: &str, to: &str, runs: &Runs, plan: &Plan, shape: Shape) -> Res<(Runs, Plan)> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to)?;
    for f in ["facts", "refs"] { crate::build::copy(&format!("{from}/{f}"), &format!("{to}/{f}"))? }
    let (snap, src) = (Snap::open(from)?, Source::open(&runs.source)?);
    let mut new = Runs { source: runs.source.clone(), raw: runs.raw, rows: runs.rows, runs: vec![], live: runs.live.clone() };
    let mut done = Plan { packs: vec![], stay: vec![], over: plan.over };
    let (mut bin, mut at) = (std::io::BufWriter::new(std::fs::File::create(format!("{to}/runs.bin"))?), 0);
    for (ids, x) in plan.packs.iter().zip(&snap.packs) {
        let (p, first) = (&x.pack, new.runs.len());
        for (i, f) in p.frames.iter().enumerate() {
            p.frame(i, |parsed| {
                for (r, run) in (f.first_run as usize..).zip(&parsed.runs) {
                    let (old, row) = (&runs.runs[ids[r]], p.run_rows(r).start);
                    let is = |j: usize| x.live.as_ref().is_none_or(|l| l.has(row + j));
                    let [head, tails, outs] = again(run, is);
                    let lines: Vec<(u64, u32)> = old.lines.iter().enumerate().map(|(j, l)| if is(j) { *l } else { (0, 0) }).collect();
                    let (mut times, mut whole, mut largest) = ((i64::MAX, i64::MIN), 0, 0);
                    for l in lines.iter().filter(|l| l.1 > 0) {
                        let s = src.at(*l)?;
                        let n = (s.input.len() + s.output.len()) as u64;
                        (times, whole, largest) = ((times.0.min(s.started_at), times.1.max(s.started_at)), whole + n, largest.max(n));
                    }
                    let special = special(std::str::from_utf8(&tails)?) | special(std::str::from_utf8(&outs)?);
                    new.runs.push(Run { trace: old.trace.clone(), epoch: old.epoch, at, head: head.len() as u32, tails: tails.len() as u32, outs: outs.len() as u32, whole, largest, first: times.0, last: times.1, special, lines });
                    for b in [head, tails, outs] { bin.write_all(&b)?; at += b.len() as u64 }
                }
                Ok(())
            })?;
        }
        done.packs.push((first..new.runs.len()).collect());
    }
    bin.flush()?;
    for (i, l) in done.packs.iter().enumerate() { crate::write::write(&format!("{to}/{i}.pack"), to, &new, l, i as u64, 2, shape)?; }
    serde_json::to_writer(std::fs::File::create(format!("{to}/plan.json"))?, &done)?;
    serde_json::to_writer(std::fs::File::create(format!("{to}/runs.json"))?, &new)?;
    Ok((new, done))
}
/// The purge of a layout of a data set, for `check` and `ask`.
pub fn of_a_layout(dir: &str, name: &str, to: &str) -> Res<()> {
    let (runs, plan) = crate::ask::chosen(dir, name)?;
    let (new, done) = purge(&format!("{dir}/{name}"), &format!("{dir}/{to}"), &runs, &plan, crate::write::SHAPE)?;
    let bytes = |n: &str| -> Res<u64> { (0..done.packs.len()).map(|i| Ok(std::fs::metadata(format!("{dir}/{n}/{i}.pack"))?.len())).sum() };
    println!("{}", serde_json::json!({"layout": to, "of": name, "packs": done.packs.len(), "rows_with_no_text_now": new.runs.iter().flat_map(|r| &r.lines).filter(|l| l.1 == 0).count(), "bytes_before": bytes(name)?, "bytes": bytes(to)?}));
    Ok(())
}
