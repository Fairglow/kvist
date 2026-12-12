---
proposal_id: RFC-0004
revision: 1
status: accepted
target_component: maerg
---

# Blad as the shared output renderer

The operator directed Kvist to use Blad for human output across components.
This extends RFC-0003 beyond Bark and does not record component acceptance.

At a presentation boundary, structured JSON becomes YAML. Hosts designate
prose fields such as an outcome's `reason` for Markdown rendering, and treat
unknown text as Markdown. Known formats retain their own syntax; diagnostics
and captured stderr are logs. Use supported Mermaid fences for diagrams.

Keep explicit machine formats, stored evidence, process protocols, and opaque
interactive byte streams unchanged. Apply the projection at the host, not
inside dependency or sandbox boundaries that supply those bytes.

Deliver the shared Blad projection first, then wire direct Kvist commands,
both Bark hosts, Skott's transcript and headless output, and standalone Sav's
finite human output. Verify stream separation, literal fields and machine
formats as well as the visible output.
