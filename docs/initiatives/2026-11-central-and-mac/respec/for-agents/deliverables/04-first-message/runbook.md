# Watch the first message between two debug Routers

Run from the approved Router checkout on each Mac. Use the debug binaries by path throughout. Angle-bracketed values in expected output are supplied by the run.

## 0. Before starting

1. Use Router main **`da53ebf68`** on both Macs. It includes #399 (Central link rules), #410 (enroll), #411 (notice and seen), #412 (Host link and session-token hook), #413 (one message-system owner and live status), #414 and #416 (outbox), #417 (send and status), and #418 (notice wiring, inbox with acknowledgment, and the local two-Mac journey). Lead fills in the **Central staging deploy commit _____** and confirms staging sign-in points to that deployment.
2. In the browser, sign in with Google at [staging sign-in](<the staging sign-in address, kept in the private record>/sign-in), add your authenticator, create the organization, then create one workspace on the organization admin page. Copy the organization ID from the organization you created. The ID configured in the staging record is `01a20b11-5d7c-713c-8d0e-2dedd37d89d9`. Confirm it matches the UI. Workspace creation needs a fresh second factor. Keep the authenticator ready for the second Mac's approval. If a staging click is refused once, click again. Sign-in stamps the current second, and Central refuses a token stamped ahead of its own clock (M3). [Staging device flow and prerequisites](/Users/shravansunder/code/projects/agent-vm.design-portal-remediation/tmp/2026-11-23-staging-for-first-message.md:24).
3. Have the existing `codex-router-debug` profile under normal Codex home, an approved debug account pool, and a working directory already trusted by Codex. Start with a private debug root whose existing state is yours to use. If the root is already enrolled, it cannot prove the fresh `not enrolled` step. Preserve it and use a separate approved debug root.

## 1. Build and start the debug Router

1. From the repository root, paste this in the build terminal. The commit check must match, and the signature display must include `Identifier=dev.shravansunder.codex-router.debug`.

   ```sh
   unset CARGO_TARGET_DIR
   test "$(git rev-parse HEAD)" = da53ebf68fe1c774013d9284d45e334cd1571bc8 &&
   CC=/opt/homebrew/opt/llvm@22/bin/clang CXX=/opt/homebrew/opt/llvm@22/bin/clang++ cargo build --locked -p codex-router-cli -p agent-collaboration --bin codex-router --bin agent-collaboration &&
   scripts/cargo_debug_signing_runner.sh --sign-only "$PWD/target/debug/codex-router" "$PWD/target/debug/agent-collaboration" &&
   codesign -dv "$PWD/target/debug/codex-router" 2>&1
   ```

2. Paste this setup from the repository root in both a **Host terminal** and a **control terminal**. Keep your normal Codex home. The last command should print `Debug Codex profile is present`.

   ```sh
   RB_REPO="$PWD"
   RB_ROOT="$HOME/.codex-router-debug"
   RB_PORT=18787
   RB_SERVICE="$RB_ROOT/agent-communication"
   RB_ROUTER="$RB_REPO/target/debug/codex-router"
   RB_AC="$RB_REPO/target/debug/agent-collaboration"
   RB_RUNNER="$RB_REPO/scripts/cargo_debug_signing_runner.sh"
   unset CODEX_ROUTER_USE_HOME_DEFAULT
   export CODEX_ROUTER_DEBUG_ROUTER_ROOT="$RB_ROOT"
   export CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET="$RB_ROOT/as/app-server.sock"
   mkdir -p -m 700 "$RB_ROOT" "$RB_ROOT/as"
   test -r "${CODEX_HOME:-$HOME/.codex}/codex-router-debug.config.toml" && printf '%s\n' 'Debug Codex profile is present'
   ```

3. Before starting, run the status command below in the control terminal. If it finds a Host you did not start for this run, stop here. Then start the foreground Host and run status again. Expect `phase: steady`, `router: host-owned router ready`, and `router_port: 18787 (flag)`. If the port has another owner or the Host reports an external Router, stop the watched run.

   ```sh
   "$RB_RUNNER" "$RB_ROUTER" host --router-root "$RB_ROOT" --require-debug-isolation --port "$RB_PORT" --mcp-bind 127.0.0.1:0
   ```

   ```sh
   "$RB_RUNNER" "$RB_ROUTER" host --router-root "$RB_ROOT" status
   ```

