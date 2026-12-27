"""The planted bugs of gate 1 of the tight pack (ANU-157): the reader of one pack file.

    python3 results/pack-gate1/plant.py [a part of a name ..]     from the repo root, with nothing else building

It plants one bug at a time in crates/core/src/pack/, runs the tests of the gate in a debug build
(`--test pack_read` and the unit tests of the module), puts the file back, and says which tests fail.
A bug that no test catches is NOT CAUGHT. With no name it plants every bug and writes planted.json next to itself.
Before a run: the tests must pass on the unchanged code (the first line of the output says so)."""
import subprocess, sys, re, json
R='crates/core/src/pack/read.rs'; F='crates/core/src/pack/format.rs'; U='crates/core/src/pack/util.rs'
bugs=[
 ("a varint in a longer form is read", U, "if (i > 0 && *c == 0) || (i == 9 && *c > 1) {", "if i == 9 && *c > 1 {"),
 ("a 10th byte over 1 is read", U, "if (i > 0 && *c == 0) || (i == 9 && *c > 1) {", "if i > 0 && *c == 0 {"),
 ("an unknown flag is taken", F, "if p.flags & !SKIP != 0 {", "if false {"),
 ("an unknown kind with no SKIP is taken", F, "if !(FRAMES..=BLOCKS).contains(&p.kind) && p.flags & SKIP == 0 {", "if false {"),
 ("two parts of one kind are taken", F, "if list.iter().any(|q: &Piece| q.kind == p.kind) {", "if false {"),
 ("more runs than rows are taken", F, "if rows as usize > MAX_PACK_ROWS || runs > rows || frames > runs {", "if rows as usize > MAX_PACK_ROWS {"),
 ("rows over the limit are taken", F, "if rows as usize > MAX_PACK_ROWS || runs > rows || frames > runs {", "if runs > rows || frames > runs {"),
 ("another tokenizer is taken", F, "if tokenizer != TOKENIZER {", "if false {"),
 ("a schema outside the list is taken", R, "if !SCHEMAS.contains(&foot.schema) {", "if false {"),
 ("another pack id or generation is taken", R, "if (foot.id, foot.generation) != (id, generation) {", "if false {"),
 ("parts 7 to 9 need not come together", R, "if keys != [keys[0]; 3] {", "if false {"),
 ("a part that is no block may say plain bytes", R, ".find(|p| p.plain != 0) {", ".find(|_| false) {"),
 ("a start text of zstd's own kind is taken", R, "if start.starts_with(&TRAINED) {", "if false {"),
 ("the limit of a packed part is not tested", R, "if p.plain > most as u64 {", "if false {"),
 ("the bound of a packed part is not tested", R, "if p.len > packed_bound(p.plain as usize) as u64 {", "if false {"),
 ("the checksum of a block is not tested", R, "if crc32fast::hash(z) != crc {", "if false {"),
 ("two zstd frames are one block", R, "if z.len() < 5 || z[..4] != ZSTD || zstd_safe::find_frame_compressed_size(z) != Ok(z.len()) {", "if z.len() < 5 || z[..4] != ZSTD {"),
 ("a skippable frame is a block", R, "if z.len() < 5 || z[..4] != ZSTD || zstd_safe::find_frame_compressed_size(z) != Ok(z.len()) {", "if z.len() < 5 || zstd_safe::find_frame_compressed_size(z) != Ok(z.len()) {"),
 ("a dictionary id is taken", R, "if z[4] & 3 != 0 {", "if false {"),
 ("the content size is not looked at before the reserve", R, "Ok(Some(n)) if n != plain as u64 => return bad(\"a block of a pack has another length\"),", "Ok(Some(n)) if n == u64::MAX => return bad(\"a block of a pack has another length\"),"),
 ("a frame with no run is taken", R, "if runs == 0 || latest < earliest ||", "if latest < earliest ||"),
 ("a frame that ends before it starts is taken", R, "if runs == 0 || latest < earliest ||", "if runs == 0 ||"),
 ("the bound of a packed frame is not tested", R, "len > packed_bound(plain) as u64 || len > text.len - at {", "len > text.len - at {"),
 ("a main tree after the last row is taken", R, "if m >= n as u64 {", "if m > n as u64 {"),
 ("bytes after the directory are taken", R, "if rows != foot.rows || !b.is_empty() {", "if rows != foot.rows {"),
 ("pages need not fill their part", R, "if !b.is_empty() || at != [parts[0].len, parts[1].len] {\n            return bad(\"the pages of a pack do not fill their part\");\n        }\n        drop(t);", "drop(t);"),
 ("first keys of pages need not rise", R, "if first <= last {", "if false {"),
 ("common keys before the first page", R, "> commons || (i == 0 && commons != 0) {", "> commons {"),
 ("the bound of a packed page is not tested", R, "if len > packed_bound(plain) as u64 || len > parts[i].len - at[i] {", "if len > parts[i].len - at[i] {"),
 ("streams longer than their page are taken", R, "if cuts[0].saturating_add(cuts[1]) > rows.plain as u64 {", "if false {"),
 ("16 lists are taken", R, "if n > MAX_LISTS as u64 {", "if n > 1000 {"),
 ("lists of an unknown kind are read", R, "if kind == KEY_KIND {", "if kind < 100 {"),
 ("the limit of the lists is tested for an unknown kind", R, "let (n, kind) = (vget(&mut b)?, vget(&mut b)?);", "let (n, kind) = (upto(&mut b, MAX_LISTS, \"lists\")? as u64, vget(&mut b)?);"),
 ("257 blocks are taken", R, 'let n = upto(&mut b, MAX_BLOCKS, "popular blocks")?;', 'let n = upto(&mut b, 100_000, "popular blocks")?;'),
 ("a block may end inside a word", R, "if !text.bytes().last().is_some_and(plain) {", "if text.is_empty() {"),
 ("the rows of a block are not tested at the open", R, "list(&first_row, &main, runs as u64, &mut s, Streams::All, None, false, Sink::Check)?;", "list(&first_row, &main, runs as u64, &mut s, Streams::All, None, false, Sink::Skip)?;"),
 ("bytes after the blocks are taken", R, "if !b.is_empty() {\n                return bad(\"the popular blocks of a pack have bytes too many\");\n            }", ""),
 ("the number of common keys of a page is not tested", R, "if table.pages.get(page + 1).is_some_and(|n| n.commons != w.next_common) {", "if false {"),
 ("a page may have a key of the next page", R, "if !w.any || to_first(&w, page + 1).is_some_and(|o| o.is_ge()) {", "if !w.any {"),
 ("a page may have no key", R, "if !w.any || to_first(&w, page + 1).is_some_and(|o| o.is_ge()) {", "if to_first(&w, page + 1).is_some_and(|o| o.is_ge()) {"),
 ("the first key of the table is not tested", R, "if wanted.is_empty() && to_first(&w, page) != Some(std::cmp::Ordering::Equal) {", "if false {"),
 ("a page that was read whole may have rows left", R, "if last == wanted.len() && w.names.is_empty() {\n            self.next(&mut w)?;\n        }", ""),
 ("a word may come twice", R, "if new <= old {", "if new < old {"),
 ("a word over 1,023 bytes with same bytes is taken", R, "if same > w.word.len() as u64 || same as usize + n > MAX_WORD {", "if same > w.word.len() as u64 {"),
 ("a word that is not UTF-8 is taken", R, "if look && std::str::from_utf8(&w.word).is_err() {", "if false {"),
 ("a longer key may come twice", R, "if w.any && (d, e) == (0, 0) {", "if false {"),
 ("a key in more runs than the pack has", R, "if w.left > self.runs() as u64 {", "if false {"),
 ("a run after the last one is taken", R, "if run >= main.len() {", "if run > main.len() + 1000000 {"),
 ("rows after the end of a run are taken", F, "if k >= n as u64 {\n            return wrong();\n        }", ""),
 ("an interval after the end of a run is taken", F, "if to > n as u64 {\n                return wrong();\n            }", ""),
 ("an unknown bit of the mask is taken", R, "if mask & !SPECIAL != 0 {", "if false {"),
 ("texts need not be UTF-8", R, "let (Ok(rests), Ok(outs)) = (std::str::from_utf8(rests), std::str::from_utf8(b)) else { return bad(\"a text of a pack is not UTF-8\") };", "let (rests, outs) = unsafe { (std::str::from_utf8_unchecked(rests), std::str::from_utf8_unchecked(b)) };"),
 ("a text may be cut inside a character", R, "if !rests.is_char_boundary(t + x) || !outs.is_char_boundary(o + y) {", "if false {"),
 ("a shared part may end inside a word", R, "if !super::format::plain(plain[(a.rest + keep - a.keep - 1) as usize]) {", "if false {"),
 ("a backslash is a plain sign", F, "b < 0x80 && !b.is_ascii_alphanumeric() && b != b'\\\\'", "b < 0x80 && !b.is_ascii_alphanumeric()"),
 ("a byte that is not ASCII is a plain sign", F, "b < 0x80 && !b.is_ascii_alphanumeric() && b != b'\\\\'", "!b.is_ascii_alphanumeric() && b != b'\\\\'"),
 ("a whole shared input may go on", R, "if keep > 0 && !(keep == rows[up].keep + rows[up].rest_len && x == 0) {", "if keep > 0 && !(keep == rows[up].keep + rows[up].rest_len) {"),
 ("the main tree of the directory is not compared", R, "if tree != Some(main) {", "if false {"),
 ("bytes after the texts of a frame are taken", R, "if !head.is_empty() || t != rests.len() || o != outs.len() {", "if !head.is_empty() {"),
 ("the walk up takes the wrong piece of a shared part", R, "to[from + a.keep as usize..from + need as usize].copy_from_slice(&self.plain[a.rest as usize..(a.rest + need - a.keep) as usize]);", "to[from + a.keep as usize..from + need as usize].copy_from_slice(&self.plain[(a.rest + a.rest_len + a.keep - need) as usize..(a.rest + a.rest_len) as usize]);"),
 ("a longer key reads its rows among all rows of the run", R, "let m = can.partition_point(|i| *i < r.start + m);", "let m = m.min(can.len());"),
 ("a key that is not common is read with ENDS", R, "let streams = if self.list > 1 && self.common.is_none() { Streams::Runs } else { Streams::All };", "let streams = Streams::All;"),
 ("the number of a common key starts at 0 on each page", R, "next_common: p.commons, common: None", "next_common: 0, common: None"),
]
import os
out=[]
only=sys.argv[1:]
clean=subprocess.run('cargo test -p magpiedb --test pack_read 2>&1 && cargo test -p magpiedb --lib pack:: 2>&1',shell=True,capture_output=True,text=True)
assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug'
print('with no planted bug: every test passes',flush=True)
for name,file,old,new in bugs:
    if only and not any(o in name for o in only): continue
    s=open(file).read()
    if s.count(old)!=1: out.append((name,'NOT PLANTED: %d places'%s.count(old),[])); print(out[-1],flush=True); continue
    open(file,'w').write(s.replace(old,new))
    try:
        p=subprocess.run('cargo test -p magpiedb --test pack_read 2>&1; cargo test -p magpiedb --lib pack:: 2>&1',shell=True,capture_output=True,text=True)
    finally:
        open(file,'w').write(s)
    t=p.stdout
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',t,re.M)))
    err='does not compile' if 'error[' in t or 'error: could not compile' in t else ''
    out.append((name, err or ('CAUGHT' if failed else 'NOT CAUGHT'), failed)); print(out[-1],flush=True)
if not only: json.dump([{'bug':o[0],'verdict':o[1],'tests_that_fail':o[2]} for o in out],open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json'),'w'),indent=1)
print(sum(o[1]=='CAUGHT' for o in out),'of',len(out),'caught')
