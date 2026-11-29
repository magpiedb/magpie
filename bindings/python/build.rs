// macOS: a Python module leaves the Python symbols to the interpreter that loads it (`-undefined dynamic_lookup`).
// maturin adds this itself; with it here, a plain `cargo build --workspace` links too.
fn main() {
    pyo3_build_config::add_extension_module_link_args();
}
