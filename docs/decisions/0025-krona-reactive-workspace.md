# ADR 0025: Bark-owned execution in the shared Krona workspace

**Status:** Accepted. The operator approved [RFC-0006, revision 3](../../.kvist/proposals/RFC-0006/proposal.md) and directed implementation without task queue changes.

## Context

A navigator invocation and a Kvist command have different lifetimes and
authority. Running a command inside a model turn couples its execution to
the provider, and moving the whole terminal to Bark obscures the relationship
between the conversation, command, and agent session.

## Decision

The navigator proposes a bounded handoff and stops. Maerg admits and records
it, and Bark owns execution through its normal command path. A result
boundary can start a fresh navigator invocation; neither a retained record
nor reopening the UI authorizes work.

The shared frame provides Krona for intent and outcomes, Bark for commands
and task progress, Skott for agent detail, and Blad for scoped document
inspection. Only operations that require exclusive terminal ownership may
suspend the frame. Bare Krona retains the readiness gate in ADR 0024.
Standalone tools and native machine streams remain independent.

## Alternatives and consequences

Keeping inference open during commands would make provider quotas and
failures part of command supervision. Replaying shell input or embedding a
second full-screen terminal would introduce another authority boundary and
split navigation. Instead, the native owner must record ambiguous outcomes,
decline automatic replay, and make pending input or interpretation visible
without a model. Retained history restores presentation only.
