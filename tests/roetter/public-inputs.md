# Roetter public contract test inputs

## XDG cache routing (`test_roetter_xdg_cache_root_resolution`)

The public Rust inputs are:

```rust
pub struct StateScope {
    pub cache: PathBuf,
    pub state: PathBuf,
}

roetter::state_root(project: Option<&Path>) -> roetter::Result<StateScope>
roetter::cache_receipt(project: Option<&Path>) -> roetter::Result<PathBuf>
roetter::cache_operation_lock(project: Option<&Path>) -> roetter::Result<PathBuf>
roetter::rust::cache::home() -> roetter::Result<PathBuf>
```

Set separate absolute temporary `XDG_CACHE_HOME`, `XDG_STATE_HOME`, `HOME`,
and `CARGO_HOME` on a child process, not in the shared test process. The path
selectors read the environment at call time. The existing test executable
can be its own child: invoke it with `--exact test_roetter_xdg_cache_root_resolution`
and a fixture-only environment marker to select the child assertions and
prevent recursion. Fail the parent test if the child fails.

Pass `Some(&absolute_project_dir)` to get both `StateScope` fields below the
project's `.kvist` directory. With `None`, `cache` is `$XDG_CACHE_HOME/kvist`
and `state` is `$XDG_STATE_HOME/kvist`. `cache_receipt` appends
`cargo-cache.json` to the selected cache root; `cache_operation_lock`
appends `cargo-cache-operation.lock` to the selected state root. `home()`
returns the existing explicitly selected `CARGO_HOME` in either case.
Verify path selection does not create the resolved state directories.
