# Ninth requirement and items larger than the window

**OBSERVED — The bet loses as a guarantee.** A new recovery incident could open a replacement even after migration had used the previous slot. A bounded scoped read worked when only the old stream was stalled. A replacement could still reach the action's log cut and fail to show fresh text before its deadline if it replayed an old volatile backlog. A validated viewport anchor and a small urgent allowance improved the controlled results. When both attempts lost the route, the fixture still ended with an explicit read-only stale view. [Measurements](TABLES.md)

## Cases

**OBSERVED —** Both accepted Quinn Cubic replays matched the Round 3 phase CSVs byte for byte. The three quiche Cubic replays use the same engine, controller, profile and seeds. Timings and some phase outcomes varied. The table gives times after End in the added recovery runs. Zero means the device already held the action's cut. A dash means pending at the final cutoff. [Accepted binary replays](TABLES.md#accepted-binary-replays) · [All 20 natural policy runs](TABLES.md#natural-five-case-policy-comparison)

| Phone case | Accepted binary replay | What the added recovery actually did |
| --- | --- | --- |
| Quinn Cubic 29 | Fresh bottom in 576 ms and both action cuts observed. Earlier page and focus steps missed. | All four arms were already current at 576 ms. Both action cuts were in place at End. |
| Quinn Cubic 83 | Fresh bottom in 315 ms and both action cuts observed. Home and earlier page/focus steps missed. | All four arms were already current at 315 ms. Both action cuts were in place at End. |
| quiche Cubic 29 | Home completed. Bottom and shared action-log deadlines expired. | Scoped attempt expired. Explicit replacement retry brought fresh text at **28,630 ms**. The phone had the action cut at **16,422 ms** and the laptop already had it. The other policy runs were already current without an attempt. |
| quiche Cubic 83 | Home, bottom and shared action-log deadlines expired in the replay. | Scope plus retry and replacement plus retry both stayed stale. The phone got the action cut at **16,427 ms** and **16,121 ms**, respectively. Fresh text was still pending at **39,050 ms**. The laptop already had the cut. |
| quiche Cubic 181 | Home completed on replay. Bottom and shared action-log deadlines expired. | Auto chose replacement. The phone got the cut at **16,104 ms**. Fresh text was still pending after the explicit retry at **39,050 ms**. The other policy runs were already current without an attempt. |

**OBSERVED —** The added step starts after the original 8 s End window and the original action-log check, which can add 7 s. Each added attempt is bounded at **12 s**. The explicit retry follows the stale transition by 50 ms in the fixture. The readiness check requires a fresh post-End append and the actual action cut in both applied logs. It never resubmits the action. These durations are fixture settings. [Recovery state machine](code/src/ninth_recovery.rs)

### Home in flight after migration already used a replacement

