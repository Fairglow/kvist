# ADR 0024: Require an agent before opening Krona

The readiness requirement still applies. [Forma RFC-0005](../../.kvist/proposals/RFC-0005/proposal.md)
updates profile fallback and supersedes the read-only conversational scope
described in this decision.

## Context

[ADR 0023](0023-krona-default-workspace.md) made Krona the interactive default,
including without a configured model. That left a conversational interface
where the primary interaction could be unavailable.

## Decision

Krona opens only after a configured native agent responds to a bounded,
synthetic check. Prefer the navigator binding, then the Krona fallback binding,
then a sole eligible profile or an operator choice. No project data is sent
by the check. Open Bark or use a direct command to work without a model.

Krona accepts free text, not a local command language. The navigator can
request scoped reads, local views, guarded previews, and workspace exit. It
does not get a general command runner or approval authority. Bark remains
reachable by keyboard and independently. Returning from Bark revalidates the
agent before restoring the composer.

## Consequences

This supersedes ADR 0023's offline startup, but retains the interactive
default, private read-only MCP, and finite CLI behavior. A provider can fail
after launch; Krona reports turn failures, and Bark and quit controls remain
independent of the model.
