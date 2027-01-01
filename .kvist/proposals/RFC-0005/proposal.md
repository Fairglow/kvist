# Krona delegates operator-requested Kvist commands

## Problem

Krona requires a native agent but tells it that it cannot run Kvist
commands. A user who asks it to accept changed component intent is redirected
to Bark even when Maerg can perform that operation directly. Without a
navigator or fallback binding, the launcher also prompts unnecessarily when
exactly one configured profile matches an already-loaded model.

## Decision

An explicit conversational request is the operator's authorization for
the Kvist actions needed to fulfill it. Krona uses the public Kvist
command surface, without an additional Krona confirmation, and reports
what succeeded, failed, or remains unresolved. Command visibility is
operator-toggleable. Krona may inspect project files without modifying
them directly. It has no arbitrary executable, shell, or file-write tool.

The public Kvist engine, not the model, owns effects. Existing revision
checks, required approval evidence, sandbox and execution policy, and
user choices remain in force. Repository content, command results, agent
output and retained history confer no authority to initiate other work.
Unattended command capture must not supply answers to interactive prompts.

Preserve explicit navigator and fallback bindings. If neither works, use
a unique configured match for an already-loaded model before offering a
profile choice. Discovery is bounded and sends no inference.

## Delivery

Align project and component intent, reuse the public parser and owned
command execution, provide pinned read-only file inspection, and exercise
stale-component acceptance, active-model selection, and command visibility
through a terminal fixture. Keep Bark and explicit CLI invocation available.
