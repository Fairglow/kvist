<!-- kvist-design-version: 1 -->

# Sav Design

## Design overview

Sav realizes provider-neutral LLM transport, streaming response decoders, loop detection, and process supervision.

## Internal structure

- `src/direct_transport.rs`: HTTP/SSE streaming client for model APIs.
- `src/registry.rs` and `src/registry_toml.rs`: XDG `providers.toml` loader and resolver, including `[roles.*]` profile bindings.
- `src/supervisor.rs`: Subprocess supervision and timeout watchdog.
- `src/catalog.rs`: Model profiles and context bound calculations.
- `src/runtime/`: Host-neutral native conversation, bounded execution, and correlated controls. `context.rs` (context fitting), `driver.rs` (turn driver), `session.rs` (session lifecycle), `control.rs` (bounded controls), `contracts.rs` (backend classification and event redaction), `execution_backend.rs` (verified runner capability probe), `external_agent.rs` (external-agent tier admission against probe-confirmed enforcement), `roles.rs` (role-parameterized execution), and `retry.rs`.
- `src/acp.rs` and `src/acp_wire.rs`: Bounded ACP v1 session backend and framing.
- `src/observation/`: Versioned live journals, control sockets, and journal following.
- `src/trajectory.rs`: Recorded model-turn trajectory capture.

## Interactions and state

Sav manages per-provider request queues. When active requests reach `max_concurrent_requests`, subsequent requests queue in FIFO order.

## Algorithms and decisions

- **Output boundary:** The standalone CLI sends finite human answers through
  Blad's JSON/YAML or Markdown path, including Mermaid, and labels diagnostics
  as logs. The supervisor and model transport retain native frames and
  captured bytes for machine routes, immediate streaming, and embedding
  hosts; neither renders nor changes evidence.
- **Decoupled XDG Providers:** Providers are configured once in `$XDG_CONFIG_HOME/kvist/providers.toml` or `/etc/kvist/providers.toml` and shared across projects.
- **Sanitization:** Log appenders pass through regex sanitizers to scrub secrets.
- **Control sockets:** Bind under a fresh mode-0700 directory in the Linux
  host's `/tmp`, independent of `TMPDIR`. Retain the directory for the lifetime
  of the listener; remove it after the listener stops.

## Failure and recovery

Endpoint disconnections trigger bounded exponential backoff retries when configured; persistent failures return typed errors.
Capacity refresh distinguishes an out-of-range provider value from a valid
window that cannot fit the output reserve. Only a usable window replaces the
current context bounds.

## Security and resource design

Sav bounds allocated buffers to prevent memory exhaustion during long streaming sessions.

## Verification strategy

Mock server fixtures test SSE streaming, token counting, timeout supervision, and provider queueing.
