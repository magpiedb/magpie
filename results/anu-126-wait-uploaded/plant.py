"""The planted bugs of ANU-126 (H5): each replaces lines of crates/s3/src/writer.rs with a wrong version.

Run again (from the repo root; restore the file after each run with your editor or a saved copy, never with git checkout of other work):
    cp crates/s3/src/writer.rs /tmp/writer.rs.good
    python3 results/anu-126-wait-uploaded/plant.py <name> crates/s3/src/writer.rs
    MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3 -- wait
    cargo test --release -p magpie-s3 --lib -- writer::tests
    cp /tmp/writer.rs.good crates/s3/src/writer.rs
"""
import sys
name, path = sys.argv[1], sys.argv[2]
s = open(path).read()
P = {
 "wal-seq": [("""        let point = s.handed;
        loop {
            if s.in_bucket.point >= point {""", """        let point = self.local_wal_seq.load(Relaxed).max(self.wal_seq.load(Relaxed));
        loop {
            if s.in_bucket.wal_seq >= point {""")],
 "at-hand-over": [("""        s.handed += 1;
        s.handed""", """        s.handed += 1;
        s.in_bucket.point = s.handed;
        s.handed""")],
 "send-is-upload": [("""            match self.bucket.put_manifest(&m) {""", """            self.status.points.in_bucket(InBucket { manifest: m.n, wal_seq: m.wal_seq, point });
            match self.bucket.put_manifest(&m) {""")],
 "earlier-counts-for-this": [("""            self.done(stored, its_point);""", """            let _ = its_point;
            self.done(stored, point);""")],
 "exact-point": [("""            if s.in_bucket.point >= point {""", """            if s.in_bucket.point == point {""")],
 "newest-manifest": [("""            if s.in_bucket.point >= point {""", """            if s.in_bucket.manifest > 0 {""")],
 "no-fenced-check": [("""            if let Some(why) = self.fenced() {
                return Err(NotInBucket::Fenced(why));
            }
            if s.ended {""", """            if s.ended {""")],
 "no-end-wake": [("""        self.0.points.wake(true);""", """        let _ = &self.0;""")],
}
for old, new in P[name]:
    assert s.count(old) == 1, (name, old)
    s = s.replace(old, new)
open(path, "w").write(s)