4. When a step calls for stopping this Host, run the following from its control terminal. Expect `Host stopped.` and the foreground command to return. To start again, rerun step 1.3 in the Host terminal with the same root and settings.

   ```sh
   "$RB_RUNNER" "$RB_ROUTER" host --router-root "$RB_ROOT" stop
   ```

## 2. Delivery 1 · This Mac joins

1. From the control terminal, check the running debug Router. For a new enrollment, expect `not enrolled` as the first line. If startup prints `starting`, check again after the first read.

   ```sh
   "$RB_RUNNER" "$RB_ROUTER" enrollment status
   ```

2. With the Host still running, paste this and enter the organization ID copied from staging. The terminal prints `Open <verification URL>` then `Code <user code>`. Open the exact printed URL in your signed-in browser. Confirm the code, choose the workspace, and approve the Mac. The terminal prints `This Mac is enrolled.`

   ```sh
   printf '%s\n' 'Paste the staging organization ID and press Return:'
   IFS= read -r RB_ORG
   "$RB_RUNNER" "$RB_ROUTER" enroll --organization "$RB_ORG" --sign-in <the staging sign-in address, kept in the private record>
   ```

3. Run the status command again after the CLI saves your enrollment. The running Router notices the new enrollment on its next poll, within 15 seconds. Watch for `enrolled, connecting` and then `enrolled, connected`. Connection time can extend beyond the poll, and a status check can miss the brief connecting line. Once connected, record `Machine: <machine ID>`.

   ```sh
   "$RB_RUNNER" "$RB_ROUTER" enrollment status
   ```

4. Restart the debug Router using steps 1.4 and 1.3, then run the command below. Expect `enrolled, connected` with the same machine ID. Ending an enrollment is covered by the automated journey. [Automated enrollment journey](/Users/shravansunder/code/projects/codex-router.feat-host-starts-link-once/crates/switchboard-central-link-test/tests/integration/message_unit_journey.rs:198).

   ```sh
   "$RB_RUNNER" "$RB_ROUTER" enrollment status
   ```

## 3. Delivery 2 · Send and see Central accept it

1. Use only the approved **Claude Haiku 5.5** model or **Codex gpt-6-luna with low effort** through the debug Router. Choose the sender. For the one cross-Mac message, complete step 4.1 on the second Mac before sending. Keep the receiver waiting in a Router-managed Claude session.

   **Codex sender.** Connect the Codex UI to the debug app server with the debug profile. Before input, check that the TUI shows `gpt-6-luna` and low effort. Use the debug `agent-collaboration` CLI from that session if its MCP tools do not already point at this debug Host.

   ```sh
   codex --remote "unix://$CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET" --profile codex-router-debug --model gpt-6-luna -c 'model_reasoning_effort="low"' --cd "$RB_REPO"
   ```

   **Managed Claude sender or receiver.** Use the Claude session face from this debug Host. The provider must advertise Haiku 5.5. If the verified catalogue uses the ID `haiku` for that model, use that ID in place of `claude-haiku-5-5`. Confirm the effective model before input, including after resume. A standalone Claude terminal does not get the inbox notice.

   ```sh
   RB_HAIKU=claude-haiku-5-5
   test -S "$RB_SERVICE/router-sessions/claude-local.sock" && codex --remote "unix://$RB_SERVICE/router-sessions/claude-local.sock" --model "$RB_HAIKU" --cd "$RB_REPO"
   ```

2. On each destination Host, use the `Machine:` line from step 2.3 and the exact harness Session ID from the debug service. For Claude, list loaded sessions and copy `target.sessionId` from the receiver's `hostedProvider` record. For a Codex sender, use `--endpoint codex-local --source interactive`. Use the enrollment command's `Machine:` line for `machineId`. The session list's `target.endpoint.serviceId` and `whoami`'s `machineId` refer to the collaboration service.

   ```sh
   "$RB_AC" sessions list --endpoint claude-local --view loaded --any --source all --include-empty-sessions --service-directory "$RB_SERVICE" --json
   ```

