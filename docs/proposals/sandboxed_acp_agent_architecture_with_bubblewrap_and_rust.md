# Sandboxed ACP agents with Galla, Bubblewrap and Rust

**Feasibility review, 2026-12-01, against Kvist `935ae40`.** Keep the
proposal's separation of model access from workspace execution, but put the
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

## What happened when we advertised the callbacks

Two disposable Rust probes exercised the installed Linux Copilot ELF
(`1.0.117`, SHA-256 `4f93eefa76204698601ed4d695cd2c679dc9b52f2c14baa0938cc8f1b4ffa280`).
The client, agent and synthetic model peer were all **inside Galla**, with a
private home, sandbox-local loopback, no account, and no outside network.
No live model or repository contents were used.

**ACP edit: the notification was not a callback.** We negotiated ACP v1 with
`fs.readTextFile`, `fs.writeTextFile` and `terminal` enabled, `mcpServers: []`,
and `--allow-tool=write`. A synthetic completion requested one `apply_patch`
to create `marker.txt`. The client performed no file or terminal operations.
It received a tool notification, **zero reverse requests**, and `end_turn`.
The file contained the expected bytes, and the next model request contained
the tool result with the original call ID. This is a counterexample to
*exclusive* delegation, not a claim that every tool behaves this way or that
Copilot ignores its tool filters.

