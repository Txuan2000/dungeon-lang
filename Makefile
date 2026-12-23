.PHONY: build test lint fmt verify verify-quick clean distclean clean-wsl distclean-wsl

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

# every check on this machine (Linux runs on GitHub CI; scripts/verify_all.sh --linux adds WSL), then the list of what is still unchecked (exit 0 only when it is empty)
verify:
	bash scripts/verify_all.sh

verify-quick:
	bash scripts/verify_all.sh --quick

CRATES := dng dng-ast dng-cbind dng-cgen dng-clif dng-fmt dng-front dng-ir dng-jsgen dng-link dng-llvm dng-opt dng-parse

# Workspace crates and the git-ignored test/fuzz outputs only: the compiled dependencies in target/ stay, so the next
# build is incremental (a few crates, not cranelift/sha2/...). Keep CRATES equal to `cargo metadata --no-deps`.
clean:
	cargo clean $(addprefix -p ,$(CRATES))
	rm -rf build tests/run/build fuzz/target fuzz/artifacts
	@if command -v wsl >/dev/null 2>&1; then $(MAKE) --no-print-directory clean-wsl; fi

# WSL side (the Ubuntu distro used for Linux checks; its cargo target dir is ~/dngt, see CARGO_TARGET_DIR): the same
# incremental clean of the workspace crates (dependencies stay compiled).
WSL_DISTRO ?= Ubuntu-24.04
clean-wsl:
	-wsl -d $(WSL_DISTRO) --cd "$$(pwd -W)" -- bash -c '. "$$HOME/.cargo/env"; if [ -d "$$HOME/dngt" ]; then CARGO_TARGET_DIR=$$HOME/dngt cargo clean $(addprefix -p ,$(CRATES)); fi'

# everything, including compiled dependencies (full rebuild afterwards), in Windows and WSL; never touches ~/.dng (zig, caches)
distclean: clean
	cargo clean
	@if command -v wsl >/dev/null 2>&1; then $(MAKE) --no-print-directory distclean-wsl; fi

distclean-wsl:
	-wsl -d $(WSL_DISTRO) -- bash -c 'rm -rf "$$HOME/dngt"'
