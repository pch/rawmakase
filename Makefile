PREFIX ?= $(HOME)/.local
# Package name for the license directory (Arch packages pass their pkgname).
PKGNAME ?= rawmakase
BIN := target/release/rawmakase
# The bundled extensions' programs: MCP's, which `rawmakase mcp` runs, and
# MIDI's, AI masks' and S3's, which the app starts. The app looks for its bundled
# programs beside its executable and, on Linux, in ../lib/rawmakase
# (crates/rawmakase-extensions/src/bundled.rs).
MCP_BIN := target/release/rawmakase-mcp
MIDI_BIN := target/release/rawmakase-midi
AI_MASKS_BIN := target/release/rawmakase-ai-masks
S3_BIN := target/release/rawmakase-s3-upload
ifeq ($(shell uname -s),Darwin)
PROGRAM_DIR = $(PREFIX)/bin
else
PROGRAM_DIR = $(PREFIX)/lib/rawmakase
endif

.PHONY: all build check check-embed check-examples check-python check-msrv check-tools install uninstall
all: build

build:
	cargo build --release --locked -p rawmakase -p rawmakase-mcp -p rawmakase-midi -p rawmakase-ai-masks -p rawmakase-s3-upload

# The minimum Rust version Cargo.toml declares, compiled as CI's MSRV job does.
MSRV := $(shell sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
# rustup selects that toolchain with `cargo +$(MSRV)`. Where rustup's proxy is
# unavailable, set MSRV_BIN to the toolchain's bin folder instead, for example
# MSRV_BIN=$HOME/.rustup/toolchains/1.98.1-aarch64-apple-darwin/bin; its cargo
# and rustc are then run by path, and must report Rust $(MSRV).
MSRV_BIN ?=
# The camera calibration tests need numpy and Pillow; they are installed into
# this virtual environment on the first run, as CI does.
CHECK_VENV ?= target/check-venv

# Every CI check (.github/workflows/ci.yml) that runs on this machine alone.
# Not covered here, and left to CI:
# - the tests on the other platforms (Linux x86_64 and aarch64, Windows,
#   macOS): this machine runs only its own platform's code;
# - the HEIC pixel tests that CI requires (RAWMAKASE_REQUIRE_HEIF, Arch's
#   libheif) and the exported-metadata tests that require exiftool: they skip
#   here when libheif or exiftool is missing;
# - the library checked for iOS (the macOS job), whose AI Denoise needs
#   Xcode's compilers;
# - the two reference apps with an interface, examples/electron and
#   examples/swift, which CI checks only on the pull requests that change
#   them or the library crate (electron-example.yml, swift-example.yml):
#   `make check-examples` checks their Rust side with examples/embed's, and
#   examples/swift's scripts/build.sh and scripts/test-simulator.sh run its
#   Swift tests in the iOS simulator, which need Xcode and a simulator
#   runtime;
# - the build without LibRaw or Little CMS installed (the "crates" job),
#   which only proves something on a machine without them;
# - the Arch package build and install, and the portable catalog SQL
#   prepared on Postgres, which need an Arch container and a Postgres server.
# cargo deny, desktop-file-validate and the library's public items
# (cargo-public-api, with the nightly scripts/public-api.py names) run when
# installed (check-tools).
# The tests read an empty data folder, not this machine's: installed camera
# profiles change what Develop resolves, and saved export settings would send
# Export with Previous somewhere real.
# rawmakase-mcp, rawmakase-midi, rawmakase-ai-masks and rawmakase-s3-upload are
# built before the app's tests: they run `rawmakase mcp`, which runs the program
# found beside it in target/debug, and the other programs found there.
# Preserve mise's data directory when tests override XDG_DATA_HOME so mise's
# Cargo/mbx wrapper still finds its toolchain and cache.
MISE_DATA_DIR_DEFAULT := $(or $(MISE_DATA_DIR),$(if $(XDG_DATA_HOME),$(XDG_DATA_HOME)/mise,$(HOME)/.local/share/mise))
TEST_DATA = $(CURDIR)/target/test-data
TEST_ENV = RAWMAKASE_DATA_DIR="$(TEST_DATA)" XDG_DATA_HOME="$(TEST_DATA)" MISE_DATA_DIR="$(MISE_DATA_DIR_DEFAULT)"
# The tests build every target but the examples, which only link the app again
# (clippy --all-targets checks them), and the doctests run after them, as in CI.
TEST_TARGETS = --lib --bins --tests

check: check-python check-tools check-msrv check-embed
	rm -rf -- "$(TEST_DATA)" && mkdir -p -- "$(TEST_DATA)"
	python3 scripts/deps.py check
	scripts/crate-closures.sh
	cargo fmt --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
	cargo clippy --locked --all-targets -p rawmakase --no-default-features -- -D warnings
	cargo build --locked -p rawmakase-mcp -p rawmakase-midi -p rawmakase-ai-masks -p rawmakase-s3-upload
	$(TEST_ENV) cargo test --locked $(TEST_TARGETS) -p rawmakase -p rawmakase-app -p rawmakase-cli -p rawmakase-decode -p rawmakase-denoise -p rawmakase-upscale -p rawmakase-dust -p rawmakase-export -p rawmakase-hdr-merge
	$(TEST_ENV) cargo test --locked --doc -p rawmakase -p rawmakase-app -p rawmakase-cli -p rawmakase-decode -p rawmakase-denoise -p rawmakase-upscale -p rawmakase-dust -p rawmakase-export -p rawmakase-hdr-merge
	$(TEST_ENV) cargo test --locked --lib --bins -p rawmakase --no-default-features
	cargo clippy --locked --all-targets -p rawmakase-cancel -p rawmakase-pack -p rawmakase-s3 -p rawmakase-core -p rawmakase-fs -p rawmakase-tiff -p rawmakase-raw -p rawmakase-model -p rawmakase-interop -p rawmakase-editing -p rawmakase-catalog -p rawmakase-engine -p rawmakase-protocol -p rawmakase-remote -p rawmakase-ctl -p rawmakase-mcp -p rawmakase-extension-protocol -p rawmakase-extension -p rawmakase-extensions -p rawmakase-filter-kernel -p rawmakase-filter-runtime -p cargo-rawmakase -p rawmakase-example -p rawmakase-midi -p rawmakase-s3-upload -- -D warnings
	$(TEST_ENV) cargo test --locked $(TEST_TARGETS) -p rawmakase-model --all-features
	$(TEST_ENV) cargo test --locked --doc -p rawmakase-model --all-features
	$(TEST_ENV) cargo test --locked $(TEST_TARGETS) -p rawmakase-cancel -p rawmakase-pack -p rawmakase-s3 -p rawmakase-core -p rawmakase-fs -p rawmakase-tiff -p rawmakase-raw -p rawmakase-interop -p rawmakase-editing -p rawmakase-catalog -p rawmakase-engine
	$(TEST_ENV) cargo test --locked --doc -p rawmakase-cancel -p rawmakase-pack -p rawmakase-s3 -p rawmakase-core -p rawmakase-fs -p rawmakase-tiff -p rawmakase-raw -p rawmakase-interop -p rawmakase-editing -p rawmakase-catalog -p rawmakase-engine
	cargo clippy --locked --all-targets -p rawmakase-core --no-default-features -- -D warnings
	$(TEST_ENV) cargo test --locked --lib --tests -p rawmakase-core --no-default-features
	for part in edit export ai-denoise ai-upscale; do cargo check --locked --all-targets -p rawmakase-core --no-default-features --features $$part || exit 1; done
	cargo clippy --locked --all-targets -p rawmakase-core --features ai-denoise,ai-upscale -- -D warnings
	$(TEST_ENV) cargo test --locked --lib --tests -p rawmakase-core --features ai-denoise,ai-upscale
	for gpu in gpu-metal gpu-vulkan gpu-dx12; do cargo check --locked --all-targets -p rawmakase-core --features $$gpu || exit 1; done
	cargo clippy --locked --all-targets -p rawmakase-core --features gpu-metal,gpu-vulkan,gpu-dx12 -- -D warnings
	$(TEST_ENV) cargo test --locked --lib --tests -p rawmakase-core --features gpu-metal,gpu-vulkan,gpu-dx12
	$(TEST_ENV) cargo test --locked $(TEST_TARGETS) -p rawmakase-protocol -p rawmakase-remote -p rawmakase-ctl -p rawmakase-mcp -p rawmakase-inference -p rawmakase-selection -p rawmakase-faces -p rawmakase-install -p rawmakase-ai-masks -p rawmakase-extension-protocol -p rawmakase-extension -p rawmakase-extensions -p rawmakase-filter-kernel -p rawmakase-filter-runtime -p cargo-rawmakase -p rawmakase-example -p rawmakase-midi -p rawmakase-s3-upload
	$(TEST_ENV) cargo test --locked --doc -p rawmakase-protocol -p rawmakase-remote -p rawmakase-ctl -p rawmakase-mcp -p rawmakase-inference -p rawmakase-selection -p rawmakase-faces -p rawmakase-install -p rawmakase-ai-masks -p rawmakase-extension-protocol -p rawmakase-extension -p rawmakase-extensions -p rawmakase-filter-kernel -p rawmakase-filter-runtime -p cargo-rawmakase -p rawmakase-example -p rawmakase-midi -p rawmakase-s3-upload
	RUSTDOCFLAGS="-D warnings -A rustdoc::private_intra_doc_links" cargo doc --workspace --all-features --no-deps --locked --document-private-items

# The reference apps on the library (examples/*/), each a workspace of its own
# with its own lock file: formatted, linted (with every feature too:
# examples/electron's Node addon, examples/swift's generator) and tested, the
# tests the desktop's binary is needed for included. `check` runs
# examples/embed's, as CI's "Reference apps" job does on every pull request;
# `check-examples` runs all of them, for a change to an app with an interface.
EXAMPLES = $(patsubst %/Cargo.toml,%,$(shell git ls-files 'examples/*/Cargo.toml'))
check-embed:
	$(MAKE) check-examples EXAMPLES=examples/embed
check-examples:
	cargo build --locked --no-default-features --bin rawmakase
	set -e; for example in $(EXAMPLES); do \
		(cd "$$example" && cargo fmt --check \
			&& cargo clippy --locked --all-targets -- -D warnings \
			&& cargo clippy --locked --all-targets --all-features -- -D warnings \
			&& cargo test --locked -- --include-ignored); \
	done

check-msrv:
	@test -n "$(MSRV)" || { echo "Cargo.toml declares no rust-version"; exit 1; }
ifeq ($(MSRV_BIN),)
	cargo +$(MSRV) check --locked --all-targets
	cargo +$(MSRV) check --locked -p rawmakase-app --all-targets
	cargo +$(MSRV) check --locked -p rawmakase --no-default-features --all-targets
	cargo +$(MSRV) check --locked -p rawmakase-cli --all-targets
else
	@"$(MSRV_BIN)/rustc" -V | grep -q '^rustc $(MSRV)[. ]' || { echo "$(MSRV_BIN)/rustc is not Rust $(MSRV)"; exit 1; }
	RUSTC="$(MSRV_BIN)/rustc" "$(MSRV_BIN)/cargo" check --locked --all-targets
	RUSTC="$(MSRV_BIN)/rustc" "$(MSRV_BIN)/cargo" check --locked -p rawmakase-app --all-targets
	RUSTC="$(MSRV_BIN)/rustc" "$(MSRV_BIN)/cargo" check --locked -p rawmakase --no-default-features --all-targets
	RUSTC="$(MSRV_BIN)/rustc" "$(MSRV_BIN)/cargo" check --locked -p rawmakase-cli --all-targets
endif

check-python: $(CHECK_VENV)/.installed
	$(CHECK_VENV)/bin/python -m unittest discover -s scripts/cameras
	$(CHECK_VENV)/bin/python -m unittest discover -s scripts/corpus
	$(CHECK_VENV)/bin/python -m unittest discover -s scripts/film-looks
	python3 scripts/test_ambient.py
	python3 scripts/test_deps.py

$(CHECK_VENV)/.installed:
	python3 -m venv $(CHECK_VENV)
	$(CHECK_VENV)/bin/pip install --quiet --disable-pip-version-check numpy pillow
	touch $@

check-tools:
	@if command -v cargo-deny >/dev/null; then cargo deny check; \
	else echo "cargo-deny is not installed: the license and advisory audit runs only in CI"; fi
	@if command -v desktop-file-validate >/dev/null; then desktop-file-validate packaging/applications/rawmakase.desktop; \
	else echo "desktop-file-validate is not installed: the desktop entry is validated only in CI"; fi
	@if command -v cargo-public-api >/dev/null; then python3 scripts/public-api.py; \
	elif rustup toolchain list 2>/dev/null | grep -q '^nightly-2026-11-02'; then \
		echo "cargo-public-api is not installed: checking rawmakase-app's public API only"; \
		python3 scripts/public-api.py --app-only; \
	else echo "cargo-public-api is not installed: public API checks run only in CI"; fi

# Install does not rebuild, so `make && sudo make install PREFIX=/usr` never compiles as root.
install:
	@test -x $(BIN) || { echo "Run 'make' first to build $(BIN)"; exit 1; }
	@test -x $(MCP_BIN) || { echo "Run 'make' first to build $(MCP_BIN)"; exit 1; }
	@test -x $(MIDI_BIN) || { echo "Run 'make' first to build $(MIDI_BIN)"; exit 1; }
	@test -x $(AI_MASKS_BIN) || { echo "Run 'make' first to build $(AI_MASKS_BIN)"; exit 1; }
	@test -x $(S3_BIN) || { echo "Run 'make' first to build $(S3_BIN)"; exit 1; }
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/rawmakase
	install -Dm755 $(MCP_BIN) $(DESTDIR)$(PROGRAM_DIR)/rawmakase-mcp
	install -Dm755 $(MIDI_BIN) $(DESTDIR)$(PROGRAM_DIR)/rawmakase-midi
	install -Dm755 $(AI_MASKS_BIN) $(DESTDIR)$(PROGRAM_DIR)/rawmakase-ai-masks
	install -Dm755 $(S3_BIN) $(DESTDIR)$(PROGRAM_DIR)/rawmakase-s3-upload
	install -Dm644 LICENSE $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/LICENSE
	install -Dm644 licenses/Adobe-DNG-SDK.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Adobe-DNG-SDK.txt
	install -Dm644 licenses/Compact-ICC-Profiles-CC0.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Compact-ICC-Profiles-CC0.txt
	install -Dm644 licenses/Hack-MIT-BitstreamVera.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Hack-MIT-BitstreamVera.txt
	install -Dm644 licenses/Lensfun-database-CC-BY-SA-3.0.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Lensfun-database-CC-BY-SA-3.0.txt
	install -Dm644 licenses/Lucide-ISC.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Lucide-ISC.txt
	install -Dm644 licenses/NotoEmoji-OFL.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/NotoEmoji-OFL.txt
	install -Dm644 licenses/Ubuntu-UFL.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Ubuntu-UFL.txt
	install -Dm644 licenses/emoji-icon-font-MIT.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/emoji-icon-font-MIT.txt
ifneq ($(shell uname -s),Darwin)
	install -Dm644 licenses/Inter-OFL.txt $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)/Inter-OFL.txt
	install -Dm644 packaging/applications/rawmakase.desktop $(DESTDIR)$(PREFIX)/share/applications/rawmakase.desktop
	install -Dm644 packaging/icons/rawmakase.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/rawmakase.svg
	@# Only under /usr: GNOME runs thumbnailers in a sandbox that sees /usr alone, so
	@# one installed with the program under $$HOME would fail and hide the system's.
	case "$(PREFIX)" in /usr|/usr/*) install -Dm644 packaging/linux/rawmakase.thumbnailer $(DESTDIR)$(PREFIX)/share/thumbnailers/rawmakase.thumbnailer;; esac
endif

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/rawmakase
	rm -f $(DESTDIR)$(PROGRAM_DIR)/rawmakase-mcp
	rm -f $(DESTDIR)$(PROGRAM_DIR)/rawmakase-midi
	rm -f $(DESTDIR)$(PROGRAM_DIR)/rawmakase-ai-masks
	rm -f $(DESTDIR)$(PROGRAM_DIR)/rawmakase-s3-upload
	-rmdir $(DESTDIR)$(PREFIX)/lib/rawmakase 2>/dev/null
	rm -f $(DESTDIR)$(PREFIX)/share/applications/rawmakase.desktop
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/rawmakase.svg
	rm -f $(DESTDIR)$(PREFIX)/share/thumbnailers/rawmakase.thumbnailer
	rm -rf $(DESTDIR)$(PREFIX)/share/licenses/$(PKGNAME)
