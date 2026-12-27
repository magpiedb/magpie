"""The planted bugs of the review. From the root of a clean copy of the branch: python3 review/tests/plant.py [out.json]
One bug at a time; the unit tests of the module and the three test files of the builders run, every test to its end."""
import subprocess, sys, re, json
D='crates/core/src/pack/'
B=[
 ("format.rs","a backslash is a plain sign","!b.is_ascii_alphanumeric() && b != b'\\\\'","!b.is_ascii_alphanumeric()"),
 ("format.rs","ENDS may start right after the last row","if k >= n as u64 {","if k > n as u64 {"),
 ("format.rs","a footer may have more runs than rows","|| runs > rows || frames > runs","|| frames > runs"),
 ("format.rs","the start text may have 8 MiB","pub const MAX_START: usize = 4 << 20;","pub const MAX_START: usize = 8 << 20;"),
 ("format.rs","a page of a list may have 1 byte more","pub const MAX_PAGE: usize = 4 * MAX_PACK_ROWS + (64 << 10);","pub const MAX_PAGE: usize = 4 * MAX_PACK_ROWS + (64 << 10) + 1;"),
 ("read.rs","the last key of a page may be the first of the next one","if !w.any || to_first(&w, page + 1).is_some_and(|o| o.is_ge()) {","if !w.any || to_first(&w, page + 1).is_some_and(|o| o.is_gt()) {"),
 ("read.rs","the first word of a page is looked for on the page before","if self.words.word(mid) <= word { lo = mid + 1 }","if self.words.word(mid) < word { lo = mid + 1 }"),
 ("read.rs","a cut inside a character is not looked at when the rest is ASCII","let look = !new.is_ascii() || old.first().is_some_and(|c| c & 0xC0 == 0x80);","let look = !new.is_ascii();"),
 ("read.rs","a dictionary id of 2 bytes is taken","if z[4] & 3 != 0 {","if z[4] & 1 != 0 {"),
 ("read.rs","whole() reads the first 64 KiB of a part","                at += n as u64;","                at = p.len; let _ = n;"),
 ("read.rs","frame_of is wrong for the first row of a frame","self.frames.partition_point(|f| f.first_row as usize <= row) - 1)","self.frames.partition_point(|f| (f.first_row as usize) < row).max(1) - 1)"),
 ("read.rs","main_row leaves out the first row of the run","(self.first_row[run] + self.main[run]) as usize","self.main[run] as usize"),
 ("write.rs","the mask has no bit for the capital sharp s","'ß' | 'ẞ' => 1,","'ß' => 1,"),
 ("write.rs","the earliest start is the one of the first row of the run","t.times = (t.times.0.min(started_at), t.times.1.max(started_at));","t.times = (t.times.0, t.times.1.max(started_at));"),
 ("write.rs","a word too long at the end of a piece is forgotten","if positions != at {","if false && positions != at {"),
 ("write.rs","a start text may begin as a dictionary of zstd","while start.starts_with(&TRAINED) {","while false {"),
 ("write.rs","a block in another tree may start inside a word",".find(|a| *a == 0 || plain(root.as_bytes()[a - 1]))",".find(|_| true)"),
 ("write.rs","a failed pack leaves its file","let _ = std::fs::remove_file(path);",""),
 ("write.rs","one row more than a pack can have","+ t.given as usize + 1 > MAX_PACK_ROWS","+ t.given as usize > MAX_PACK_ROWS"),
 ("write.rs","a list keeps 2 GiB in memory","self.key_bytes >= self.room ||","self.key_bytes >= 1 << 31 ||"),
 ("check.rs","a row after the latest time of its frame passes","if s.started_at < lo || s.started_at > hi {","if s.started_at < lo {"),
 ("check.rs","the Kelvin sign needs no bit","'\\u{212A}' => 4,","'\\u{212A}' => 0,"),
 ("check.rs","a block may start inside a word","if (at == 0 || plain(t[at - 1])) && t[at..","if t[at.."),
 ("check.rs","a row with no document may have a text","if !(text.is_empty() && output.is_empty()) {","if false {"),
 ("check.rs","the checksum of a frame is not tested","if crc32fast::hash(&z) != crc {","if false && crc32fast::hash(&z) != crc {"),
 ("check.rs","a list 2 or more with a wrong common key passes","if sums[n][0] != sums[n][1] {","if n == 2 && sums[n][0] != sums[n][1] {"),
]
T=['cargo test --release --no-fail-fast -p magpiedb --lib pack:: 2>&1','cargo test --release --no-fail-fast -p magpiedb --test pack_join --test pack_read --test pack_write 2>&1']
out=[]
for f,name,a,b in [("format.rs","(no bug)","pub","pub")]+B:
    s=open(D+f).read(); n=s.count(a)
    if name!="(no bug)":
        if n!=1: print("NOT PLANTED",name,n,flush=True); continue
        open(D+f,'w').write(s.replace(a,b))
    try: t=''.join(subprocess.run(x,shell=True,capture_output=True,text=True).stdout for x in T)
    finally: open(D+f,'w').write(s)
    failed=sorted(set(re.findall(r'^test (\S+) .*?FAILED$',t,re.M))|set(re.findall(r'^    (\w+(?:::\w+)*)$',t,re.M)))
    v='does not compile' if 'could not compile' in t else 'caught' if failed else 'NOT CAUGHT'
    out.append(dict(file=f,bug=name,verdict=v,tests=failed)); print(out[-1],flush=True)
    if len(sys.argv)>1: json.dump(out,open(sys.argv[1],'w'),indent=1)
