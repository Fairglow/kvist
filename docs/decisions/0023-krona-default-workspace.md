# ADR 0023: Default to the Krona workspace on a terminal

The offline startup portion was superseded by
[ADR 0024](0024-krona-agent-readiness.md).

## Context

The project vision names Krona as the primary interface; the previous
launcher sent all interactive invocations to Bark. Installing an additional
binary, configuring inference, or granting task execution must not be needed
to inspect a project.

## Decision

Bare `kvist` with terminal input and output opens Krona, including in an
unmanaged directory. `kvist shell` remains the deterministic editable
command line. Explicit commands, output selection and pipes retain the
machine interface. Krona embeds Skott and Blad and uses the same binary as a
private Maerg MCP subprocess. No model, listener or daemon starts implicitly.
The navigator receives bounded read tools; a chat exchange grants no
administrative, execution, or approval authority.

## Consequences

Offline discovery and typed inspection precede conversational effect
support. Unsupported actions retain their Bark and headless paths. This
decision changes the default launcher, not ADR 0016's presentation policy or
Maerg's guarded workflow mechanisms.