3. In the sender session, call the debug Router's `message_send` tool once. Fill `callerSessionId` with this sender session's own reported ID and `to` with the receiver's pair. For CLI use, run from that same sender harness, with its real session identity in the environment. `whoami` on the explicit debug service must show the sender's `sessionId`. Have the session use the absolute debug `agent-collaboration` path and the explicit service directory from step 1.2.

   ```json
   {"callerSessionId":"<sender session ID>","to":{"machineId":"<receiver Machine: ID>","sessionId":"<receiver session ID>"},"body":"First message from debug Router A to debug Router B."}
   ```

   ```sh
   "$RB_AC" whoami --service-directory "$RB_SERVICE" --json
   printf '%s\n' 'Paste the receiver machine ID, then its session ID, on separate lines:'
   IFS= read -r RB_TO_MACHINE
   IFS= read -r RB_TO_SESSION
   RB_TO=$(printf '{"machineId":"%s","sessionId":"%s"}' "$RB_TO_MACHINE" "$RB_TO_SESSION")
   "$RB_AC" message send --service-directory "$RB_SERVICE" --to "$RB_TO" --body 'First message from debug Router A to debug Router B.'
   ```

   Send through one of these interfaces. Expect `In outbox. Leaves at <time>.` and `Request id <id>.` Retain that request ID. A write already accepted can instead print `Accepted by central. Message id <id>.`

4. In the same sender session, call `message_status` with `{"callerSessionId":"<sender session ID>","requestId":"<request ID>"}`, or paste the CLI equivalent below. Expect `In outbox. Leaves at <time>.` until the scheduled turn and `Being sent to central. No answer yet.` while the write is claimed. The line that completes this step is `Accepted by central. Message id <id>.` This is Central's own answer. Keep using that request ID.

   ```sh
   printf '%s\n' 'Paste the send request ID:'
   IFS= read -r RB_REQUEST
   "$RB_AC" message status --service-directory "$RB_SERVICE" --request-id "$RB_REQUEST"
   ```

## 4. Deliveries 3 and 4 · The other session sees it