**OBSERVED —** Both runs staged **4,096 B** of Home before End with slot 3 already selected after page migration. The hold is at decoded delivery. In the lane control it withholds just the old session stream. In the stronger control it withholds session data on that association, including a scoped replacement stream. Control and page transport still run. The two action cuts were already observed when End occurred. [Paired cases](TABLES.md#home-abandoned-after-an-earlier-page-replacement)

| Same forced boundary, separate policies | Quinn Cubic phone | quiche BBRv2 capped |
| --- | ---: | ---: |
| Old stream held, one scoped read | **9,668 ms** fresh, same association | **10,420 ms** fresh, same association |
| All old session lanes held, legacy slot rule | No fresh text. At **20 s**, slot 3 blocked the legacy replacement. | Same named stop at **20 s** |
| All old session lanes held, new replacement incident | **9,170 ms** fresh, slot 4 | **9,660 ms** fresh, slot 4 |
| All old session lanes held, try scope first | Stale at **20 s**, explicit retry fresh at **21,524 ms** | Stale at **20 s**, explicit retry fresh at **22,006 ms** |
| First attempt loses the phone route, route returns before retry | Stale at **20 s**, explicit retry fresh at **21,524 ms** | Stale at **20 s**, explicit retry fresh at **22,014 ms** |
| Both attempts lose the phone route | Read-only stale at **32,050 ms**, retry expired | Read-only stale at **32,050 ms**, retry expired |

**OBSERVED —** In the two-attempt fade control, both candidates timed out and the original attachment remained the known owner. The stale record preserves the verified log and text cuts and the known action outcome. It names the missing live target, ends the pending attempt, and exposes the retry state in the fixture. A scripted explicit retry succeeded when the fade cleared and could also fail under continued loss. **UNRESOLVED —** Native presentation of those states and input gating remain to be verified in the unchanged client. [Loss receipts](TABLES.md#first-attempt-and-retry-under-fades)

### Which part of recovery matters

**OBSERVED —** With a controlled 105 s volatile backlog and Home still in flight, replay and anchor used the same engine, waits, scope, and replacement mechanism. The anchor variant uses the already validated opening window as the current volatile viewport baseline, then appends new text. The durable log still advances contiguously from its prior applied cut. The five seeds' unconstrained quiche runs varied before End, so the controlled lag pair supplies the causal comparison. [Controlled backlog](TABLES.md#same-controlled-backlog-with-replay-or-a-validated-view-anchor)

| Stack | Replay from last volatile offset | Validated volatile anchor |
| --- | --- | --- |
| Quinn Cubic phone | Fresh text pending after both attempts at **32,050 ms**. Last applied offset **69,534**, target **70,298**. | First attempt recovered at **14,022 ms**. |
| quiche BBRv2 capped | First attempt recovered at **18,972 ms**. | First attempt recovered at **11,001 ms**. |

**OBSERVED —** In the additional Cubic phone repeats, the replay arm actually needed recovery three times. It got current once, after explicit retry, and stayed stale twice. The anchor arm needed recovery three times and got current on the first attempt in all three. Those three fresh-tail times were **20,859 / 21,177 / 21,335 ms** after End. The phone obtained the action cut at **16,099 / 16,387 / 16,085 ms**; the laptop had it at End. One other same-seed quiche run ended before End with raw **InvalidState**. Later diagnostic reruns completed. This is evidence about the controlled fixture and observed End attempts. It leaves the remote failure cause and native viewport completeness open. [Repetitions](TABLES.md#natural-replay-and-anchor-repetitions) · [Command failure](TABLES.md#producer-or-consumer-command-failures)

**OBSERVED —** In the withheld-retirement control the old association still carried **65,499 B** of logical bulk charge in Quinn and **65,536 B** in quiche at handover. It also retained its outstanding urgent charge. The old route stopped producing new data. The test held its retirement receipt until 20 s after End. Under the base urgent allowance, both needed a user retry. With a separate **1 KiB** urgent reserve available only to the selected recovery writer, both recovered on their first attempt. Bulk stayed at **64 KiB per device** or less. Dropping only the shared old-debt guard during the tail incident reached **65,573 B** on each library before its expected failure. This holds a known charge in the model; physical packet retirement across processes remains open. [Reserve and debt controls](TABLES.md#withheld-retirement-receipt-and-additional-urgent-allowance) · [Old-debt reds](TABLES.md#tail-scoped-removal-of-the-old-debt-guard)

| Held old debt | Original urgent room | Extra 1 KiB on selected recovery writer |
| --- | ---: | ---: |
| Quinn Cubic phone | Fresh on user retry at **23,608 ms** | Fresh on first attempt at **18,565 ms** |
| quiche BBRv2 capped | Fresh on user retry at **23,217 ms** | Fresh on first attempt at **11,001 ms**, before the retirement receipt |

**INFERRED —** Scope recovery to one incident. Make a usable same-association read eligible when control can carry it and the failure is localized. Keep space to open one replacement when the whole view stalls, even if a page repair previously used a replacement. Continue charging unresolved old debt and keep recovery room distinct from newly admitted history. A current viewport anchor needs verified coverage for what it presents. A partial tail suffix cannot promise reconstruction of all previously unseen open-turn output.

## Oversized-item results

**OBSERVED —** Tests used the same pinned, injected-clock Quinn and raw quiche builds. All four controllers ran the three item fixtures on the capped link, and both BBR-family builds also resumed all three on the phone profile. An independent 64 KiB application budget charged 37 B of framing per 4,096 B block. Both whole-item and prefix arms wrote verified blocks into a local spool. They differed in when that staging returned credit. [Full item matrix](TABLES.md#oversized-item-staging)

| Fixture | Whole-item release, all four controls | Prefix release | Reconnect cut and exact suffix |
| --- | --- | --- | --- |
| Tool result, **2,000,000 B** | At **61,440 B** staged, **61,995 B** charged and zero reports. Unpublished at 7 s. | Full exact bytes and valid UTF-8 in all four capped runs. | **16,384 B → 1,983,616 B** |
| Message, **300,000 B** | Same charged stop and zero publication. | Full exact bytes and valid UTF-8 in all four capped runs. | **16,384 B → 283,616 B** |
| Multi-byte text, **300,000 B** | Same charged stop and zero publication. | Full exact bytes and zero UTF-8 carry at completion in all four capped runs. | **4,096 B → 295,904 B**. First cut held two bytes of an incomplete scalar. |

**OBSERVED —** All **12 whole-item** controls stopped after 15 full blocks and had insufficient credit to admit the next framed block. All **12 uninterrupted staged-prefix** runs completed. All **18 resumed** runs validated the exact old spool and the exact suffix on a new QUIC association. Both corrupted-block input controls were rejected before writing bytes. A publisher became eligible only after complete validation. Some initially offered bytes lay past the saved cut and could be sent again after the old association was dropped. No already staged bytes were appended a second time. [Validation receipt](validation.log) · [Raw item cases](results/items)

**OBSERVED —** In the UTF-8 replay, byte **4,096** was the authenticated encoded checkpoint. Byte **4,094** was the decoded boundary. The two intervening bytes were part of a four-byte scalar. After syncing, reopening and checking the persisted prefix, the decoder recovered those two trailing bytes and completed the scalar from the new association's first block. The final spool matched the authoritative bytes. [Prefix decoder](code/src/item_stage.rs) · [Resume receipt](results/items/quiche-bbr2-phone-utf8-resume.csv)

**INFERRED —** Validate progress at the encoded block boundary against a trusted, immutable item and encoding manifest. The device can hold opaque or not-yet-decodable bytes outside the publication fence. Track decoded coverage independently when it is needed. A stock response that promises a complete message or tool part should continue serving a complete committed cut, or return a recoverable loading result for an unavailable range. It can retain the previous view while a plugin reports progress. Any incremental preview needs an explicit semantic contract. The experiment did not run stock paint or a compressed decoder.

## Added state

- **OBSERVED — Device recovery.** The target record is **48 B** of inline fields: End time, demand generation, minimum live offset, action-event cut, and the phone's two verified cuts at End. A stale view is **72 B** inline: demand, attachment, action and live targets, last verified durable and volatile cuts, stale and attempt-expiry times, missing-target reason, read-only flag and retry count. The two-device receipt times are observers and need not be retained on the wire. [Recovery model](code/src/ninth_recovery.rs)
- **INFERRED — Machine per device.** Reuse the selected attachment generation, retirement state and existing per-stream debts. An incident row can carry incident ordinal, candidate generation, deadline and outstanding recovery bytes as **four 8 B fields**, or **32 B** flat. Allow only one candidate/repair per incident. The tested mailbox already reserved **1,024 B unacked control per direction per association**, so two overlapping associations fit in **2,048 B per device per direction**. The stress arm used **1,024 B** of additional urgent data room for the selected recovery writer. History still had its original shared 64 KiB.
- **OBSERVED — Device per staged item.** The file-stage object is **40 B** inline including its file handle. The UTF-8 prefix decoder contributes **24 B** of that object, including up to three pending bytes. The fixture's manifest handle is **56 B** inline, with separate digest storage. It revalidates the file out to the supplied cut on reopen. It does not implement a crash-atomic manifest/cursor transaction. [Measured layout](results/item-layout.txt)
- **INFERRED — Device per page/item persistent estimate.** A page entry still owns demand and response attempt. An associated immutable item-stage row can carry item UUID (**16 B**), epoch, revision/cut, encoding, total bytes, verified staged offset and decoded offset (**six 8 B fields**), optional UTF-8 carry plus its length (**4 B**) and trusted manifest digest (**32 B**), totaling **100 B** flat. A per-block SHA-256 list costs **15,648 B** for 2,000,000 bytes or **2,368 B** for 300,000 bytes. Spool body bytes are separate. Derived decoder state can be reconstructed instead of persisted if the encoding supports it.

**OBSERVED —** Real encrypted packets came from Quinn 0.11.12/proto 0.11.19 and clock-injected raw quiche 0.30.1 in-process. The simulated phone path was 256 KiB/s with 150 ms each way and a 5% burst-loss target. Capped was 1 MiB/s with 25 ms each way and no imposed burst loss. The laptop used capped. Before the added incident, the copy used the accepted journey and controller settings. The combined-case holds and the fade intervals are explicit controls. [Trace and runner identities](TRACE.md) · [Clock and loss source](code/src/journey_wire.rs)

**UNRESOLVED —** Native stale-state and retry UX, live snapshot completeness for real open turns, actual retirement knowledge on a real network, durable spool metadata, and resumption inside a compressed representation all need separate proof.
