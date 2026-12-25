# Antigravity through ACP

**Status: draft.** No journey here has run against a real Antigravity agent. The drivers and their oracles pass against scripted Routers only, which is not product proof.

An ordinary MCP caller creates, reloads and steers `antigravity-local` Sessions through a signed debug Host. The expected results come from the harness contract: V10 cases 2 to 4, D83, D84, D87, R36 and R43. For accounts and quota use [Antigravity multi-account](antigravity-multi-account.md) instead.

## Prerequisites

- A clean checkout at the pinned source head, and a build manifest with `test_guard_features: ["local-central-debug-host"]` that names the signed `authenticated-provider-debug-host` and a normal signed `codex-router`. [Session control](session-control-journeys.md) describes this Route A setup.
- An installed `agy` and a debug profile that is already signed in, named by `antigravity.profileHome`. It must be an absolute, canonical directory that you own, with mode `0700`, outside `~/.codex-router` and the run directory. The debug Host runs `login --status` there to enroll the profile and refuses one that is not signed in. It never signs in; that needs its own authorization.
- Authority for the prompt budget below, and a deadline.

No proxy, port or `~/.codex-router-debug` allocation is needed. Omit `port`.

## Plan

Run one journey per plan, each with a fresh evidence directory:

```json
{
  "repository": "<absolute checkout>",
  "sourceHead": "<40-hex pinned commit>",
  "proxyBaseline": "<40-hex comparison commit>",
  "buildManifest": "<absolute manifest.json>",
  "evidence": "<absolute fresh private directory>",
  "runDirectory": "/private/tmp/<run>",
  "version": "<workspace version>",
  "antigravity": {
    "executable": "<absolute agy>",
    "profileHome": "<absolute signed-in profile home>",
    "selection": { "model": "gemini-4-neon", "effort": "low" },
    "mode": "auto"
  },
  "deadline": "<ISO time>",
  "journey": { "kind": "settingsReloadSeed" }
}
```

The plan refuses effort `high`. The agent resets every loaded Session to Neon with high effort, so reading `high` back cannot show that the Router restored anything. The plan takes no agent arguments, because the Router builds them.

```sh
node verification/observations/mcp-control/route-a.ts PLAN.json --check
node verification/observations/mcp-control/route-a.ts PLAN.json
```

`--check` starts nothing. Run `{"kind": "preflight"}` first: it creates one Session without a prompt and keeps `antigravity-catalog.json`. Confirm that the declared model and effort are offered there.

### The launcher

The Router clears the agent's environment, so Route A gives the Host a small launcher in place of `agy`. The launcher sends `acp` through the wire gate with the Router's arguments unchanged, and passes `login --status` and `usage --json` straight to the agent. It records each `acp` launch in `gate/agent-launches.jsonl`, which shows the profile the Router chose. If the Router ever passes `--dangerously-skip-permissions`, the launcher records that and does not start the agent.

The launcher lives in `<runDirectory>-agy/`, beside the run directory. A reopened Host accepts only the executable and profile home it was first started with. Keep that directory until `settingsReloadReopen` has finished, and repeat the seed's `runDirectory`, `executable` and `profileHome`. For every other journey use a new `runDirectory`.

### The Host's own home

The Router starts `agy` with `HOME` and `--gemini-dir` taken from the Host's home, not from the profile. In the owner's home, `~/.gemini/config` names the production Router's tool servers and the owner's hooks. Route A therefore gives the Host an empty home, `<runDirectory>-agy/home`, and removes the starter's own variables, as in [Session control](session-control-journeys.md#keep-the-test-agent-away-from-the-owners-setup).

Before the Host starts, Route A runs `agy mcp list` in that home, which runs no turn, and looks for the hooks file by name. The result is `isolation-before.json`. The run stops if a tool server is listed or a settings file is found. A scripted agent loads no settings, so it is not asked.

Not observed yet:

- whether a signed-in profile still answers when the Host has this home;
- which tool servers and hooks `agy` used after a turn. There is no check of its transcripts.

### Rehearsal without a sign-in

Set `executable` to the absolute path of `verification/observations/mcp-control/test-support/scripted-antigravity.ts`, and `profileHome` to an empty `0700` directory. The scripted agent answers both probes and plays the recorded steer and load behavior. `launch.json` then says `"agentKind": "scripted"`. A rehearsal can show that the route and the Router's half work. It is never evidence about Antigravity, and it does not end this page's draft status.

## Journeys

| `journey` | Prompts | Pass condition | Wrong behavior it rejects |
| --- | --- | --- | --- |
| `settingsReloadSeed`, then `settingsReloadReopen` with `"record": "<seed evidence>/case/seed.json"` and the same `runDirectory` | 1 each | A second Host loads the Session. After the agent's load reply, the Router sends `session/set_config_option` for the model and then the effort, and each is answered. A fresh inspect reads both back. One more prompt completes. The caller sends no setting. | Nothing is set again; only the model is; the effort is set before the model; a setter is refused or unanswered; the readback differs from the plan. |
| `concurrentSteer` | 2 | The steer is sent while `sleep 8` runs. One turn then holds the finished tool call, all 20 marked lines of the original answer in order, and after them the marker only the steer asked for. | The first request's early `end_turn` ends the turn; the tool or the answer is cut short; the steer opens a second turn, cancels the first or has no effect. |
| `idleSteer` | 0 expected, 1 reserved | The steer is refused with `noActiveTurn` and effect `none`. The message gives the reason, `no running turn`, and both next moves: `send a prompt` or `use auto`. The Session stays idle and no frame reaches the agent before a later `session/close`. | The steer is sent as a prompt, at once or later; the refusal hides its reason or what to do next. |
| `routerMcpReach` | 1 | The agent advertises HTTP MCP, calls `endpoints_list`, and answers with this Host's service epoch. No prompt contains the epoch. | The agent never received the Router's servers, the call failed, or the value came from somewhere else. |

Budget five prompts for the whole set, six with the reserve.

The first `end_turn` in `concurrentSteer` is never success. In a recorded session, agy answered the first request 2 ms after the steer while its tool ran for another 7 seconds.

## Inconclusive results and limits

An inconclusive verdict is neither a pass nor a product failure. Keep its evidence and return it.

- `concurrentSteer` is inconclusive when the agent asks for an approval, does not run `sleep 8` exactly once, or finishes it before the steer arrives. Whether agy's own `auto` mode runs that command unasked has not been observed. The driver never answers an approval.
- If the agent has already finished when the steer is written, it runs the steer as a new prompt, and nothing on the wire tells the two apart. The steer-before-tool-completion check keeps this journey out of that window; it does not remove the window.
- `routerMcpReach` is inconclusive when the agent does not advertise HTTP MCP, or also runs a tool that could have found the epoch elsewhere. The gate leaves server definitions out of its capture because they carry a bearer token. HTTP is therefore concluded from the debug Host, which has no stdio bridge. `crates/codex-router-host/tests/integration/provider_acp_busy_prompt/antigravity_mcp.rs` covers the stdio form with a scripted agent.
- The reload is decided from the frames and the readback. The stored selection is not read.
- A gate exit code of 1, or the message `ACP gate relay failed: Error`, does not show that the agent failed. The gate also ends that way when the agent exits, even with code 0, while the Router still holds its input open. Judge the agent from `wire.jsonl`.

Keep the run evidence, `wire.jsonl` and `exchanges.jsonl`. Stop only the processes the run started.
