# Sandboxed ACP Agents with Galla, Bubblewrap, and Rust (Feasibility Review)

**Status:** Deferred feasibility review (2026-12-01, against Kvist `935ae40`).

This review applies to standalone Skott and any separately owned external
agent tab in Krona. It does not qualify the native navigator or justify
forwarding Krona's private Maerg tools or operator confirmation channel
through ACP. Qualification must not depend on an interactive workspace.
Companion technical evidence to [Sandboxed External Agents](sandboxed-external-agents.md)
and [ADR 0021](../decisions/0021-provider-owned-inference-and-effect-scope.md).
This document neither approves a new provider connector nor weakens Galla
confinement.

---

## Summary Finding

Keep the separation of model access from workspace execution, and keep the
**effect-capable Copilot process inside Galla**. An ACP client or MCP tool
server can delegate an edit to Galla; neither can require that *every* edit
be delegated. Running a signed-in `copilot --acp` on the host and putting
only its nominated tools in Galla is not a suitable default.

Sandboxed effects already work. The unresolved part of running `gpt-6.2-sol`
this way is narrower: can a provider-owned service use the existing Copilot
sign-in to return **model output, including tool calls as data**, without
starting a host agent loop? No qualified subscription connector ships today.
This is a proposal for Skott workspace runs, not a change to protected Maerg
tasks or to [ADR 0021](../decisions/0021-provider-owned-inference-and-effect-scope.md).

## What Happened When We Advertised the Callbacks

Two disposable Rust probes exercised the installed Linux Copilot ELF
(`1.0.117`, SHA-256 `4f93eefa76204698601ed4d695cd2c679dc9b52f2c14baa0938cc8f1b4ffa280`).
The client, agent and synthetic model peer were all **inside Galla**, with a
private home, sandbox-local loopback, no account, and no outside network.
No live model or repository contents were used.

- **ACP edit: the notification was not a callback.** We negotiated ACP v1 with
  `fs.readTextFile`, `fs.writeTextFile` and `terminal` enabled, `mcpServers: []`,
  and `--allow-tool=write`. A synthetic completion requested one `apply_patch`
  to create `marker.txt`. The client performed no file or terminal operations.
  It received a tool notification, **zero reverse `fs/*` or `terminal/*`
  requests**, and `end_turn` — while `marker.txt` was written directly by the
  Copilot process inside the sandbox.
- **MCP tool: additive, not exclusive.** Passing a stdio MCP server gave the
  agent an additional callable tool without revoking its built-in file tools or
  subprocesses.

## Architectural Boundary to Preserve

```text
Confined agent inside Galla (no network, no host creds, bounded mounts)
    <-> granted anonymous Unix descriptor
    <-> Skott's Rust broker (host)
    <-> provider's private Unix socket (connector needed)
    <-> Copilot service (provider owns sign-in and HTTPS)
```

In the default scope, Copilot's built-in file operations, commands and
descendants are confined **whether or not they emit an ACP event**. Sav
advertises no client filesystem or terminal, supplies no MCP servers, and
denies permission callbacks. Skott still displays reported tool activity,
reasoning and usage; absent metrics remain unknown. `--allow-host-execution`
instead selects direct, unconfined execution of the **same** provider and
model. It is never inferred from a missing provider or sandbox. A separate
local-model profile can use the relay too; it is not a substitute for GPT.

The [Galla session contract](../../galla/CONTRACT.md#provided-interfaces)
already provides the runner, workspace grants, descriptor separation and
teardown. Its loopback belongs to its private network namespace. The Unix
descriptor carries a bounded inference protocol, not arbitrary HTTP, a shell,
or an outbound network socket. The [Skott broker](../../skott/CONTRACT.md#hosted-provider-relay)
accepts only the selected model and `POST /v1/chat/completions`. The provider
socket (`$XDG_RUNTIME_DIR/skott-copilot.sock` for Copilot) is **not** mounted
in Galla. A private socket and same-UID peer identify an OS
user, not a Copilot account or a guarantee of inference-only behavior.

The Rust relay starts on demand. No editor, JavaScript, separate relay
installation, or password-manager integration is needed. The provider alone
handles its [existing sign-in and refresh](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/authenticate-copilot-cli);
do not read a token, export one to Galla, or share a home directory or keyring
socket. Network isolation is unconditional, but it does not make model input
confidential from its intended recipient: file contents and tool results
included in a hosted prompt leave the machine and may incur charges.

## Where the Original Two-Zone Design Falls Short

- **A working directory is not a sandbox.** A read-only or empty `cwd` does
  not revoke the host process's filesystem, subprocess, credential or network
  access. `/workspace` in `session/new` does not map a host path into Galla.
  Copilot's [own sandbox documentation](https://docs.github.com/en/copilot/concepts/about-cloud-and-local-sandboxes)
  explicitly distinguishes sandboxed commands from built-in file tools that
  run in the CLI process.
- **Callbacks and permissions are cooperative.** [ACP v1 initialization](https://agentclientprotocol.com/protocol/v1/initialization.md)
  advertises methods the client will serve; it does not transfer exclusive
  ownership of tools. [Copilot's tool filters](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server)
  control the tools offered to a session, not the process's OS authority.
- **MCP adds tools; it does not replace the agent.** In [ACP v1 session setup](https://agentclientprotocol.com/protocol/v1/session-setup.md#mcp-servers),
  a stdio server is a command the **agent launches**. Handing a host agent a
  server declaration does not put the server in Galla.
- **Use Galla, not a second Bubblewrap launcher.** Clearing `FD_CLOEXEC` in a
  multithreaded parent can leak a descriptor to an unrelated child. Keep
  descriptor grants child-specific, enforce paths in the owning scope, use
  Galla's resource limits and run-scoped teardown, and refuse unsupported hosts.
  Do not repurpose the inference descriptor as a generic effect RPC channel.

## Next Step: Qualify One Provider Interface

Focus on the **host side of the existing relay**. Ask the provider for a
supported headless interface that accepts messages, tool definitions and an
exact model and returns text or *unexecuted* tool calls under its own sign-in.

| Candidate | Assessment |
| :--- | :--- |
| Provider-owned inference API or service | Best fit. Adapt its documented model I/O to the existing private socket in Rust. Establish exact-model selection, account reuse and the absence of tool execution **before** promising support. |
| [Official Copilot Rust SDK v2.0.5](https://github.com/microsoft/copilot-sdk/blob/v2.0.5/rust/README.md) | Normal unit of work is an agent session; its request handler intercepts outgoing runtime HTTP/WebSocket requests rather than providing an authenticated completion server. |
| MCP sampling via Copilot | Not a documented standalone inference API; tested client lacked `sampling.tools`, and [MCP deprecated sampling in its 2026-07-28 revision](https://modelcontextprotocol.io/specification/2026-07-28/client/sampling). |
| [`copilot-api-proxy` 0.1.17](https://docs.rs/crate/copilot-api-proxy/0.1.17) | Uses a separate device login, token cache and loopback TCP listener; unqualified for Copilot sign-in reuse and private peer identity. Do not auto-install. |

**Decision gate:**
1. Establish a documented model-only operation with existing-account access,
   exact model selection, and zero provider-side tools/hooks/workspace access.
2. Prove wire behavior without an account using synthetic messages (function and
   free-form `apply_patch` calls, cancellation, no-fallback on provider loss).
3. Run one consented live turn using the
   [existing qualification recipe](sandboxed-external-agents.md#copilot-subscription-qualification)
   in an empty private workspace.

If the first gate cannot be met, defer **Copilot subscription inference in
Galla**, not sandboxed effects.
