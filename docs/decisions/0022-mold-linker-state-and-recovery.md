# ADR 0022: Mold linker-state and recovery

## Status

Accepted host build guidance observed on 2026-12-14. This is not component
acceptance or independent compliance certification; it documents a host-level
build-toolchain observation and its recovery, not a Kvist source change.

## Context

This host's global `~/.cargo/config.toml` selects `clang` as the driver with
`-C link-arg=-fuse-ld=/usr/bin/mold`, and `rustc-wrapper = sccache` with
`target-dir = /opt/target` and `[profile.dev] split-debuginfo = "packed"`.
These are host configuration, not Kvist source: Kvist deliberately leaves the
project-local `.cargo/config.toml` untouched (ADR-0011), so host builds resolve
from the network as usual and only the sandbox build is required to be offline
through the mounted `/workspace/.cargo` config.

Galla (the sandbox runner) has no build-time linker involvement: its
"dynamic linker" references concern ELF soname resolution at runtime, not
compiling or linking. The build-time linker is entirely host-level.

Observed failure: certain large multi-rlib Rust test binaries (e.g.
`maerg/tests/task_commands.rs`, which pulls in skott, galla, roetter, blad and
many rlibs) fail to link under mold 3.0.0 with:

```
mold: error: undefined symbol: anon.<hash>.<n>.llvm.<hash>
```

The same binary links cleanly under the standard GNU `ld`
(`-C link-arg=-fuse-ld=/usr/bin/ld`), and the maerg library binary links and
tests fine under mold. A minimal single-file `rustc` link succeeds under mold.
So mold is not globally broken.

## Diagnosis

The failure is **stateful and transient**, not a mold defect. It occurs when
upstream cached rlibs (in `/opt/target/debug/deps`) carry anonymous LLVM symbol
hashes that diverge from the current rustc/mold state — a classic interaction
with `split-debuginfo = "packed"`: cached rlibs' anonymous symbol hashes no
longer match when rustc, mold, or the debuginfo packing state changes between
builds. `cargo clean -p kvist-maerg` followed by a fresh rebuild resolves it:
all 59 maerg test binaries then link under mold with zero mold errors, and the
full suite runs green.

It is not sccache: the failure reproduces with `RUSTC_WRAPPER=` (sccache
disabled), and sccache shows zero cache hits/misses (the wrapper is effectively
inactive on this host).

## Decision

- **Keep mold.** It is healthy, fast, and GNU-ld-compatible; the failure is a
  transient state, not a defect. Switching to the standard linker would trade
  mold's speed for GNU ld's slower links with no benefit, since the state
  resolves on rebuild.
- **Recover via clean rebuild.** When a large multi-rlib test binary fails to
  link under mold with undefined anonymous LLVM symbols, run
  `cargo clean -p <crate>` (or `cargo clean`) and rebuild. The fresh rlibs
  resolve the symbol state and mold links cleanly.
- **Do not change Kvist source or the project-local `.cargo/config.toml.**
  The linker selection is host configuration; Kvist leaves it untouched per
  ADR-0011. A repo-local override would shadow the global config and is not
  warranted for a transient state that resolves on rebuild.
- **Record the recovery, not a code fix.** This ADR documents the observation
  and recovery so it is durable guidance rather than tribal knowledge. No
  source change, no test change, no config change is made.

## Consequences

- A stale-rlib mold link failure is recognized as transient state, recovered by
  `cargo clean -p <crate>` + rebuild, not treated as a mold defect or a source
  regression.
- Mold remains the host linker; speed is preserved.
- The project-local `.cargo/config.toml` stays untouched (ADR-0011 invariant).
- Galla's runtime ELF soname resolution is unaffected (no build-time linker
  role).

Observed and verified: after `cargo clean -p kvist-maerg`, all 59 maerg test
binaries link under mold (0 mold errors); the maerg library tests pass (917
green) and the integration suites run green under mold. The same `task_commands`
binary links and runs fine under the standard GNU `ld` as a cross-check.
