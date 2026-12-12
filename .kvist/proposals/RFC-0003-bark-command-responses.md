---
proposal_id: RFC-0003
revision: 1
status: accepted
target_component: maerg
---

# JSON command responses in Bark

The operator requested JSON responses for Bark commands and YAML presentation
through Blad. This records that direction, not an intent-acceptance receipt
or implementation certification.

- Use the existing direct `kvist --json` command protocol internally in Bark.
  Keep compact JSON for scripts and agents, with NDJSON for streaming. Preserve
  direct CLI formats outside Bark.
- Display the same structured data as YAML. Treat identified prose fields as
  Markdown, not every string or every multiline scalar: paths, commands, and
  raw logs can contain Markdown punctuation too. Blad exposes this as an opt-in
  presentation setting; it does not change the underlying data.
- Keep terminal diagnostics and interactive UI separate from result records.
  Existing approval and execution authority remain unchanged.

Deliver Blad's opt-in renderer and verify literal/default and styled/opt-in
behavior, then wire Bark's two shell hosts to structured responses. Verify
the terminal presentation and the direct JSON protocol independently.
