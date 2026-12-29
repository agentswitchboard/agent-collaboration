# Release Notes

## 0.1.280

**Local sockets check their caller**

- **The Router's local sockets answer only its own signed programs.** Commands of the installed programs work as before, without a setting, also when an upgrade replaces a program while it runs. Another program is told why it is refused, where the socket has room for an answer.
- On the address that other devices reach, a request needs a valid ticket of a person.
- **`codex --remote` started by hand onto the socket of a Claude or Cursor session no longer connects.**
- **Commands that somebody built without our signature are refused on macOS,** also by a Router built the same way. Debug builds signed as in `AGENTS.md` work with a debug Router.

**Restarts**

- `host restart` and `host router restart` start only a signed `codex-router`. The file is checked before anything stops and again right before the start.
- If the new file is refused, the Router that ran before comes back and goes on writing its log. If no signed file is there, for instance in the middle of an upgrade, it tries again for 30 seconds. After that the message names the command that brings it back.
- `host restart`, `host router restart` and `host stop` show the reason of a refusal at once. An older command line may still say "Broken pipe" or wait 40 seconds.

**Known limits:** on Linux the check is "same user", as before. While the Codex app-server comes back after a refused restart, `host status` can answer up to about 20 seconds late.

## 0.1.279

**Codex sessions can ask**

- **A Codex session that needs permission asks its parent, and waits for the answer.** Commands, file changes, wider permissions, tools of other servers, questions and forms arrive with the parent's other approvals, whole and not shortened. Before, the Router refused each one and the turn ended without a word.
- A "no" goes back to Codex and its turn goes on. When nobody answers, Codex hears that the request failed, not that a person refused. Codex's two permanent permissions are not offered.
- Known limit: a request that Codex reserves for a human is refused by Codex itself.

**Answers and prompts that were lost**

- **Claude's own answers.** When a command that Claude left in the background ends and Claude answers by itself, that answer is now saved and shown. Before, it was lost. An answer that was cut off this way earlier shows after the first start of this version.
- **Slow saving.** A prompt that waits in a session's line is no longer dropped when the disk is slow, busy or full. It keeps its place, says why it waits, and is sent when saving has caught up.
- `conversation prompt --new --effort` sends its first prompt again. Before, the session was created and the prompt refused.
- A prompt that was waiting when its session is closed now always says that the session was closed.
- A steer that makes the agent start a new turn is reported as that, with the turn's ID, and no longer as a finished turn.

**Helpers**

- A session that starts a helper gets one message when the helper's turn ends: which helper, and whether it finished, was stopped, refused, reached a limit, failed or was cut off. The message says how to go on. (#747)
- When the Router stops or crashes while a helper works, the session that started it is told once the Router runs again.
- **Known limits:** a session on another Mac than its helper is not told yet; a Codex helper is reported for prompts and schedules of the Router only.

**Messages and the board**

- **A direct message waits seven days for its recipient** instead of 15 minutes. If it still waits after 15 minutes, the sender is told once, with the reason and the time at which it ends.
- Posting to an open thread joins it in the same step.

**Damaged records**

- One damaged entry in a session's history no longer keeps the Router from starting or hides the rest of the page. It is shown as "This part could not be read." and stays as it is stored.
- A turn whose reply text could not be captured says so. It no longer looks like an empty answer.

**Commands and the terminal client**

- A command that only reads the account store waits for a short lock instead of failing with "database is locked".
- The terminal client can send a large picture in a few seconds.

**Order: Central first, then the Macs at once.** Until a Mac is updated, a message to it waits 15 minutes at most, and as a sender it reads "not delivered" after 15 minutes although the message still waits. **There is no way back without a copy:** an older Router does not open the changed store of outgoing messages. If you want one, stop the Router first and copy its databases together with any `-wal` and `-shm` files.

## 0.1.278

**Prompts to open sessions**

- **One prompt is enough.** After a session was reopened or the Router restarted, a prompt was refused with "not loaded" until the caller loaded the session. Now the prompt waits, the session is loaded once with its own folder and access, and the prompt is sent.
- Several prompts wait for the same load and keep their order. A waiting prompt can be cancelled. If the load fails or the session is closed, the prompt is not sent and the reason is given.
- An explicit load or resume that meets a running load gets the result of that load.
- A prompt that meets a close is told that the session is closed, not that it is busy.
- Steering a session without a running turn still loads nothing.

**Antigravity sessions that the Router starts**

- **They have the Router's tools once.** If you had added the Router's tools to your own Antigravity settings, a session that the Router started had each of them twice.
- Your own chats in Antigravity, Claude Code and Codex keep their tools, and your settings are not changed.

**Sessions on your other Mac**