1. **Second Mac: Sunclaw.** A signed debug build of this same commit is already there, prepared on 24 November at 01:17 EST by the helper session on Sunclaw (codex-local `01a1fa2d-371d-7940-9569-b37add5fa3b6` on Sunclaw's Router, service `8b61218b-d5f3-4ae9-a2db-d2fb4075dbc2`): checkout `/Users/shravansunder/code/projects/codex-router.operator-sunclaw-da53ebf-prep` at `da53ebf68`, signature identifier `dev.shravansunder.codex-router.debug`, every command confirmed by `--help`, and its debug root reads "Router not running / This Mac is not enrolled." Reach that Mac through the helper session, never by SSH. Nothing was started there. On that Mac repeat sections 1 and 2 with its normal debug root and the same staging organization and workspace. Approve its browser device code with second-factor confirmation from the last 15 minutes. Expect `enrolled, connected` and a different `Machine: <machine ID>`. Open a Router-managed Claude receiver using step 3.1. Record its raw session ID for addressing and its Codex thread ID for resume. The Codex face uses the same ID when the raw ID is a canonical UUID. For another raw ID, use the thread ID shown by the Codex client. Before sending, ask the receiver to wait for you before opening or acknowledging its inbox after the notice.
2. **Same-Mac fallback for two Routers.** The Host supports distinct debug roots and ports. After A is steady, paste step 1.2 in two new B terminals, then paste the block below in both before starting B. No change to the saved debug profile is needed. The debug Host projects the chosen proxy port in memory. Require a separate authorized model pool for B. Keep normal Codex home and let each native app-server finish startup before starting the next. If B does not become ready, leave A and production alone and record the blocker.

   ```sh
   RB_ROOT="$HOME/.codex-router-debug-2"
   RB_PORT=28787
   RB_SERVICE="$RB_ROOT/agent-communication"
   export CODEX_ROUTER_DEBUG_ROUTER_ROOT="$RB_ROOT"
   export CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET="$RB_ROOT/as/app-server.sock"
   mkdir -p -m 700 "$RB_ROOT" "$RB_ROOT/as"
   ```

   Repeat steps 1.3 and 2 against B. Expect `router_port: 28787 (flag)`, then `enrolled, connected` and a different machine ID. A successful same-Mac run is a two-Router observation. It leaves the two-Mac step open.

3. Use the message sent from A in step 3.3. On B expect one line `You have 1 new message. Read them with message_inbox.` Only a Claude session started by the Router gets that notice. Before reading, restart only B with steps 1.4 and 1.3, wait for `enrolled, connected`, and reopen the same Claude session. Watch for no repeat notice over the next inbox handover turn. If the receiver already read or acknowledged before restart, record the actual order. Use the native thread ID recorded in step 4.1 to reopen it:

   ```sh
   printf '%s\n' 'Paste the native thread ID of the same Claude receiver:'
   IFS= read -r RB_NATIVE_THREAD
   codex --remote "unix://$RB_SERVICE/router-sessions/claude-local.sock" --cd "$RB_REPO" resume "$RB_NATIVE_THREAD"
   ```

4. In the receiving session, call `message_inbox` with `{"callerSessionId":"<receiver session ID>"}`. Expect the exact sent body and `Read token <token>.` Confirm the message ID matches A's status. Acknowledge that same page by calling `message_inbox` with `{"callerSessionId":"<receiver session ID>","acknowledge":"<read token>"}`. For a page containing only this message, expect `Acknowledged. 1 changed, 0 unchanged.` if the acknowledgment marks it seen, or `Acknowledged. 0 changed, 1 unchanged.` if the notice already did. An inbox list by itself does not send this acknowledgment. The equivalent commands from the receiver's genuine harness are:

   ```sh
   "$RB_AC" message inbox --service-directory "$RB_SERVICE"
   printf '%s\n' 'Paste only the read token from that inbox page:'
   IFS= read -r RB_READ_TOKEN
   "$RB_AC" message inbox --service-directory "$RB_SERVICE" --acknowledge "$RB_READ_TOKEN"
   ```

5. In A's sender session, run step 3.4 again with the same request ID. Wait for `Accepted by central. Message id <id>.` followed by `Seen: the recipient session was told.` Keep the two machine IDs, the session IDs, request ID, message ID, exact test text, and the notice count before and after restart. When finished, stop each owned debug Host using its own control terminal and step 1.4.

## 5. What the observations establish

1. **Delivery 1.** A stored enrollment, a live Central connection, and reconnection by the same debug identity after restart.
2. **Delivery 2.** `In outbox` confirms this Mac kept the request. `Accepted by central` confirms Central answered for that request and names the message. The recipient's inbox and acknowledgment are further observations.
3. **Deliveries 3 and 4.** The same message ID and body in B's inbox, B's acknowledgment, and A's `Seen` line establish the watched route. A restart observation covers only the order and window actually watched. It does not establish C7 session proof, other providers' notices, or production delivery.
4. **Runbook check.** Built both binaries in one signed debug build at `da53ebf68`. The two Host start forms, `host status` and `host stop` printed usage and exited 2. `enroll`, `enrollment status`, `whoami`, both `sessions list` forms, `message send`, `message status`, and `message inbox` with and without `--acknowledge` printed usage and exited 0. The installed Codex client confirmed its three launch and resume forms with help only. The live output comes from the integrated source. Host startup, model input, enrollment and staging were not run for this runbook check. [Delivery plan](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/respec/for-agents/plan.md:56), [Delivery 1 design](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/respec/for-agents/deliverables/01-a-mac-joins/design.md:5).

## Order of deploying and enrolling, and what a rollback needs (added by the Lead, 24 November 04:15 EST)

1. **Redeploy central first, then enroll.** A Mac's link that is asleep survives a Cloudflare redeploy (Cloudflare's documentation: a hibernated socket "remains connected when a Durable Object adopts new code after hibernating"), so a link opened before a deploy would wake on new code with what the old code stored for it. For this run no Mac is enrolled until after the redeploy, so it does not arise.
2. **A rollback is only clean before anything has connected.** Going back to the previous central build after a Mac has connected is not complete until every Mac's link has been closed and opened again (restart each debug Router). The newer build stores a field on the connection that the older build refuses, and the platform keeps answering the Mac's ping without waking central, so the link can look alive while every real frame fails. This is in addition to the schema reason already stated: after the owner's first click, going back needs a schema review.
3. **Nobody has yet held a Mac's link across a real redeploy on staging.** The first deploy after the first enrollment is that first time: record the Mac's status line and central's read-back for it.
