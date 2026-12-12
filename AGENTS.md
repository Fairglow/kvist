# Agent Environment Guide

This is the Kvist workspace. When executing tasks, be aware of these environment characteristics:

## Protected Kvist tasks

Use the dependency source paths in the initial instructions. In a brokered
task, list `/workspace/dependencies` with `list_files`, then inspect the
locally provisioned locked package with `read_file` or `search_files`. This
view is read-only. Do not consult online registries or guess a dependency API.
For Rust path dependencies, look under `/workspace/dependencies/cargo-local`.
Protected Rust tasks use `/workspace/dependencies/public-api` for generated
workspace and dependency Rustdoc HTML. Published signatures and item-level
usage live in Rustdoc; `CONTRACT.md` links the reference and explains consumer
workflows and guarantees. Document new and changed public items during
implementation, before independent contract tests. Public-contract authors
also use `CONTRACT_TEST_HARNESS.json` for executable and fixture wiring. They
cannot read source, and source links do not resolve in the API view.

## Rust Build Environment

- **Target directory**: `/workspace/target` when mounted by the shell image
- **Vendor directory**: `/rust/vendor` when mounted by the shell image; native
  Galla verification instead mounts approved Cargo data at
  `/workspace/cargo-registry` and `/workspace/cargo-git` when present.
- **Offline builds**: use `cargo build --offline --locked` or
  `cargo test --offline --locked` against the prepared sources.
- **Toolchain selection**: Use `rustup show active-toolchain` to discover the active toolchain
- **Toolchain locations**: The default toolchain is at `/rust/toolchain`. Additional toolchains are under `/rust/toolchains/` (note the singular vs. plural naming).

## Build Workflow

```bash
# Standard build
cargo build --release

# Run tests
cargo test

# The build artifacts will be in /workspace/target/release/
```

## Important Notes

- Builds in the protected task sandbox are offline; never fetch dependencies there.
- The target directory is persistent across sandbox sessions
- No network access is available in the sandbox
- `cargo` and `rustc` are wrapper scripts that inject offline/vendor flags automatically

## Toolchain Discovery

```bash
# Check active toolchain
rustup show active-toolchain

# List available toolchains
rustup toolchain list
```

## Environment Variables

The following environment variables may be relevant to agent tasks:

- `KVIST_CARGO_WORKDIR` — if set, the `cargo` wrapper changes to this directory first
- `KVIST_COMPONENT_BUILD_DIR` — used for component-build path remapping in the `rustc` wrapper

## Quick Environment Probe

```bash
echo "Rust: $(rustc --version 2>/dev/null)"
echo "Active toolchain: $(rustup show active-toolchain 2>/dev/null)"
echo "Vendor dir exists: $(test -d /rust/vendor && echo yes || echo no)"
echo "Target dir: $CARGO_TARGET_DIR"
```
