#[path = "common/backends.rs"]
mod backends;

#[test]
fn llvm_matches_c_release() {
    if !cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) || !backends::zig_installed() {
        eprintln!("SKIPPED: needs an x64 or arm64 host + zig");
        return;
    }
    let build = |backend| ["run", "--release", "--backend", backend];
    backends::assert_same_output(&build("c"), &build("llvm"));
}
