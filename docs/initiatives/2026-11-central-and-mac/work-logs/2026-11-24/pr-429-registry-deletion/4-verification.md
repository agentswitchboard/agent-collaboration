# PR 429 registry-deletion verification

**1 PASS. 2 FAIL to establish the required active-list result. 3 FAIL to establish the full log criterion.** The candidate and base gave the same active-list error, so this run did not establish a candidate regression. The real registry’s file-preservation result passed. Both owned Hosts stopped and the debug root was returned to the Lead.

Candidate `0755a17e3e6b34a32898b1816aae894db2720c07`, base `42df582208cf39974f1a9d255715512abcf582ae`. The checkout is detached and clean at the candidate. Verification used debug artifacts on macOS arm64. The production Router, sign-in, enrollment changes, account changes and transcript reads were outside the run. The real-root run used the Lead’s explicit base-first order.

## 1. Clean absent path and the read-only-open control

Ran these from the detached checkout with `CARGO_TARGET_DIR="$PWD/target"`, `CC=/opt/homebrew/opt/llvm@22/bin/clang` and `CXX=/opt/homebrew/opt/llvm@22/bin/clang++`.

```sh
cargo nextest run --locked -p codex-router-host --test integration --no-run
cargo nextest list --locked -p codex-router-host --test integration \
  --list-type binaries-only --message-format json
bash tmp/2026-11-24-registry-verification/absent-path.sh clean \
  tmp/2026-11-24-registry-verification/01-clean-binaries.json
# Add exactly the hand-back's File::open line and rebuild with the same commands.
bash tmp/2026-11-24-registry-verification/absent-path.sh wrong \
  tmp/2026-11-24-registry-verification/01-wrong-binaries.json
git checkout HEAD -- crates/codex-router-host/src/collaboration_runtime/startup_composition.rs
git status --porcelain=v1
```

The observer signs the selected executable through `scripts/cargo_debug_signing_runner.sh --sign-only`, checks the signature with `codesign --verify --strict`, records SHA-256, and runs the prescribed exact test and both LLDB breakpoint sets against a fresh canonical mode-0700 fixture. The initial sandboxed debugger attempt exited 1 before the test with `error: process exited with status -1 (no such process)`. The host-access retry and the same-grant wrong-build run followed.

```text
Breakpoint 1: 4 locations.
Breakpoint 2: 2 locations.
running 1 test
registry Host start and stop completed
test journal_failure_isolation::registry_host_child ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 252 filtered out
Process 31794 exited with status = 0 (0x00000000)
DEBUGGER_EXIT=0
after session-registry.sqlite: absent
after session-registry.sqlite-wal: absent
after session-registry.sqlite-shm: absent
```

The clean signed integration executable’s SHA-256 was `207d3b6e1cf62cbd501c10708e0cd036b2cc1ef2a1dadc6e7242b572cd4124ac`. The one-line negative’s was `428751f1001f0f6c52792985e5ab9ba5f359dc29741bf4a8fddd30e91111e489`. That child stopped with `stop reason = breakpoint 1.1` at `libsystem_kernel.dylib`’s `open`. LLDB read `"/private/tmp/rv.CXjgNL/session-registry.sqlite"` from `$x0` and `x1 = 0x0000000001000000`. The wrapper’s exit 0 is the debugger status. The child stopped before completing its test. The source was restored and rebuilt, and `git status --porcelain=v1` was empty.

[exact LLDB observer] · [clean build] · [sandboxed launch refusal] · [clean child] · [one-line control] · [wrong build] · [breakpoint and registers] · [restored build]

## 2. Real Codex, base then candidate

Both revisions were built with `cargo build --locked -p codex-router-cli -p agent-collaboration`, the same LLVM variables, and the default features. Both binaries per revision were signed by the repository runner and copied to separate verifier directories. SHA-256 and signature were rechecked before launch. Each Host was started in the approved debug configuration below. The candidate alone also set `CODEX_ROUTER_DEBUG_READINESS_TIMING=1` for the diagnostic log.

```sh
export CODEX_ROUTER_DEBUG_ROUTER_ROOT="$HOME/.codex-router-debug"
export CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET="$CODEX_ROUTER_DEBUG_ROUTER_ROOT/as/app-server.sock"
export CODEX_STOP_REVIEW_RUNNER=/usr/bin/true
unset CODEX_ROUTER_USE_HOME_DEFAULT
<signed codex-router> host --require-debug-isolation \
  --router-root "$CODEX_ROUTER_DEBUG_ROUTER_ROOT" --port 18787 --mcp-bind 127.0.0.1:0
node tmp/2026-11-24-registry-verification/live-journey.mjs base base-final
node tmp/2026-11-24-registry-verification/observe-stop.mjs base
# Take the registry before-record here.
# Start candidate through LLDB using both breakpoint sets in absent-path.sh.
node tmp/2026-11-24-registry-verification/live-journey.mjs candidate candidate-final
node tmp/2026-11-24-registry-verification/observe-stop.mjs candidate
# Take the registry after-record here.
node tmp/2026-11-24-registry-verification/compare-captures.mjs
```

The live driver uses the signed `agent-collaboration` commands `endpoints list`, `sessions list`, `session inspect`, and `native` on the debug service directory. It reads metadata for stored, loaded and active inventory at the same pretrusted repository cwd on each build. Native `config/read` was projected to the provider and endpoint-equality check. Native `thread/start` confirmed `gpt-6-luna`, `low`, `codex-router-debug`, `readOnly`, and `never` before submission. The driver sent one short native `turn/start` message per completed run and captured only its owned thread’s live event fields and expected literal reply. The first base attempt submitted one additional message before the active-list error stopped the initial observer, so it retained acceptance and early events only. The observer was then changed in verifier scratch to keep the active error and continue to terminal evidence. No product code was repaired.

