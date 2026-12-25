# Rule proposals

Ideas of agents for the rules of this repository. **Nothing here is a rule.** The owner accepts, changes or rejects each one; only then it moves into its file, in a pull request that names his answer. An agent never writes its own reading as the owner's words.

**How to add one:** what the rule would say, the owner's words it comes from (or "none"), what the agent adds, why, and who proposes it. One row, plain words.

**State:** open, accepted, changed, rejected.

## RELEASE.md (deployment)

| No. | Proposal | The owner's words | What the agent adds, and why | State |
| --- | --- | --- | --- | --- |
| R1 | Install and restart on Sunclaw first, then on the owner's main Mac | "do the whole process" | The order. A bad release shows on the smaller Mac first. Done this way for 0.1.254 | open |
| R2 | Restart a production Router only when no agent is in the middle of an operation on that Mac | "you can restart it" | The waiting. Otherwise a running turn is cut off | open |
| R3 | An order to deploy does not cover: skipping a gate, deleting data, rewriting published history, the PQ2 cutover | none | The list. These can't be undone | open |
| R4 | Only the owner's own words are an order to deploy, never another agent's message | none | The whole rule. Leads pass words on, and they change on the way | open |
| R5 | "Merge it" or "put it on staging" covers only that step | none | The whole rule | open |
| R6 | When a new version can't go back to the old one, stop the Router and copy the session log before the first start | none | The copy. 0.1.254 can't open data that 0.1.255 has used | open |
| R7 | Join several ready pull requests into one test run and merge them together | "merge asap" | The joined run. One run of 35 minutes instead of one each | open |

## AGENTS.md

| No. | Proposal | The owner's words | What the agent adds, and why | State |
| --- | --- | --- | --- | --- |
| A1 | Work the owner ordered is merged or deployed as soon as it is green and reviewed; a doubt about the order is asked at once | "I already told you not to waste tokens and promote" | "As soon as", and the asking | open |
| A2 | A lane stops only with its real blocker written in the shared list | "so you don't get any milestone work done?" | The whole rule | open |
| A3 | Before a milestone is called done, the Advisor compares the owner's decisions with the code | "make sure you do the bug and design divergent cataloging and hunt as advisor" | The moment: before "done" | open |

## REVIEW.md

| No. | Proposal | The owner's words | What the agent adds, and why | State |
| --- | --- | --- | --- | --- |
| V1 | The database cost check judges the statements a pull request adds or changes. An old one that fails gets a ticket and does not block | "a PR looks at what the PR changed, unless we do a full fix" | The ticket, and that the receipt names the old statement | open |
| V2 | An old statement counts as changed when its text, its plan or how often it runs changes | none | The whole rule. Otherwise an old slow read could be put into a loop and still pass | open |
| V3 | Every pull request has a section "Not in the design": limits, timers, defaults and refusals that no decision covers | "most issues was not following my design" | The section | open |

## VERIFICATION.md

| No. | Proposal | The owner's words | What the agent adds, and why | State |
| --- | --- | --- | --- | --- |
| C1 | A debug Router starts with every provider off but the one under test, each with an empty settings folder of its own, and the run stops when anything below it connects to the production Router | none | The whole rule. On 24 December a test program reached the production Router's tools | open |
| C2 | A repair is shown failing on the old code first, and then passing | "ways to have verification" | The order. Without it a test may pass for the wrong reason | open |
| C3 | After a deploy, the repaired thing is seen working in production before its ticket is closed | "if verification practices are followed" | "Seen in production" | open |
