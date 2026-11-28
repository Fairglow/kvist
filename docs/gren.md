# Gren: a decision inbox for Kvist

**Status:** Planned in Maerg's [implementation queue](../maerg/TODOS.yaml);
not yet available in the workspace. Gren is Swedish for "branch": this is
where an operator chooses how paused work should proceed. Current Kvist views
and decision output stay in place until Gren is ready.

Maerg's priority starts with `gren-write-tests`, a fixture for the read-only
inbox. The queue then adds choices and background, exact apply, dismissal,
concurrent approvals, discussion, and workspace cutover, followed by
independent review. To start only the first task from the project root, use
`kvist task run maerg gren-write-tests`. CLI decision commands remain
available while the workspace work is pending.

Kvist can continue independent work while some tasks wait for a human decision.
Those decisions should accumulate in one place, not in command output the
operator has to rediscover. Gren should make it easy to answer three questions:
**What needs a decision? What would each choice change? What happens after I
choose?**

| Surface               | What the operator gets                                                                                                                                                                    |
| --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Decisions (Gren)**  | A project-wide inbox grouped by component, with one short question per task and a remaining count. If none are waiting, say "No decisions awaiting your input."                           |
| **Choices**           | One question, why it is blocking work, comparable options and their consequences, and a clearly marked advisory recommendation when available. It is just as easy to defer as to inspect. |
| **Background (Blad)** | A full-screen, read-only view of the rationale, references and evidence. `Esc` returns to the same choice.                                                                                |
| **Discuss (Skott)**   | A decision-scoped conversation for questions such as "What are we assuming?" or "What would make option B hard to reverse?" The agent advises; only the operator can decide.              |

Open a task, inspect or discuss as needed, and confirm the exact choice when
ready. Kvist records it and schedules the resulting work in its normal queue;
Gren does not start a run. Return to the inbox with the next task highlighted,
but do not open it automatically. After the last decision, show the empty
inbox and let the operator leave when ready. `Esc` from Choices defers the
decision without resolving it. **Dismiss decision** is a separate, explicit
action for a false alarm: it returns the task to `pending`, without completing
or withdrawing it.

Make decisions while Kvist works. If only a different component is running,
there's no reason to wait. If the running operation owns the target component,
Kvist records the exact approved action and applies it when the component is
available, but only if the approval still matches. Gren distinguishes a
recorded approval, an applied choice, and a choice that needs another look.

The interface should make the fast path short without making uncertain
decisions feel urgent. Use consistent consequence labels, show what is known
versus assumed, and never preselect a recommendation for approval. Ordinary
triage should work offline; asking an agent for help or for a new plan is
explicit. The operator should not have to copy an ID, hash or command to
approve a plan they can already review in Gren.

Each choice is one selectable row. Show its action and consequence first,
then the exact Kvist command line for the available operation as read-only
text. A long command may wrap, but the row still has one focus target.
Enter opens the preview or prepares the selected plan; applying it still
requires explicit approval of the frozen plan. If no exact apply command
exists yet, show the preparation command, not a guessed apply command.

The command line explains what Kvist will do; it is not editable input.
Gren dispatches the typed action attached to the row, not the displayed
text. It does not invoke a shell or use the numbered `decision ... do`
registry. The existing CLI shortcuts remain separate from Gren.

## Proposed ownership

Make Gren a named view and private module in Maerg's workspace shell (Bark),
not a separate crate, CLI or managed component at first. Its own navigation
and presentation are worth isolating, but the queue, decision evidence, locks
and scheduling already have a single owner: Maerg. Reuse Blad for reading and
Skott's interaction for discussion without starting a second terminal or an
ordinary writable Skott workspace. Replace the split view, not the existing
full-screen Kvist and Skott views.

When Gren is ready, the main Kvist view will show a decision count and where
to find Gren, not the choices or rationale. Detailed headless inspection stays
available.

See the [requirements](../maerg/REQUIREMENTS.md#req-gren-workspace),
[contract](../maerg/CONTRACT.md#gren-decision-workspace), and
[design](../maerg/DESIGN.md#gren-decision-workspace).
