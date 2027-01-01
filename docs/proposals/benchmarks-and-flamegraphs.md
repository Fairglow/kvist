# Benchmarks and flamegraphs

**Status:** Proposal. Read-only benchmark access is implemented; writable
benchmark authoring and flamegraph support are proposed here.

Expose benchmark controls through the deterministic command path (`:bark`
and direct CLI) before adding a specialized Krona view. Krona can present
bounded retained summaries and comparisons in Blad without owning the
run. Profiling remains an explicit host operation, not a navigator tool;
SVG/HTML output stays a standalone artifact rather than a terminal
rendering requirement.

## Current state (implemented)

Top-level `benchmarks/<component>/` areas are available read-only:

- Broker: `/workspace/dependencies/benchmarks/` for the owning component,
  readable by developers, reviewers, and repair workers.
- Sandbox: `/workspace/benchmarks` (read-only) in authoring and
  verification, only when a real directory named after the component
  exists; sibling components' areas are never granted.
- Component `benches/` remains a normal source scope for review and for
  `cargo bench` targets declared in the component manifest.

## Writable benchmark authoring (proposed)

Benchmarks at the project root are outside the component-rooted writable
model (`src`, `tests`), so agents cannot author them yet. Options:

1. **Project-level writable grant** (`benchmarks/<component>/` only,
   read-write, purpose `authoring`), with the broker resolving writes
   against the project root instead of the component root. Requires a
   second destination root in `BrokerPolicy` and a project-root anchor in
   `authorize_write`/`normalize_destination`. Risk: a component task
   could write files outside its component; mitigate by pinning the
   grant to exactly one component directory and digest-checking edits
   like other authoring effects.
2. **Keep benchmarks component-local** (`<component>/benches/`) and treat
   `benchmarks/` as a read-only curated area only. Simpler; loses the
   top-level layout the user asked for.

Recommendation: option 1, gated behind a task kind or a `benchmarks`
write-scope flag, so ordinary implementation tasks stay component-bound.

## Flamegraphs (proposed, not implemented)

Flamegraphs are not a simple addition. Generating one needs a profiler
(`perf`, `dhat`, or Criterion's own sampling), a privileged or
cooperative collection step, and a renderer (SVG/HTML) that does not fit
Blad's terminal model. What Kvist *can* support cheaply:

- **Criterion/benchtime evidence**: run `cargo bench` offline in the
  sandbox (network denied, native cache read-only), retain the
  Criterion JSON/markdown summaries as attempt evidence, and surface
  regressions against a recorded baseline. This is a verification
  stage, not a new renderer.
- **perf-based flamegraph (host-only)**: a host operator step
  (`kvist bench --flamegraph`) that collects `perf record` outside the
  sandbox, renders SVG with `inferno`/`flamegraph.pl`, and stores it
  under `.kvist/flamegraphs/`. Never inside Galla (perf needs
  `perf_event` access the sandbox must not have).

Recommendation: implement the Criterion evidence stage first; treat
perf flamegraphs as an explicit host operator command, not an agent
capability. Do not attempt in-sandbox profiling.

## Impact and considerations

- Benchmark runs are long and CPU-heavy: they need their own timeout
  and parallelism policy, separate from the test stage.
- Benchmarks must never gate task completion on timing noise; use
  relative thresholds against a recorded baseline, and treat first-run
  results as baseline-establishing.
- `benchmarks/` is shared project state: writes (when enabled) must be
  digest-pinned and component-scoped, never a project-root grant.
