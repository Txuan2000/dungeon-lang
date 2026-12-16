.PHONY: build test lint fmt clean distclean

build:
	cargo build -p dng

test:
	cargo test --workspace
	bash tests/run_all.sh

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

fmt:
	cargo fmt --all

CRATES := dng dng-ast dng-cbind dng-cgen dng-clif dng-fmt dng-front dng-ir dng-jsgen dng-link dng-llvm dng-opt dng-parse

# Workspace crates and the git-ignored test/fuzz outputs only: the compiled dependencies in target/ stay, so the next
# build is incremental (a few crates, not cranelift/sha2/...). Keep CRATES equal to `cargo metadata --no-deps`.
clean:
	cargo clean $(addprefix -p ,$(CRATES))
	rm -rf build tests/run/build fuzz/target fuzz/artifacts

# everything, including compiled dependencies (full rebuild afterwards); never touches ~/.dng (zig, caches)
distclean: clean
	cargo clean
