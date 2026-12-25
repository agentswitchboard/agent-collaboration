# MCP control observations

`run.ts` drives a Host that is already running: `node verification/observations/mcp-control/run.ts PLAN.json [--check]`.
The recipe is `.agents/skills/verify-codex-router/references/mcp-control-journeys.md`.
`route-a.ts` starts an isolated authenticated Host and runs one journey on it; `route-a-antigravity.ts` holds what is Antigravity's own, and `antigravity-launcher.ts` is the executable its Host runs in place of `agy`.

| Folder          | Owns                                                                                    |
| --------------- | --------------------------------------------------------------------------------------- |
| `admission/`    | The plan schema and its pre-run checks, and the kept continuation record.               |
| `inventory/`    | The ACP schema coverage inventory (`acp-inventory.json`) and its loader and checks.     |
| `transport/`    | The streaming MCP client and the typed tool requests the journeys send.                 |
| `journeys/`     | The lifecycle, control and continuation cases and the steps they share.                 |
| `observations/` | Observation models, the ledger and turn folding, and the case oracles and settlements.  |
| `evidence/`     | Owning-store role readback, the controlled peer receipt and the private release socket. |
| `test-support/` | The scripted Host stand-in and its plan; tests only, never imported by the driver.      |

Each test sits beside the file it tests.