| Surface | Exact recorded outcome |
| --- | --- |
| Ready | Each `endpoints list` reported `available` with one `nativeCodex` channel and a generation. |
| Stored and loaded | Both commands returned `kind: result` with the same envelope, page and record keys, and included the newly created owned thread. Aggregate counts differ due to the serial live fixture and fresh threads. These samples do not prove identical row order or paging under a fixed catalogue. |
| Active | Idle returned `kind: result` with zero rows after each turn. In flight, both returned exit 3 and `{"kind":"error","error":{"code":-32050,"data":{"kind":"unavailable","stage":"discovery","message":"Session inventory unavailable"}}}`. An active session row was not observed on either build. |
| Inspect | Both returned `kind: result` with `record` keys `effectiveAccess`, `generation`, `pendingInteractions`, `settingsObservation`, `target`, `thread`. The recursive response shape matched. |
| Native delivery and events | Both `turn/start` receipts reported `inProgress`. Both streams showed user-message start and completion, assistant-message start and completion, thread status changes, and `turn/completed` with `completed`. The exact reply on both was `REGISTRY_3D_DELIVERY_OK`. The 16 selected event methods, item types and field sets matched in order. This was native turn delivery and does not exercise Central’s cross-machine message custody. |
| Withdrawal | Both stops started from `available`. Every subsequent probe returned exit 3 with `{"kind":"unavailable","message":"Endpoint discovery unavailable"}` and the verified process exited 0. The sampling did not see a separate unpublished-backend record while the endpoint server was still available. |

The live MCP catalogue was 27 entries on base and 24 on the candidate. Exactly `addresses_list`, `journal_read` and `journal_status` disappeared. The 24 retained tools kept order and each captured `inputSchema`, serialized with the same JSON serializer, was byte-identical with matching SHA-256. The driver retains the two parsed catalogues and the per-schema comparison. The original HTTP serialization bytes were not kept. Candidate calls to the three names and the invented control each returned `-32602`, `tool not found`, no error data.

```text
journal status exit 2: agent-collaboration journal: not available in this build
journal read exit 2: agent-collaboration journal: not available in this build
addresses list exit 2: agent-collaboration addresses: not available in this build
```

LLDB accepted the unchanged signed candidate, resolved four `open` and two `openat` locations, and ran from its debugger entry stop through Host exit 0 with no matching breakpoint stop. LLDB also emitted 21 instances of `warning: hit breakpoint while running function, skipping commands and conditions to prevent recursion`. This establishes no matching stop as observed. It cannot exclude a file open whose condition the debugger skipped, and it does not extend to subprocesses or file APIs outside those breakpoint sets.

[signed base] · [signed candidate] · [exact CLI, MCP and native calls] · [initial base observer failure] · [base result] · [candidate result] · [base MCP catalogue] · [candidate MCP catalogue] · [per-schema and retained-shape comparison] · [CLI exits] · [live debugger] · [base stop] · [candidate stop]

## 3. Real-root registry fingerprints and Host log

With no Host listening after the authorized base shutdown, and again after the candidate shutdown, checked all three paths in the debug collaboration directory using shell existence tests, `/usr/bin/stat -f 'size=%z mtime=%Fm'`, and `/usr/bin/shasum -a 256` on the existing regular file. The database was not opened as SQLite for either fingerprint. `cmp 03-before.txt 03-after.txt` exited 0.

```text
session-registry.sqlite exists size=552960 mtime=1795534310.333079092 sha256=501cc64f220221264df996fcba5f979787a9ca6298f0d27a449ac3ff71536ea6
session-registry.sqlite-wal absent
session-registry.sqlite-shm absent
REGISTRY_FINGERPRINT_CMP_EXIT=0
```

The candidate’s own captured stdout had zero lines and stderr had 19 startup timing lines, including `publicGenerationPublished` and `collaborationSynchronized`. The scan for a warning or error naming journal or registry returned no match. Normal structured Host logs are sent to OTLP. The existing local VictoriaLogs query endpoint refused the connection (`curl: (7) Failed to connect to 127.0.0.1 port 9428 after 0 ms: Couldn't connect to server`, HTTP `000`). A full structured warning stream was not observable. This is a log-evidence gap, not an observed warning or a file-preservation failure.

On the fresh root used for observation 1, the registry and both side files were absent after start and stop. On the reused real root, the old file remained byte-for-byte and timestamp-for-timestamp identical, and the two side files stayed absent.

[before] · [after] · [candidate Host timing output] · [warning scan and collector refusal]

## Remaining evidence

- Active inventory while the owned Codex turn runs returned the same typed unavailable error on base and candidate. A successful nonempty active response is still unobserved.
- Endpoint discovery became unavailable after stop on both builds. A separately published unavailable Codex row before API teardown is still unobserved.
- The candidate debugger recorded no matching stop. Its skipped-condition warnings bound the negative claim. Other file APIs and child processes are outside the observation.
- Raw MCP HTTP serialization, a fixed-state byte comparison of complete inventory pages, and the structured Host warning stream are outside the retained evidence.
- Both exact Host processes exited 0 and the debug port was free when the fingerprints were taken. The Lead received the root hand-back before the offline comparison.
- After checking that the owned processes were gone and the fixtures were unused, removed the two verifier binary-copy directories and the three exact temporary LLDB fixtures. The commands, fingerprints, output and catalogue captures remain here. `df -h` rounded free space to 143 GiB before and after. The normal worktree Cargo target was retained.