**MCP sampling: text capability does not imply tool capability.** In a
separate ACP session, we registered an inert stdio MCP server and recorded
Copilot's `initialize` capabilities. It offered MCP `2025-11-25` and
`sampling`, but **not `sampling.tools`**. No prompt or sampling request was
sent. Under that [MCP revision](https://modelcontextprotocol.io/specification/2025-11-25/client/sampling),
the server must not request sampling with tools from this client. This result
applies to the tested configuration, not every Copilot client.

We also reran the [installed-runtime fixtures](../../skott/tests/external_agent.rs)
and [Galla's isolation fixture](../../galla/tests/session_mode.rs). These
exercise the *actual* Skott relay with a synthetic provider, as distinct from
the callback probe above: a confined edit and correlated result, cancellation,
wrong-model and disconnected-provider failures, host-loopback and host
pathname-socket denial, and descendant cleanup. Separately, the ELF answered
the Copilot **SDK protocol 4** handshake. That is not ACP v2, a model call,
or proof of account entitlement.

## Which side owns each capability?

```text
Skott/Sav (host)  <-- ACP stdio: prompt, updates, cancellation -->  Copilot CLI (Galla)
                                                                  | native tools
                                                                  v
                                                           granted workspace

Copilot CLI (Galla) --> sandbox-local inference listener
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

## Where the original two-zone design falls short

- **A working directory is not a sandbox.** A read-only or empty `cwd` does
  not revoke the host process's filesystem, subprocess, credential or network
  access. `/workspace` in `session/new` does not map a host path into Galla.
  Copilot's [own sandbox documentation](https://docs.github.com/en/copilot/concepts/about-cloud-and-local-sandboxes)
  explicitly distinguishes sandboxed commands from built-in file tools that
  run in the CLI process. A networked second sandbox could reduce host
  exposure, but actions there would still be *outside Galla*.
- **Callbacks and permissions are cooperative.** [ACP v1 initialization](https://agentclientprotocol.com/protocol/v1/initialization.md)
  advertises methods the client will serve; it does not transfer exclusive
  ownership of tools. [Copilot's tool filters](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server)
  control the tools offered to a session, not the process's OS authority.
  An empty tool list, a permission denial, or a successful demonstration
  with one delegated tool is not evidence that hooks, other built-ins, or
  remote tools cannot act.
- **MCP adds tools; it does not replace the agent.** In [ACP v1 session setup](https://agentclientprotocol.com/protocol/v1/session-setup.md#mcp-servers),
  a stdio server is a command the **agent launches**. Handing a host agent a
  server declaration does not put the server in Galla. The [ACP v2 preview](https://agentclientprotocol.com/protocol/v2/migration.md)
  removes client filesystem and terminal execution methods and points to MCP
  for client-provided tools. It does not mandate exclusive delegation. It
  also changes when a turn is complete. Negotiate and qualify it separately;
  upgrading Sav is not a prerequisite for confined effects.
- **Use Galla, not a second Bubblewrap launcher.** Clearing `FD_CLOEXEC` in a
  multithreaded parent can leak a descriptor to an unrelated child. A
  canonicalized path does not pin the file later opened, and killing the
  immediate child does not prove its descendants stopped. Keep descriptor
  grants child-specific, enforce paths in the owning scope, use Galla's
  resource limits and run-scoped teardown, and refuse unsupported hosts.
  Do not repurpose the inference descriptor as a generic effect RPC channel.

If a future application specifically needs *client-owned tools*, a Rust
ACP/MCP adapter could submit typed operations to Galla. That would be a
different design: it would need an independently enforced, effect-free
provider side, explicit new contracts, and a reason to take on a second tool
implementation. It solves neither authentication nor the missing inference
interface. Do not enable it as a fallback.

## The more promising next step: qualify one provider interface

Focus on the **host side of the existing relay**. Ask the provider for a
supported headless interface that accepts messages, tool definitions and an
exact model and returns text or *unexecuted* tool calls under its own sign-in.
This would not require proprietary implementation details, a new agent loop,
or a change to Galla. The following candidates are not equivalent:

| Candidate | Assessment |
| --- | --- |
| Provider-owned inference API or service | Best fit. Adapt its documented model I/O to the existing private socket in Rust. Establish exact-model selection, account reuse and the absence of tool execution **before** promising support. |
| [Official Copilot Rust SDK v2.0.5](https://github.com/microsoft/copilot-sdk/blob/v2.0.5/rust/README.md) | Its [spawned runtime](https://github.com/microsoft/copilot-sdk/blob/v2.0.5/docs/setup/local-cli.md) documents reuse of the signed-in account. But its normal unit of work is an agent session; its [request handler](https://github.com/microsoft/copilot-sdk/blob/v2.0.5/rust/src/copilot_request_handler.rs) intercepts **outgoing** runtime HTTP/WebSocket requests. Neither is an authenticated completion server. Do not forward arbitrary URLs/headers or wrap a normal host agent turn as a completion. |
| MCP sampling via Copilot | Closer in principle: tool-enabled sampling can return a tool request as data. The SDK has an [experimental session sampling RPC](https://github.com/microsoft/copilot-sdk/blob/v2.0.5/rust/src/generated/api_types/payloads/api_domain_integrations.rs#L2604-L2628) described in terms of an originating MCP request. It is not a documented standalone inference API. The tested client lacked `sampling.tools`, model preferences are hints, and [MCP deprecated sampling in its 2026-07-28 revision](https://modelcontextprotocol.io/specification/2026-07-28/client/sampling). Do not build a new connector on it or encode tools in prompt text to simulate support. |
| [`copilot-api-proxy` 0.1.17](https://docs.rs/crate/copilot-api-proxy/0.1.17) | Its documented setup uses a separate device login, token cache and loopback TCP listener. Rust and a compatible-looking HTTP route are not enough: reuse of Copilot's sign-in, exact model, free-form tools and private peer identity are unqualified. Do not auto-install it or silently use its port. |

**Decision gate.** Time-box the next investigation to one candidate, in this
order:

1. **Establish the interface first.** Find provider documentation or upstream
   confirmation of a model-only operation, existing-account access, exact
   model selection, and no provider-side tools, hooks, remote actions or
   workspace access. If that requires an effect-capable host agent, a token
   in Kvist, or a second login, stop. A successful handshake is insufficient.
2. **Prove the wire behavior without an account.** Use synthetic messages to
   check system/developer roles, function and free-form `apply_patch` calls,
   tool IDs/results, completion/cancellation and reported usage. Reject the
   wrong model, unsupported input and incomplete output rather than relabeling
   them. Make sure provider loss does not retry an uncertain edit or move it
   to the host.
3. **Then run one consented live turn.** Use the [existing qualification recipe](sandboxed-external-agents.md#copilot-subscription-qualification)
   with an empty private workspace, a fresh challenge and the user's own
   Copilot sign-in. Verify the requested model, actual file contents, and
   the correlated tool result in the next model exchange; record the pinned
   versions and scope, not secrets or raw prompts. Check cancellation and
   no-fallback failure separately. A file appearing and `end_turn` alone do
   not tell you where it was written.

If the first gate cannot be met, defer **Copilot subscription inference in
Galla**, not sandboxed effects. The latter already have a working path; the
former should fail clearly rather than weaken that path to make a demo pass.
