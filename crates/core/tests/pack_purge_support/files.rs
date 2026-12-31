// The files of `packs/` in the tests of the purge of packs. A test file takes them in with `include!`.

fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

fn pack_folder(p: &Pair) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")
}

/// The names in `packs/`, sorted: files and folders.
fn pack_files(p: &Pair) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(pack_folder(p)).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    names.sort();
    names
}

/// `packs/` has the files that the commit names, and no other.
fn only_named_files(when: &str, p: &Pair) {
    let mut named: Vec<String> = testing::packs(p.packed()).into_iter().map(|n| n.2).collect();
    named.sort();
    assert_eq!(pack_files(p), named, "{when}: the files of packs/ and the packs of the commit");
}
