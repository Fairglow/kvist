<!-- kvist-contract-version: 1 -->

# Sav Contract

## Boundary and ownership

- **Component ID:** `kvist.sav`
- **Contract IDs:** `sav.direct_transport/v1`, `sav.cli/v1`
- **Owner:** Sav model transport component
- **Consumers:** Skott, Maerg, and standalone CLI callers.

Sav owns provider connections, streaming model inference, prompt template resolution, process supervision, and provider concurrency queueing.

## Provided interfaces

### 1. Direct Model Transport (`sav.direct_transport/v1`)

See the [Sav Rust API](../target/doc/sav/index.html) for provider configuration,
streaming and supervised runtime types. Resolve an operator-selected profile
before using `DirectModelTransport` for model turns. If the embedding host
also executes tools, handle streamed observations separately from that host
authorization; a reported tool call does not authorize an effect.

- Streaming completions and tool call handling across llama-server, Ollama, and external API providers.
- Provider concurrency tracking (`max_concurrent_requests`) and FIFO queueing.

### 2. Standalone CLI (`sav.cli/v1`)

Finite human model and replay output uses Blad. Explicit JSON results, the
registry's JSON interface, and live answer or subprocess byte streams keep
their native representation. Diagnostics are separate from answer stdout.
- `sav setup`: Interactive provider configuration wizard writing to `$XDG_CONFIG_HOME/kvist/providers.toml`.
- `sav run`: Direct model invocation.

## Required interfaces

Sav connects directly to local or network model endpoints. Its human-output
adapter uses `blad.library/v1`; machine and transport framing do not.

## Data and schemas

- `providers.toml`: Schema version 1 provider and profile definitions.
- `ModelProfile`: Resolved model attributes, context bounds, and response reserve.

## Behavioral guarantees

1. **Provider decoupling:** Provider endpoints reside in `providers.toml`, never hard-coded in project files.
2. **Concurrency caps:** Excess concurrent requests queue gracefully with `queued (provider limit)` status.
3. **Secret protection:** API keys and credentials are never emitted to logs or transcripts.
4. **Local runtime isolation:** A local control endpoint does not use the caller's
   working directory or `TMPDIR`. Sav removes the endpoint on normal shutdown.
5. **External-agent enforcement is probe-confirmed, never attested:** An external-agent launch advertises a coarse assurance tier (`HostAcknowledged` or `Sandboxed`). The tier's required enforcement — whole-process mediation for `Sandboxed`, credential and network exclusion for every tier — is checked against a verified execution-backend capability probe (`Capabilities`). A missing or incomplete probe fails closed; host-supplied capability flags are not accepted as evidence. Launch evidence records the probe that established the exclusions.
6. **Role-parameterized execution:** The four core roles (`navigator`, `developer`, `architect`, `security-reviewer`) bind to registry profiles through `[roles.*]` bindings. Only the navigator has implicit execution defaults (Low effort, 512 response reserve) when the caller omits them; other roles require explicit effort and reserve.

## Errors and failure semantics

Connection failures, timeouts, and model errors emit structured diagnostics without terminating the host process.
When a serving-capacity refresh cannot fit the selected output reserve, the
runtime error identifies both token counts without replacing the current budget.

## Security and authority

Sav sanitizes all diagnostic logs and transcripts before persistence, redacting authorization tokens and bearer keys.

## Compatibility and verification

Verified through unit tests, live provider integration tests, and concurrency queueing fixtures.