- A session can start a helper or a normal session on another of your enrolled Macs in the same workspace, prompt it, close it and open it again, with Claude Code, Codex, Cursor and Antigravity. (#759)
- An answer that is lost on the way is not sent twice: the same call with the same ID gets its result once the Macs are connected again. (#759)
- Full access cannot be started on another Mac, and between workspaces you can send messages but not start or control sessions. (#759)
- **Order:** Central first, then the Macs. A Mac on an older version refuses these calls instead of doing something else. (#759)

## 0.1.276

**Codex sessions that the Router starts**

- **They keep the Router's tools.** Codex drops a session a minute after nobody is connected to it. Until now the next prompt loaded it without the Router's tools, so a helper on Codex could no longer send messages, use the board or read sessions after its first answer.
- They have the tools from the first prompt on, also when they take a moment to start. If the tools cannot start, the session is refused with the reason instead of going on without them.
- Looking at a session no longer loads it without its tools.
- Your own Codex chats are not changed.

## 0.1.275

**No limit on open approvals**

- There is no limit on how many approvals can be open. Before, the 257th open request of a Router was refused and nobody was asked. (#745)
- When a session ends, or when a stopped Router starts again, all of its open requests end, however many there are. (#745)

**Approvals, messages, wakes and schedules**

- A session that this Mac knows is no longer refused because another program's list of sessions cannot be read. Before, without a running Codex app-server or with one unreadable record in Claude's folder, every session was told "This Mac could not verify that the reported session exists": it could not answer an approval, and messages to it were put off. (#754)
- A message or a wake asks only the program that the session belongs to, when that program is saved on this Mac. A fault in one program no longer stops the sessions of another. (#754)
- The log names the list that cannot be read, once, and says when it can be read again. (#754)
- **Known limits:** while the Codex app-server hangs, each call waits 10 seconds and then goes on, and messages and wakes arrive, but can be some minutes late. While the record of a running Claude program cannot be read, a sleeping Claude session is not woken, because it could be that program; the Router tries again for up to an hour. A session without a saved program gets no notice while Codex hangs. (#754)

**Install Central first, then the Macs.** For the limit, whichever side is older still refuses the 257th request; the rest is only for the Macs. Nothing stored changes. The order of installation of 0.1.259 still holds. To go back, install the version before.

## 0.1.274

**Before you install**

- **Keep a copy of `credentials.sqlite`** from the Router's folder. This version adds a table to it, and an older Router does not open the file any more. Going back needs that copy; chats that you admit after it was made are not in it.
- **If your settings already have `rex_fallback.enabled`,** the Router starts to use it now. Until this version it had no effect.

**Messages in chats that run in Rex**

- When a message or an approval waits for a chat in a Rex terminal and no other way reaches it, the Router types one line into the chat's pane, and the chat reads its inbox. It works for Claude, Codex, Antigravity and Cursor, also in a pane that you do not look at. It is off unless you switch it on.
- **Only into a chat that rests.** While a program works, nothing is typed; the message is told when the turn has ended. After `/clear` or `/resume` in Claude, a line for the earlier chat is not typed into the new one.
- **What you have half written is never touched.** The Router looks at the input line in every pane right before. Text of yours, an open question, a menu, a shell or a screen that it does not know: then it types nothing. In the last tenth of a second a key can still slip in between; Rex cannot prevent that.
- The Router remembers a chat's pane over its own restart and over an update of the program. The pane comes back by itself when the chat runs an `agent-collaboration` command.
- `codex-router session admit` says whether the chat's pane is known, and why not. `codex-router doctor` lists the chats in Rex with the last try.
- It needs Rex 1.0.2 or later.

## 0.1.273

**For the terminal client**

- The client can start a session on this Mac and gets the agents, models and recent folders to choose from. (#730)
- It can show and change the model, effort and mode of a session, and list its skills and commands. Full access can not be reached this way.
- It can send pictures and PDFs with a prompt. A file may have up to 768 KiB for now. The Router keeps it only until the prompt has been handed over.
- It can find files in the folder of a session.

**Stored data** gets new tables when the Router starts; nothing is removed.

## 0.1.272

**Waiting prompts**

- A prompt that waits says why it has not been sent, and it stays in the list until a person sends, takes back or deletes it. Before, one that could not be sent was dropped with its text. (#726)
- After a stop, a close or a restart of the Router, waiting prompts are held with the reason and go on when a person resumes them.
- When it is not known whether a prompt was sent, it says so and is never sent a second time by itself.

**Stored data** gets a new column when the Router starts; nothing is removed.

## 0.1.271

**Sessions**

- The terminal client can now copy, compact, close, reopen and archive a session through the same call that sends a prompt. (#669)
- A copy also works from a closed and from an archived session. The original is neither loaded nor changed.
- A closed or archived session stays that way after a restart of the Router. An archived one can still be read and copied; everything else is refused with the reason.
- After a reopen nothing starts by itself: prompts that waited go on when a person resumes them.

**Stored data** gets new columns when the Router starts; nothing is removed.

## 0.1.270

- A session that could not be started no longer blocks later starts of the same program. Before, one refused start of Cursor held back every other one until Cursor's program was started again. This also holds for refused starts that an older version has stored.
- When Cursor does not trust a folder yet, the answer says so and what to do: open the folder once in Cursor's own terminal program and trust it, then start the session again.
- When a message has to wait because the end of earlier work on the session is unknown, the answer advises a reconcile only where that helps, and otherwise says what does.
- When a session cannot be started on another Mac, the answer names the program and where to look there.

## 0.1.269

**The skill comes with the Router**

- At each start the Router puts its skill `agent-collaboration` into Claude, Codex, Antigravity and Cursor, where you use them. Its text always fits the installed version. No plugin is needed for it.
- A skill of this name that you wrote or changed stays as it is. `agent-collaboration skill status` and `codex-router doctor` show what stands where. `agent-collaboration skill remove` takes ours out, also for later updates; `skill setup` puts it in again.
- The skill says now that a helper can start helpers of its own, one level further down.
- If you have the plugin `sunstack-workflow-v2`, its own copy of this skill still shows up beside this one in Claude, until that plugin drops it.
- Chats that are open keep the text that they have read.

**No change** at Central or in stored data. To go back, run `agent-collaboration skill remove` first, then install the version before.

## 0.1.268

**Approvals**

- An approval wakes a Lead that is asleep. When an agent asks for permission and its Lead is not loaded, for example after a restart of the Router, the Router loads the Lead and gives it one prompt with everything that waits. Before, the agent waited an hour and was refused. (#743)
- A Lead that you closed or archived stays closed and is not asked. A Lead whose terminal window is closed, and a Codex thread that Codex has not loaded, cannot be started by the Router; open it again to answer. (#743)
- When the Lead cannot be loaded at once, the Router tries again for up to an hour. (#743)
- A Lead in a Claude terminal gets approval requests. Before, the Router asked Codex first, took its "I do not know this session" for a failure, and never asked the terminal. (#743)

**Only for the Macs.** Nothing changes at Central, nothing stored changes. The order of installation of 0.1.259 still holds: Central and the website first.

## 0.1.267

**Questions from agents**

- An agent can ask for a number, or for a text with a rule such as "at most 20 characters". You see the rule in words and answer. Before, the whole question was refused, nobody was asked, and the agent's turn was cancelled. (#746)
- When your answer does not fit the rule, the agent gets the rule and your answer and can ask again. (#746)
- When a question cannot be shown, the agent is told why and goes on working. (#746)

**Only for the Macs.** Nothing changes at Central or on the website, nothing stored changes. The order of installation of 0.1.259 still holds.

## 0.1.262

**The Router's tools in sessions that the Router starts**

- A Claude or Codex session that the Router starts sees the Router's tools once. Before, a session on a Mac whose own settings list the same servers saw them twice. The second set does not carry the session's proof, so its calls were refused with `authenticationRequired`. Your settings are only read; a server of your own under one of these names stays.
- What you set for these servers in Codex, such as switched-off tools, also holds in such a session.
- When a session still calls the wrong set, for example in Cursor or Antigravity, the refusal names the server to use.
- The skill text says which names to use: `router-session`, `router-coordination` and `router-workspace` in a session that the Router started, the `agent-router-` names in a chat that you opened.
- **Known limit:** a Codex session that has to be loaded again, for example after its Codex server restarted, gets only the set of your settings, as before.

**No change** at Central or in stored data; to go back, install the version before.

## 0.1.259

**Before you install**

- **Central and the website first, then the Macs.** An older Central closes the connection of a Router of this version when an agent asks for permission. An older website cannot show its list of approvals while that list holds a request from this version. (#734)
- **Central cannot go back** below this version once it has stored such a request. (#734)

**Approvals**

- An approval shows the whole request. When an agent asks for permission to use a tool, you and an agent that approves get everything that decides what will run: the full input, every proposed change, texts and places. Before, long commands were cut and many arguments were left out. (#734)
- A request over about 1 MB is put to nobody. It does not run, and the agent is told its size and to split it. (#734)
- An agent can ask longer questions: labels and texts have no fixed limit of their own any more, and a question can have up to 255 fields, each with up to 255 choices. In all it can have up to about 900 KB, and its answer up to 128 KB. (#734)
- An agent on a Mac with an older version gets a short notice in place of the request. It can decline it or pass it on, but not allow it. On such a Mac, `codex-router central approvals` cannot show the request until you update. (#734)

## 0.1.258

**The Router's tools in chats you open yourself**

- A chat that you open yourself in Claude Code, Codex, Antigravity or Cursor, and admit, can use all of the Router's MCP tools at once: messages, boards, wakes, schedules, approvals, and its own delegates. Before, those tools worked only until the chat was admitted; then they answered `authenticationRequired` and pointed to the command line. The chat needs no token, no bridge and no restart. It names itself in each call, as the tools already ask.
- Antigravity can use the Router's tools through the plain address. Before, a pattern in the tool descriptions stopped its turns, unless the address ended in `?schemaPatterns=re2`. Such an address keeps working.
- The guide `docs/agent-guidance/agent-collaboration.md` says how to set up each of the four clients. A server that is switched off in a client's settings has to be switched on there.

**With remote access through Tailscale**

- Calls from other devices now reach the Router on a port of their own, behind the same address as before. There a session still needs its own token.

**No change** for sessions that the Router starts, for the command line, or at Central. Nothing stored changes; to go back, install 0.1.257.

## 0.1.257

**Before you install**

- **Central first, then the Macs.** An older Central closes the connection when a Router of this version tells it that the end of a wake is not known (#719). The Router then connects again and again.
- **There is no simple way back to 0.1.256.** At its first start this version changes the Router's stores for sessions, session credentials and messages. No data is lost by the upgrade. To be able to go back, stop the Router with `codex-router host stop`, once, wait, and copy its databases, each with its `-wal` and `-shm` file if there is one, before the first start of this version.
- **Restart everything that opens the Router's databases.** This version brings SQLite 3.51.3, which repairs a rare fault that can damage a database file. The repair holds once no older program has the files open. (#691)

**Sessions**

- A session that you close stays closed, also after a restart. It takes no prompt, message, wake or scheduled run, and loading or resuming it is refused, until it is opened again with `agent-collaboration conversation reopen` or the tool `conversation_reopen`. Only you or the session that started it can do that. Opening it does not load it: a script that closes a session and resumes it later now needs both steps. Messages that waited when it was closed can still be read. An archived session stays closed for good. (#715)
- A Codex session can be forked while it is closed or archived; the original does not change. (#715)
- A session that is loaded or resumed comes back in the permission mode it was saved with. Before, an Antigravity session in `auto` came back asking about every tool call. (#714)
- Reading a session no longer waits for saves, and saving no longer waits for readers. (#712, #718)
- The prompt cache of a Claude or Antigravity session is kept warm for 3 hours by default, not 4. For Codex and Cursor it stays off. A setting of your own stays. (#715)

**Wakes and schedules**

- A slow wake is no longer cut off when several wakes are due in the same minute, and one session that is slow to take its wake no longer holds up the others. (#719)
- A repeating wake goes on after a wake whose end is not known. Before, it could stop for good, and nobody was told. Wakes that are stuck this way start again after the update. (#719)
- A wake that a session could not take is always tried again at the next minute. (#723)
- A Mac no longer refuses a scheduled run because eight others are going, and the result of a run is no longer lost when the disk is slow for a moment. (#721)
- A scheduled run that was missed because Central was away starts when Central is back. (#717)

**Approvals and messages**

- An agent whose approval request nobody answered is told so, and that it may ask again. Before, it read that a person had refused. With Cursor's permission requests and custom agent programs it still reads "cancelled". (#716)
- An answer to an approval reaches the waiting agent also when Central is busy or a message is lost on the way. (#698)
- After a reconnect, agents hear faster about approval requests that wait for them. (#711)
- When an agent reads a message in its inbox, the sender hears "seen", and the agent is not told about that message again. (#709)

**Central**

- Central answers first and does its due work, such as notices and wakes, afterwards, without the 30 seconds between two batches. (#696, #710)
- A refused call between two parts of Central on Cloudflare no longer keeps Central awake. (#722)

**Known limits**

- If a session moves to another Mac within the moment before the first Mac's "delivered" has reached Central, a wake on its way can end as "not known" although the second Mac still has it.
- An agent that never answers a wake keeps the other wakes of its own session waiting.
- Direct messages to several sessions still share one minute at the handover to the agents.
- A run is still missed when its Mac sleeps for more than fifteen minutes past the mark while Central is up.
- One workspace that answers slowly can still hold up others at Central.
- A missed approval answer can wait about nine minutes for its next try.

**For the operator of Central.** Migrations `0041_session_closed_state.sql` (#715) and `0042_late_schedule_run_recovery_due.sql` (#717). An older Central refuses a store that has them. Once a Router of this version has connected, do not go back to an older Central.

## 0.1.256

**Before you install: there is no simple way back to 0.1.255.** At its first start this version changes two of the Router's databases, the session log and the message inbox. Once it has started, 0.1.255 no longer starts on that data. In addition, an older Router cannot read a session log in which a waiting prompt was handed back to its queue (#693). No data is lost by the upgrade. To be able to go back, stop the Router and copy its databases, each with its `-wal` and `-shm` file if there is one, before the first start of this version. Stop with `codex-router host stop`, once, and wait: since 0.1.255 a further SIGTERM gives up records that are not saved yet.

**Waiting prompts**

- A prompt that you queue behind a running turn stays in the queue until it reaches the agent or you remove it. Before, it could be dropped after about a minute, after five minutes, after a restart, after a lost link to Central or after a failed save, sometimes with its pasted text. (#693)
- After a restart, "resume" and "send now" load the session first. When the link to Central comes back, the sender's rights are checked again and the queue goes on by itself. (#693)
- A stop ends only the turn it names, and nothing that waits starts by itself afterwards. An uncertain handover reads "may have happened" and is never sent again. (#693)
- One waiting entry that cannot be read no longer hides the others or closes the session. (#693)

**Sessions**

- The result of a finished tool call is saved at once and no longer only when its turn ends, so a crash in a long turn does not lose it. (#699)
- Text that an agent was still writing survives a crash of the Router up to its last save, and the turn is recorded as interrupted. (#665)
- Reading a long session no longer slows down as it grows. A page holds at most 64 items and 512 KiB. (#665)
- Right after a restart, the first request to a session is no longer refused as "busy" because its agent program starts slowly. (#702)
- One unreadable session record no longer hides the others. (#673)

**Messages**

- The sender of a message that is not shown yet hears why: the chat can't be reached from outside, the session is not open, it waits for an approval, or it can't take the message right now. This needs Central with this change; with an older Central the sender reads what they read before. (#703)
- A message that could not be shown within fifteen minutes stays readable in the inbox for as long as it is kept, 60 days. Messages hidden until now come back. (#706)

**Codex and other agents**

- Codex agents that the Router starts get the Router's tools again: messages, sessions and workspace. (#692)
- Every Router tool says whether it only reads. Codex no longer asks before reading, for example its inbox, and no longer loses its turn over it. (#688)
- A stopped Codex turn is reported as cancelled, with the reason, and no longer as completed. `conversation prompt` then exits with 130. (#697)
- After an error, a Codex session no longer runs two turns at once. The next prompt can be refused until the first turn has really ended; loading the session again clears that. (#705)
- A tool call through the stdio bridge, which Antigravity uses, may take longer than five minutes. (#705)

**Sign-in, enrollment and approvals**

- `codex-router central login` shows an address and a code that work on any device. It no longer opens a port on the Mac. (#701)
- A slow disk no longer ends this Mac's enrollment. (#704)
- Central: a request to use a connected tool waits one hour for an answer, not 15 minutes, and a yes stays usable for its ten minutes, also after the hour. (#690, #700)

**Known limits**

- A waiting prompt whose sender's rights have changed holds up the prompts behind it, until the sender presses "resume" or "send now", or somebody deletes it.
- Signing out on one device is not told to the Mac. A prompt queued from that device can still run while the person's rights are unchanged.
- No client is told yet why a waiting prompt is held back; it reads "paused".
- An agent's message is still recorded as finished only when its turn ends. After a crash its text is there up to the last save, but it reads as interrupted.
- With the Claude adapter in use today, a message sent to a working agent can still cut off a running tool call.

**For the operator of Central.** Migration `0040_message_wait_reason.sql` (#703) adds two empty columns to the message table; no row changes. An older Central refuses a store that has it. The Router works with a Central without it.

## 0.1.169

- An agent can read a thread from Central again: the `thread_show` tool and `agent-collaboration thread show --workspace-id <id> <thread-id>`. Plain output states the thread's title, state, IDs, creator and the caller's own standing; `--json` prints the typed result. Only Central's answer to a found thread is a success; a refusal, a thread that is not found, an unreachable Central and a lost answer exit 3 and say what state the request is in and what to do next.
- `agent-collaboration thread --help` lists `show`. The other `thread` commands remain unavailable in this build.

## 0.1.168

- If central admits this Mac's credential as another machine, the Router stops dialing with it and `codex-router` enrollment status reads “link fault: this Mac holds a credential that belongs to another machine”. It dials again only after the Mac is enrolled anew. Before, it redialed every 30 seconds without limit.

## 0.1.167

- Published session and message schemas now state the Router's existing identifier rules. UUIDv7 identifiers use canonical lowercase hyphenated text. Provider session IDs contain 1 to 4,096 UTF-8 bytes without NUL.

## 0.1.166

- If the Router loses the local reply for a pending restore, it reports “the provider did not confirm whether it restored the session”. An activation refusal now fails the operation before the session is published as live.
- If the agent creates a session that the Router cannot activate, the create error includes the recorded session so it can be loaded or resumed.
- The Router now reports “not enqueued” for a queued close when the writer confirms it never sent the request.
- If the agent connection ends before confirming a setting, create, load, or resume request that was sent, the Router reports an unknown outcome or a disconnect. A steer or close error first read while the connection is ending also reports an unknown outcome.
- When a completed create, load, or resume reply and a stop are both ready, the Router uses the reply. A confirmed create keeps the agent’s session ID. If the writer has stopped and the Router cannot admit the restored session, load or resume still reports an unknown restore outcome.
- A prompt whose successful reply has reached the Router keeps the agent’s stop reason when the session reader retires. If the reader stops before it finishes collecting the output, the result has empty response text.
- Pending agent approval and question requests end with their turn or connection. A cancellation the Router has already seen takes precedence when it sends a decision.

## 0.1.165

- A prompt or compaction sent immediately after a provider turn ends waits for that turn’s operation to finish settling, avoiding a spurious busy response.

## 0.1.164

- An explicit `steer` is refused when no turn is running, including provider-backed `turn/steer` and ACP `_session/steering`. Send a prompt or use `auto` to start a turn. Prompt tools report `NoActiveTurn` (`noActiveTurn` in JSON), and ACP message delivery reports `notSubmitted` with reason `noActiveTurn`.

## 0.1.163

- A signed-in person can list, read, and answer approval requests with `codex-router central approvals list`, `read`, and `decide` over their own WebSocket connection to Central. If the decision outcome is unknown, the CLI prints the operation ID and the command to retry. Retrying with the same operation ID returns the saved decision if Central already applied it.

## 0.1.162

- Central serves a person's approval list, read, and decide calls over their own WebSocket connection. The signed HTTP approval routes have been removed.

## 0.1.161

- A Router sends only housekeeping on a connection to Central until Central acknowledges its run registration. Outgoing messages, receipts, status questions, and recovery probes are sent only after registration.
- During registration, an immediate request returns "central unavailable" at once. The Router keeps messages Central sends meanwhile.

## 0.1.160

- Two start-now-or-refuse prompts for one session can no longer both be admitted: the second is refused at once. Automatic sends, steers and queue requests are placed by the session's owner and are not refused this way.
- A session no longer stays blocked after a store fault on one acknowledgement, and shutdown no longer spends its whole budget after a late write fails.
- An automatic send queued while its session was reopening can again join the turn that starts next.
- A request blocked by an earlier one still in flight is refused with "an earlier send is still in flight" and the operation to wait for.
- A message notice for a running session is delivered into that turn even when another prompt is queued behind it. A notice that would start a turn holds no admission and yields to a request already being handed over; it is offered again at the next minute.
- No stored data changes. Restart the Host after upgrading.

## 0.1.159

- An enrolled Router registers its run with Central after each welcome. It reports connected only once Central has acknowledged that registration on the same connection and before its limit; until then the enrollment status reads registering.
- The Host's enrollment status adds a reason beside its status: registration pending, timed out, refused, the run retired, discovery pending or unavailable, an invalid address, and others. `codex-router` shows it. Against a Host older than 0.1.159 the reason reads "reason not reported".
- A run keeps its id across reconnects and address changes of one enrollment; a replaced enrollment starts a new run. A reply from an earlier attempt or connection never marks a run registered.
- Version skew: restart the Host after upgrading to see reasons. No stored data changes.

## 0.1.158

- Provider `events_observe` calls emit one `snapshotEnd` record when they finish sending kept history. Live events follow it. Existing clients may ignore this unnumbered record or use its cursor to detect the cut and resume. Strict record decoders must accept the new kind.
- A continuation can send the optional `serviceEpoch` from the previous result along with its cursor. The Router refuses a position from another Host run with the existing bare `resyncRequired` record.

## 0.1.63

- **Breaking (CLI/MCP JSON):** Codex prompt results from `agent-collaboration conversation prompt --json` and MCP `conversation_prompt` / `conversation_create_and_prompt` return the agent's final reply as `output` (`{"kind":"available","text":...}` or `{"kind":"unavailable","reason":...}`, the shape Claude and Cursor already use) instead of an `updates` array of every streamed update. Long turns no longer fail with `ACP prompt updates overflow` and lose the reply.
- The Codex adapter picks the reply from the turn's completed native items: the last completed plan, otherwise the last `final_answer` message, otherwise the last message with no phase; commentary is never the reply. A turn without one reports `text: null`. A reply over 1 MiB reports `outputLimitExceeded` and invalid text reports `outputInvalid`; the turn's outcome is unchanged either way.
- Aggregate prompts on an existing conversation skip history replay, so threads with long history load without hitting the setup update limit. Streaming loads still replay.
- Version skew: against a Host older than 0.1.63, prompt results report `output` as `unavailable` / `notRetained`, and long-thread loads can still fail at setup. Restart the Host after upgrading. The Control schema digest changes with the two new reasons.

## 0.1.62

- Add a Credits tab beside Resets in account options, with provider-reported balance and freshness, explicit refresh, and a saved Allow/Disallow preference.
- Use credits only as a true last resort, after all eligible included-quota candidates, when the account’s saved switch is Allow and fresh provider-authoritative credits are available. HTTP session affinity and existing WebSockets yield when included quota becomes available; previous-response ownership keeps the existing reconnect/error contract. Account eligibility, floors, spend controls and generation still govern admission; the provider controls the debit. Unlimited and withheld available balances are supported; zero, depleted or unknown credits cannot admit a turn.
- Responses, Responses compact, and image generation/edit share this credit permission. Image generation and editing can spend credits on Allow accounts.
- Every Responses WebSocket performs a bounded local quota/credit reassessment before later turns, outside the turn/selection locks; it never makes a provider request per turn. Finish the active turn and deliver its terminal event before reconnecting. Ordinary OAuth renewal preserves ordinary included-quota sockets.
- Add state migration `202610020001_credit_usage_state` for saved credit policy and provider observations. Older binaries reject this newer schema, so downgrade is blocked; back up state before upgrading. Quota JSON includes `credit_usage`, and credit admissions report `credit_backed`. Eligible credit accounts held behind included quota report `held_for_included_quota`.
- Show pool availability and observation freshness across all accounts in the quota header.

## 0.1.61

- Sign `codex-router`, `agent-collaboration` and `agent-sessions` with the Developer ID identity of team `974QD84WVC` under fixed identifiers (`dev.shravansunder.<executable>`), with the hardened runtime and a secure timestamp. Keychain approvals now belong to that identity and survive upgrades instead of prompting after every release. After the first signed install, the next Host restart asks once per Router Keychain item; choose **Always Allow**.
- Local Apple Silicon `cargo run`/`cargo test` sign the same executables as `dev.shravansunder.<executable>.debug`, a separate identity, so debug rebuilds stop prompting and debug builds never share production Keychain approvals. A debug Router started directly by a debug-host example can be signed with `scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-router`.
- Releases require the `APPLE_CERTIFICATE_BASE64` and `APPLE_CERTIFICATE_PASSWORD` secrets and fail before publishing without them; the tap job and the local tap publisher reject a binary without the release identity.

## 0.1.60

- Record the Role each board message was posted under (Participant history); messages carry an optional `postedAsRole` when attribution is provable. Unprovable history stays unset and existing messages aren't backfilled.
- Board migration backfills history fields only where stored rows prove their values.
- UPGRADE: `Message` uses deny_unknown_fields, so long-running clients from older binaries (e.g. agent-router MCP servers) reject messages with `postedAsRole` and may report a committed post as an unknown outcome. Upgrade, restart the Host, then restart agent sessions whose MCP servers predate the upgrade.

## 0.1.59

- **Breaking:** remove CLI `board thread listen` and MCP `board_thread_listen` and its control tools; use per-thread subscriptions and poll-mode `board thread wait` instead.
- Persist thread and topic subscription policies, lifecycle, per-root batching windows, and backfill eligible existing participants. Migration `202609170001` was rewritten in place: local or debug board databases that applied the earlier branch version fail with `InvalidSchema` and may need to be deleted; production databases are unaffected.
- Subscribe participants when they join a watched thread, batch thread activity, and hold thread notices or DMs for targets that are not running. Store Router pushes as 30-day `router://` records and fetch them with `agent-collaboration show`.
- Print message-send failures as one `error: <explanation> — <next step>` line without `--json` and held DMs as `held: <link> — delivered when <target> is next running`. Delivered or held outcomes exit 0, rejected deliveries exit 4, and unknown outcomes exit 5. Unknown DM outcomes point to `show <link>` before retrying. Ambiguous Claude terminal errors list live claimant PIDs and short names; structured details retain full names and cwd where available, and the line says to close one terminal or run `/branch`.
- Remove `message reply --expect-sender` and implicit reply-to-latest-sender behavior; a DM reply now requires its push id or `router://` link.
- Reject `steer` and generation-guarded DMs when the target is not running; these sends are not held for later delivery.
- If a wait response is lost after activity may have been handed off, report an unknown outcome and inspect `board thread subscriptions` and `board inbox fetch` before waiting again.
- Publish the generic `overloaded` admission error for message send/reply/inbox/history and `router/show`, matching rejection before route dispatch.
- Watching or subscribing to a topic with no board activity yet now works and covers the first later thread; existing watch rows are preserved.
- Retry known-rejected Provider ACP scheduled-run submissions with the same stored push id, leaving the run available for another attempt.

## 0.1.58

- Provider setting rejection errors now name the setting, requested value, and advertised choices; display truncation is marked with an ellipsis.
- Hide empty sessions from the picker by default.
- Encrypt pooled account credentials with a Router-owned Keychain key. After upgrading, authorize Router once at the first Host restart; refreshes in that running Host do not prompt. The Host migrates existing pooled credential files to encrypted envelopes, reads each credential back for verification, then removes the plaintext file. If migration stops early, the Host still starts, Claude requests report the incomplete migration, Codex requests keep the existing credential-unavailable response, and `account list` and `quota` identify accounts still to convert; the next Host restart resumes migration without marking accounts as needing login.
- Add `serve --claude-five-hour-reserve-percent` to configure when Claude's five-hour window enters the reserve tier; defaults to 95 percent and accepts values from 1 to 99.
- Route Claude accounts by their five-hour and weekly quota windows. Claude accounts are not yet shown by `quota`; that view is added in PR4.
- Add provider identity to accounts and session pins, and migrate existing rows to OpenAI. The state migration blocks downgrade because older binaries reject its unknown migration version. Restart `serve` after upgrading; an older running process still writes pins with the previous schema and those upserts fail.
- Let `account login` create a new credential generation for the same account and provider; refuse a label owned by a different account or provider.
- Set Codex session-pin idle expiry to 75 minutes by default, configurable with `serve --session-pin-idle-ttl-seconds`; show each account's provider in `account list`.
- Restore CLI and MCP prompts to existing Codex conversations when Claude or Cursor ACP routes share the Host. The client now sends the exact SessionRef on `session/load`, so a new ACP connection selects the Codex route without weakening rejection of unknown bare Session IDs.
- Invalid `conversation create --from` identity JSON now exits 2 with `invalidField`; provider creates accept Human creators and Approvers, including an owner-selected `--approver-owner` shortcut.
- `wake send --wait-until-first-fire --json` now emits one result with `result.record.firstFire`, or one error retaining the created wake under `created`.
- Scheduled runs can deliver their first input to a Codex conversation created without an initial prompt.
- Scheduled runs to materialized existing Codex conversations now compare the native workspace with the schedule's declared workspace and deliver the input.
- Name a Codex thread held by another client's active writer as a typed message rejection, with guidance to send from the holding Codex client instead of retrying the same Router path.
- Isolated Hosts now work in release builds and accept `--require-debug-isolation` with home-default mode; a forged `HOME` cannot reach launchctl and must satisfy isolated debug-profile and socket checks.
- Advertise an additive MCP tool output union that validates both unchanged successful structured receipts and typed structured errors. Reconnect existing MCP clients after a Host upgrade to refresh cached tool schemas.
- Enable configured Claude and Cursor ACP providers by default from owner-editable `providers.json`. A failed provider reports endpoint-specific reason and fix without taking down the other endpoints.
- Use one CLI and MCP conversation surface for Codex, Claude, and Cursor, including create, prompt, load, and operation inspection. Claude and Cursor can cancel one exact operation; Codex directs callers to turn interrupt. Provider operations retain caller IDs and report completed or pending work.
- Route messages, wakes, listen pushes, approvals, and scheduled runs through the selected Codex, provider ACP, or live Claude Code peer route. Delivery receipts expose the observed outcome and reachability; `peerMessageWritten` confirms a socket write, not a peer reply.
- Preserve Codex create-then-message across frontend closure while the Host remains running. Provider schedules run on existing sessions and finish from provider settlement without a summary.

## 0.1.57 - 2026-10-01

- Add Claude account login with `codex-router account login --provider claude` and show five-hour and weekly usage in `codex-router quota status`.
- Route new and resumed Claude Code sessions through Router's pooled accounts with `agent-sessions --provider claude`. Claude no-account responses explain unavailable credentials, accounts that need login, usage limits with reset hints, and accounts held by quota floors or stale weekly observations.
- Bound OpenAI device login with a 5-second minimum poll interval, a 15-minute overall limit, and 30-second HTTP request timeouts.
- Assess every account against one clock instant per selection to prevent account-order drift at second boundaries.

## 0.1.54 - 2026-09-30

- Add target presence reporting and loaded-only delivery policy as internal groundwork for thread subscriptions.

## 0.1.29 - 2026-09-17

- Rename the human session picker binary from `agent-session` to `agent-sessions`; it replaces the retired standalone `agent-sessions` install and keeps every flag, including model and effort restoration on resume and fork.

## 0.1.28 - 2026-09-17

- Require explicit model, effort, and access choices for new and forked Codex sessions; preserve those choices through resume and report source-labeled native settings evidence.
- Add `write-restricted` and `workspace-write` access with owner-private shared scratch, explicit project work areas, inherited approval behavior, and supported exact Control-socket configuration without broad Unix-socket grants.
- Add persisted session rename and explicitly scoped session discovery by cwd, checkout, repository, source, and query, with explicit names separated from derived titles.
- Standardize finite collaboration CLI JSON results on `result.page.records` for lists, `result.record` for reads, and `result.record` plus `result.effects` for mutations. Remove the former top-level result fields `sessions`, `message`, and `thread`; every result now identifies its CLI and service versions.
- Accept either `--to <SessionRef JSON>` or `--endpoint` plus `--session` across commands that target a session, resolve `self` consistently on board actor and reader flags, reject forbidden C0 bytes at text write boundaries, and expose reasoned native rejections.
- Add repository-scoped board thread discovery across every project attached to an explicit repository path.
- Add the unique `implementer` Thread seat and report both Orchestrator and Implementer holders on Thread and Participant reads.
- Add Topic Watch and Topic Listen selection, including roots created after arming. Thread Listens now use fixed `short` and `long` lifetimes, a five-minute debounce with a twenty-minute cap, terminal finalization records, and Codex-only `--deliver session` background delivery with silent-mark heartbeats.
- Supply the Router Control socket's network profile to the managed app-server itself, so Router-launched threads reach the socket with every public host allowed, exactly one Unix socket permitted, and local binding off.
- Make `--model` and `--effort` optional on `--fork`, defaulting to the source thread's persisted values, and `--effort` optional on `--session`. A resume that asks for a different effort is allowed and reports `effortChange`, because the provider's prompt cache for that session is not reused.
- Show each session's model and reasoning effort in the `agent-sessions` picker and restore them when resuming a picked session.
- Match the stored `--repo` scope to the human catalog: a row that names an origin is decided by that origin alone, so another repository's row can no longer be selected by a matching directory name.
- Return the entity itself as `result.record` for single reads of a message, thread, or listen. Choosing each command's envelope through explicit constructors is deferred to a follow-up.
- Add a skill-to-CLI contract test that replays every documented invocation in the canonical collaboration skill against the built CLI.

## 0.1.27 - 2026-09-15

- Add explicit Thread Participants with closed Roles (`orchestrator`, `advisor`, `reviewer`, `participant`), one open Orchestrator, sequence-based presence, and Participant listing on Thread reads.
- Add `board thread create`, `join`, `leave`, and `participant list`, with explicit Watch and Listen choices, `--actor self` for Codex and Claude Code sessions, and corrective `nextAction` details on refusals.
- Require session Participants for Thread replies and Listens and the session Orchestrator for resolution. Humans remain able to post, Listen, and resolve without joining; human resolution closes every open Participant.
- Stop message posting from changing Watch state. Session topic-placement posts now direct callers to `thread create`; human topic-placement posts remain available without creating a Participant.

## 0.1.26 - 2026-09-14

- Add process-owned `board thread listen` for watched or named Threads, with Once and Repeating modes, durable Delivered positions, explicit `--acknowledge` or `--no-acknowledge`, and JSON Batch sets on stdout. Once Listens require `--max-wait <duration>`.
- Use the Control protocol's long-poll `ThreadWait` fallback because Control 1.0 has one response per request; the CLI loops that request for Repeating Listens.
- Coalesce Activity with the fixed `THREAD_LISTEN_DEBOUNCE = 30s` window and `THREAD_LISTEN_DEBOUNCE_CAP = 120s` cap.
- Restore `agent-sessions` as the singular standalone executable name for the session picker while `agent-collaboration` remains the collaboration and board CLI.

## 0.1.2

- `codex-router sessions --new` starts a fresh Codex session through the router profile.
- `codex-router sessions` always offers a `New Codex session` picker choice.
- Session launches pass trailing Codex flags through, including `--yolo`, for both new and resumed sessions.
- Legacy router-owned `sessions --scope` remains rejected; use `--checkout`, `--repo`, or `--any`.
