# Contributing to RAWmakase

Thanks for helping. This page is the way in: how to build, where things are, what
a change must keep and how to send it. Coding agents follow [AGENTS.md](AGENTS.md),
which holds the same rules in more detail; people can read it too.

## Build and run

You need current stable Rust (the minimum is in `Cargo.toml`'s `rust-version`) and a C
compiler; no RAW or color-management library is needed. On macOS use a native
rustup toolchain (`aarch64-apple-darwin` on Apple Silicon). See the README's
[From source](README.md#from-source-linux-and-macos) for each system.

```sh
cargo run --release            # the desktop app
cargo run --release -- --help  # the command line
```

## Find your way

- [docs/README.md](docs/README.md): every page, and whether it describes the code
  today (Current), records a past measurement (Record) or proposes work (Plan).
- [Code map](docs/code-map.md): where each thing lives and where a change starts.
- [Architecture](docs/architecture.md): the crates, which may depend on which, the
  threads and jobs, and the lifecycle and compatibility contracts.
- [Glossary](docs/glossary.md): recipe, raw defaults, stand-in, generation and the
  other words the code uses.
- [Adding an adjustment](docs/howto/add-adjustment.md): a new develop setting from
  the model to its tests.

## What a change must keep

- **Saved edits keep working.** Catalogs, presets, sidecars and `session.json` are
  read by this release and by older ones. Unknown fields survive; saved slider
  values keep their meaning; Lightroom settings mean what they mean in Lightroom.
- **Domain code stays free of the UI.** Parsing, persistence and rendering never
  import the desktop app; the crate edges are checked by `scripts/deps.py`.
- **Background work always finishes.** Failure, panic, cancellation and
  disconnection clear busy state; a result for a photo that changed is dropped.
- **Behaviour changes and refactors are separate pull requests.** A bug fix starts
  with a test that fails without it.
- **Rendering references are evidence.** Don't re-bless snapshots or Camera Raw
  baselines to make a change pass; when output changes on purpose, say why.

## Tests and checks

```sh
make check   # dependency checks, formatting, clippy, tests, docs and the MSRV build
```

`make check` runs the dependency and crate checks, `cargo fmt --check`, clippy with
warnings denied, the crates' tests, `cargo doc` with warnings denied, the
Python calibration tests and the MSRV build; the [Makefile](Makefile) lists them. CI
(`.github/workflows/ci.yml`) also runs what one computer cannot: the Windows, Arch
and Ubuntu lanes, among others. Run one crate's tests with
`cargo test --locked -p rawmakase-model` and so on.

Tests that need private files (your own RAWs, profiles, Lightroom catalogs) or a
GPU are ignored by default; the README's [Development](README.md#development)
section lists them and how to run them. Rendering changes are checked against Camera
Raw on the color corpus: read [tests/corpus/README.md](tests/corpus/README.md)
first.

## Sending a change

- If you mean to send a fix yourself, open the pull request directly, without
  filing an issue first, and describe the problem in it. A new issue is often
  picked up and fixed straight away, so a pull request that follows it can
  duplicate work already done.
- For a large change whose approach is still open, open a draft pull request, not
  an issue full of questions. Use the docs and the code to make the design calls
  yourself, and explain them in the description; we'll discuss the approach on the
  pull request. If something truly needs a maintainer's answer, ask everything at
  once rather than over several rounds.
- One concern per pull request. Say what changed, why, and how you checked it,
  including what you could not check (no GPU, no private corpus).
- For UI or visual changes, attach screenshots to the pull request instead of
  committing image files to the repository. With push access, upload them from
  the command line using `gh pr create --attach`, `gh pr edit --attach`, or
  `gh pr comment --attach` (see
  [attaching files with GitHub CLI](https://docs.github.com/en/github-cli/github-cli/attaching-files-with-github-cli));
  otherwise paste or drag them into the pull request description or a comment on
  GitHub.
- Have the change reviewed before you open the pull request. Run at least one
  adversarial review round on it, by another person or by a coding agent,
  preferably from a different model provider than the one that wrote it. Follow
  the [code review rules in AGENTS.md](AGENTS.md#code-review). Fix what the review
  finds, and say in the pull request how the change was reviewed. A problem caught
  before the pull request costs everyone less than one caught after it.
- Commit only the files you changed. Never commit RAW files, Adobe profiles,
  Lightroom catalogs, private photos, pull request screenshots or paths from your
  own machine.
- Update the docs a change makes wrong in the same pull request: the code map when
  a module moves, the architecture guide when ownership or a dependency changes.
- We can't promise to merge every pull request, even a good one. A change may not
  fit where the project is going, may overlap work already under way, or may cost
  more to maintain than it adds. If we decline one, we'll say why.

## Licence

RAWmakase is MIT licensed ([LICENSE](LICENSE)); contributions are accepted under the
same licence. Third-party code, data and models keep their own licences, recorded in
[dependencies](docs/dependencies.md); adding one means recording its terms there.
