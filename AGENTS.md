# Agent Environment Guide

This guide is for you, the agent running inside the Galla sandbox. It tells you
what exists, where it is, and how to achieve things the right way.

## Protected Kvist tasks

Use the dependency source paths in the initial instructions. In a brokered
task, list `/workspace/dependencies` with `list_files`, then inspect the
locally provisioned locked package with `read_file` or `search_files`. This
view is read-only and matches the exact locked versions the project pins;
consult it as the source of truth for dependency APIs.
For Rust path dependencies, look under `/workspace/dependencies/cargo-local`.
Protected Rust tasks use `/workspace/dependencies/public-api` for generated
workspace and dependency Rustdoc HTML. Published signatures and item-level
usage live in Rustdoc; `CONTRACT.md` links the reference and explains consumer
workflows and guarantees. Document new and changed public items during
implementation, before independent contract tests. Public-contract authors
also use `CONTRACT_TEST_HARNESS.json` for executable and fixture wiring.

## Toolchain Guarantee (verified before any task runs, matched to the project)

Before any task is dispatched, Kvist runs a toolchain preflight that verifies
the tools this project needs, based on its detected language and lock files:

- **Always guaranteed on `PATH`** (every project): `git`, `head`, `tr`, and
  the fixture helpers (`awk`, `basename`, `bash`, `cat`, `cmp`, `cp`, `cut`,
  `date`, `dirname`, `env`, `find`, `grep`, `gzip`, `id`, `ln`, `mkdir`,
  `mktemp`, `mv`, `readlink`, `realpath`, `rm`, `sed`, `sh`, `sha256sum`,
  `sleep`, and friends) when present on the host.
- **Rust project** (`Cargo.lock` present): `rustup`, `rustc`, `rustdoc`,
  `rustfmt`, `cargo-clippy`, `clippy-driver`, and the linker (`cc`, `ar`,
  `as`) are guaranteed on `PATH`.
- **Go project** (`go.sum` present): `go` and `gofmt` are guaranteed on `PATH`.
- **Python project** (`uv.lock` / `requirements.lock.txt`): `python3` is
  guaranteed on `PATH`.
- **JavaScript/TypeScript project** (`package-lock.json` / `yarn.lock` /
  `pnpm-lock.yaml`): `node` is guaranteed on `PATH`.
- **C/C++ project** (`conanfile` / `vcpkg.json`): a C compiler is guaranteed —
  `gcc` or `clang` (LLVM), at least one.

`PATH` is pinned to `/workspace/bin`, where these links are staged. Invoke
tools directly by name (`cargo`, `rustc`, `rustup`, `go`, `gofmt`, `gcc`,
`clang`, `python3`, `node`); `PATH` is the guarantee, so you always find them
where you invoke them.

The toolchain root for Rust is `/workspace/toolchain` (read-only, immutable;
the whole toolchain set lives beneath it, resolved at its fixed destination).
On the host side, the same topology is provisioned from the project workspace
(`/opt/proj/kvist`), so both views reference the same immutable material.

The `/rust/*` layout belongs to Skott workspace authoring and maerg Rust
authoring; task verification uses the closed Cargo topology under
`/workspace` documented above.

## Rust Build Environment

- **Offline builds**: use `cargo build --offline --locked` or
  `cargo test --offline --locked` against the prepared sources. The vendored
  registry is the offline source; builds resolve dependencies from it against
  the exact locked versions.
- **Target directory**: the attempt-owned private scratch (`.kvist` by default);
  only the attempt-owned directory is cleaned up.

## Responsibilities and rationale

- Your responsibility is to satisfy `REQUIREMENTS.md` and `CONTRACT.md` using
  the approved `DESIGN.md`, with durable evidence under `.kvist/`.
- Builds resolve dependencies from the vendored locked registry so every build
  is reproducible against the exact pinned versions; that is why the offline
  sources are the source of truth.
- Evidence is retained and inspectable so verification and recovery can
  reconcile state deterministically.

## Quick Environment Probe

```bash
echo "Rust: $(rustc --version)"
echo "PATH tools: $(command -v rustup cargo rustc rustfmt)"
echo "Toolchain root: /workspace/toolchain"
```

## Running Outside the Sandbox

When you run unconfined on the host (not inside the Galla sandbox), `/workspace`
does not exist as a literal directory; for this project it is the sandbox's view
of the same tree you see at `/opt/proj/kvist`. To inspect what things look like
inside the sandbox, call `galla` with a command-line, e.g.
`galla -- ls /opt/proj/kvist/bin` or `galla -- cargo test --offline --locked`.
Never infer sandbox layout from host paths alone: inside the sandbox, `PATH` is
pinned to `/opt/proj/kvist/bin` and the toolchain root to `/opt/proj/kvist/toolchain`.
The host side provisions that same immutable material from the project
workspace, so both views reference the same toolchain and vendored sources.

## Toolchain Selection (why a build may still fail)

A pinned `rust-toolchain.toml` (or `rust-toolchain`) at the project root is the
single source of truth for the compiler a build uses (ADR-0012). When no pin
exists, the host rustup default is the selection. If neither exists, Rust
verification fails closed with `cannot resolve the rustup default: ...`; that is
a host prerequisite, not a code defect. Fix it outside the sandbox by setting a
rustup default or pinning a channel, then run `kvist toolchain .` to provision
and record it. A fixture project that needs Rust verification should carry its
own pin, so it runs wherever an installed toolchain resolves instead of
depending on the ambient default.
