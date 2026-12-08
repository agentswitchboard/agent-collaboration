# Specifying everything again: the one folder

Started 23 November 2026, 22:20 EST, by the central Lead and the Mac Lead, at the owner's order: "write everything down into design components and deliverables and show me the folder, full inventory of states and details so agents can look at it ... html for me, md files for agents. Let's spec out everything again."

All building is parked until the owner has read `for-you/index.html` and ruled on the division and the names.

## Two halves, by reader

| Folder | Reader | Form |
| --- | --- | --- |
| `for-you/` | The owner | HTML, short, pictures first, his words. Open `for-you/index.html`. |
| `for-agents/` | Agents and the two Leads | Markdown with every detail, read from code. |

## What is in `for-agents/`

| File or folder | What it holds | Who writes it | State |
| --- | --- | --- | --- |
| `what-the-owner-said-2026-11-23.md` | Every decision of his on 23 November with his words, what he found wrong, what is open with him, what the Leads got wrong. READ FIRST. | Central Lead | Written |
| `inventory/central-as-it-is.md` | Central on main, read from code: every crate and its job, how anything reaches central, what travels on the link, every table, every lifecycle and whether it is an explicit state machine | Central Lead (a research helper reads the code) | Being written |
| `inventory/sign-in-handover.md` | The Sign-in Lead's handover: repositories, staging, private files by path, where his words live, in-flight work | Sign-in Lead | Written; not yet checked against code |
| `inventory/staging.md` | What is deployed on staging and how to redeploy | Central Lead | To write (facts are in the handover and the Operator's record) |
| `inventory/central-open-work.md` | Every open central pull request, branch and helper, parked, with its state | Central Lead | Written |
| `inventory/mac-as-it-is.md`, `inventory/mac-open-work.md` | The same for the Mac | Mac Lead | To write |
| `components/` | One file per design component: as it is, as he wants it, the gap | Both Leads, after he rules on the division and names | Empty |
| `deliverables/` | One folder per deliverable with its full design, starting from the current system, types and state machines first | The Lead who owns it, just before it is built | Empty |

## Rules for anything written here

1. The current system is described from code that was read, with file and line, never from a plan or a pull request description. Say what was not read.
2. The owner's words are quoted with their date. A Lead's reading of them is labelled as a reading.
3. Use his names: outbox, inbox, workspace, project, session, external bot, Switchboard bot. Explain any other word the first time.
4. For every lifecycle say whether it is an explicit state machine on his machine library, and where.
5. For every boundary between two parts ask what is the least each side must know.
6. No secrets, token values, account ids or staging hostnames in this folder beyond the public sign-in address he already uses. Paths to private files only.
7. A deliverable is something that works and can be watched, not a piece split by who builds it.
