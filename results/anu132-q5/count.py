"""Counts of the lists on real stores (F-Q5-1): makes a scratch copy of crates/core with counters in copies of Tantivy's
crates, and builds its tests. Nothing in the repository or in the Cargo registry is changed.

    python3 results/anu132-q5/count.py <new scratch folder>     (then the commands that it prints)
"""
import re
import shutil
import sys
from pathlib import Path

out = Path(sys.argv[1]).resolve()
out.mkdir(parents=True, exist_ok=False)
root = Path(__file__).resolve().parents[2]
manifest = re.sub(r"members = .*", 'members = ["crates/core"]', (root / "Cargo.toml").read_text()) + "\n[patch.crates-io]\n"
for pkg, version in [("tantivy", "0.27.0"), ("tantivy-sstable", "0.27.0"), ("tantivy-common", "0.27.0"), ("tantivy-columnar", "0.27.0"), ("tantivy-fst", "0.5.0")]:
    (src,) = (Path.home() / ".cargo/registry/src").glob(f"*/{pkg}-{version}")
    shutil.copytree(src, out / pkg)
    manifest += f'{pkg} = {{ path = "{pkg}" }}\n'
(out / "Cargo.toml").write_text(manifest)
shutil.copy(root / "Cargo.lock", out)
(out / "crates/core").mkdir(parents=True)
for f in ["Cargo.toml", "build.rs", "README.md"]:
    shutil.copy(root / "crates/core" / f, out / "crates/core")
shutil.copytree(root / "crates/core/src", out / "crates/core/src")
shutil.copy(Path(__file__).parent / "count.rs", out / "crates/core/src/query/count.rs")


def edit(path, old, new, times=1):
    p = out / path
    s = p.read_text()
    assert s.count(old) == times, (path, old, s.count(old))
    p.write_text(s.replace(old, new))


def add(path, text):
    with (out / path).open("a") as f:
        f.write("\n" + text + "\n")


METER = """#[allow(missing_docs)]
pub mod meter {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(false);
    pub static N: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
    pub static PAGES: std::sync::Mutex<std::collections::BTreeSet<usize>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    pub fn inc(i: usize, n: usize) {
        if ON.load(Relaxed) {
            N[i].fetch_add(n as u64, Relaxed);
        }
    }
    /// The 4 KiB pages of these bytes of a file in memory.
    pub fn bytes(b: &[u8]) {
        if ON.load(Relaxed) && !b.is_empty() {
            let at = b.as_ptr() as usize;
            PAGES.lock().unwrap().extend(at / 4096..=(at + b.len() - 1) / 4096);
        }
    }
}"""
add("tantivy-common/src/lib.rs", METER)
add("tantivy/src/lib.rs", "#[allow(missing_docs)]\npub use common::meter;")
sst = "tantivy-sstable/src/"
edit(sst + "block_reader.rs", "            if compress == 1 {\n", "            common::meter::inc(0, 1);\n            common::meter::bytes(&self.reader[..block_len]);\n            if compress == 1 {\n                common::meter::inc(1, 1);\n")
edit(sst + "dictionary.rs", "pub fn ord_to_term(&self, ord: TermOrdinal, bytes: &mut Vec<u8>) -> io::Result<bool> {\n", "pub fn ord_to_term(&self, ord: TermOrdinal, bytes: &mut Vec<u8>) -> io::Result<bool> {\n        common::meter::inc(3, 1);\n")
edit(sst + "dictionary.rs", "for _ in first_ordinal..=ord {\n", "for _ in first_ordinal..=ord {\n            common::meter::inc(2, 1);\n")
edit("tantivy-columnar/src/columnar/reader/mod.rs", "    pub fn read_columns(&self, column_name: &str) -> io::Result<Vec<DynamicColumnHandle>> {\n", "    pub fn read_columns(&self, column_name: &str) -> io::Result<Vec<DynamicColumnHandle>> {\n        common::meter::inc(4, 1);\n")
edit("tantivy/src/index/inverted_index_reader.rs", "pub fn get_term_info(&self, term: &Term) -> io::Result<Option<TermInfo>> {\n", "pub fn get_term_info(&self, term: &Term) -> io::Result<Option<TermInfo>> {\n        common::meter::inc(5, 1);\n")
edit("tantivy-fst/src/raw/mod.rs", "    pub fn node(&self, addr: CompiledAddr) -> Node {\n", "    pub fn node(&self, addr: CompiledAddr) -> Node {\n        self.meta.node(addr, self.data.deref())\n    }\n    /// The bytes of the whole FST.\n    pub fn all_bytes(&self) -> &[u8] {\n        self.data.deref()\n    }\n    #[allow(missing_docs, dead_code)]\n    fn node_as_before(&self, addr: CompiledAddr) -> Node {\n")
# The nodes of a term dictionary: at most 8 bytes before the address are read for the small ones (a node is written
# backwards, its address is its last byte).
edit("tantivy/src/termdict/fst_termdict/termdict.rs", "        bytes.clear();\n        let fst = self.fst_index.as_fst();\n", "        bytes.clear();\n        common::meter::inc(6, 1);\n        let fst = self.fst_index.as_fst();\n")
edit("tantivy/src/termdict/fst_termdict/termdict.rs", "                node = fst.node(new_node_addr);\n", "                node = fst.node(new_node_addr);\n                common::meter::bytes(&fst.all_bytes()[new_node_addr.saturating_sub(8)..=new_node_addr]);\n", (out / "tantivy/src/termdict/fst_termdict/termdict.rs").read_text().count("                node = fst.node(new_node_addr);\n"))
q = "crates/core/src/query"
edit(q + ".rs", "#[cfg(test)]\nmod list_tests;\n", "#[cfg(test)]\nmod count;\n")
for f in [q + ".rs", q + "/list_reference.rs"]:
    edit(f, "                self.executor.map(f, part.iter())\n", "                tantivy::meter::inc(7, part.len());\n                self.executor.map(f, part.iter())\n")
print(f"""cd {out}
cargo test --release --lib --no-run
STORE=<store folder> TRUTH=<data>/truth.json NAME=small PIECES=0 cargo test --release --lib count_on_a_store -- --nocapture
cargo test --release --lib bound_of_a_short_list -- --nocapture""")
