# ADR 0021: Separate provider inference from external-agent effects

## Status

Accepted product direction for Skott workspace runs. This does not grant
external agents authority to perform protected Maerg tasks.

## Decision

Select one provider, model, and agent profile. Independently select the
effect scope: Galla by default, unconfined host only with
`--allow-host-execution`. Local and hosted inference are both valid in Galla.
No failure or discovery result may change an explicit selection.

Galla never provides networking outside its namespace. An inference relay
is a bounded IPC capability, not a network exception. It carries model inputs
out and model outputs back, including tool requests as data. The provider
performs any remote communication and handles its own credentials outside
the sandbox, using its existing account sign-in. Kvist does not acquire tokens,
read credential stores, sign requests, or forward credentials. Neither the relay nor a provider-side
adapter may execute agent tools. All workspace reads, edits, commands, and
other agent effects occur in the selected execution scope.

This supersedes the suggestion in ADR 0005 that the model broker hold
credential references. The protected native authoring protocol of ADR 0009
remains separate. Starting an ordinary effect-capable provider CLI on the
host and calling it a relay would violate this decision.

## Consequences

The relay ships in the Rust binaries and starts on demand; no editor, separate
installer or long-lived relay is required. The approved effect runtime and a
compatible provider-owned inference service are distinct prerequisites. A
Copilot subscription connector is not yet qualified. Kvist does not integrate
with password managers or use a second login to stand in for the provider's
existing account. A missing capability fails explicitly. Hosted model input
can contain workspace content and may incur provider charges. Neither
provider-side model computation nor host-owned
diagnostic records imply that agent tools ran on the host.
