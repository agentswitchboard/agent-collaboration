# Every event kind the OpenCode screen handles (data.ts:743-1476, plus two handled outside the switch,
# plus the tui.* events handled in app.tsx). One row each.
# (group, event, saved?, what the screen does with it, verdict, stage, what the shim builds it from)
# verdict: emit = the shim sends it; no = we never send it; ask = owner's product choice
E = [
# --- connection
("Connection","server.connected","live","Must be first on every stream, or the screen drops the stream. Triggers the startup reads.","emit","S1","The shim itself, when the stream opens. Emitted today."),
# --- the assistant's reply: steps
("Reply","session.step.started","saved","Creates the assistant message. Every other reply event is dropped unless this came first.","emit","S1","The first item of an assistant group: group id becomes the message id; agent and model from the session. Emitted today with fixture values."),
("Reply","session.step.first-token","saved","Sets a timing field.","no","never","Not reported by the Router. Timing only."),
("Reply","session.step.streamed","saved","Sets a timing field.","no","never","Same."),
("Reply","session.step.ended","saved","Closes the message; sets finish, cost and tokens (drives the context-used figure).","emit","S1","The group's end: the turn ended or the next group began. Tokens from the usage reading. Emitted today with zeros."),
("Reply","session.step.failed","saved","Shows 'Error: …' on the message, or ' · interrupted' when the message text is exactly 'Step interrupted'.","emit","S1","A turn that ended failed or interrupted while this group was open."),
("Reply","session.retry.scheduled","saved","Shows 'Retrying in N s'.","no","later","Only if a harness reports retries; none does in the item today."),
# --- text
("Reply text","session.text.started","saved","Adds an empty text part.","emit","S1","An assistant Message item seen for the first time. Emitted today."),
("Reply text","session.text.delta","live","Appends to the last text part.","emit","S2","Live only: the new tail of the text since the last record. The Router sends the whole text so far; the shim subtracts."),
("Reply text","session.text.ended","saved","Replaces the last text part's text.","emit","S1","The Message item's latest text. Emitted today on every update."),
# --- thinking
("Thinking","session.reasoning.started","saved","Adds an empty thinking part.","emit","S1","A Thinking item seen for the first time."),
("Thinking","session.reasoning.delta","live","Appends to the open thinking part.","emit","S2","Live tail, as for text."),
("Thinking","session.reasoning.ended","saved","Sets the full text and closes the part.","emit","S1","The Thinking item when the next item of the group arrives or the group ends."),
# --- tools
("Tool","session.tool.input.started","saved","Creates the tool row with its name. The name picks the view (shell, patch, read, …).","emit","S1","A ToolCall item seen for the first time; name chosen from its action."),
("Tool","session.tool.input.delta","live","Appends raw input text while streaming.","no","never","OpenCode itself never sends it; we have no partial input."),
("Tool","session.tool.input.ended","saved","Sets the raw input text.","no","never","Optional; 'called' carries the input."),
("Tool","session.tool.called","saved","Marks the tool running, with its input fields.","emit","S1","The same item, once its action is known. Sent straight after input.started for a recorded item."),
("Tool","session.tool.progress","live","Replaces the tool's metadata while running. The stock views show no output while running.","ask","S2","'Output so far' has no place on the stock screen. Either drop it, or put it in metadata for a view of ours. Yours."),
("Tool","session.tool.success","saved","Completes the row with content (at least one line) and metadata. Ignored unless the row is running.","emit","S1","State Completed: output as content ('no output reported' when absent), files and exit code as metadata."),
("Tool","session.tool.failed","saved","Marks the row failed with an error.","emit","S1","State Failed or Declined, with the message."),
# --- turn boundaries
("Turn","session.execution.started","saved","Sets the session to 'running'. The only event that does.","emit","S2","Turn started. Today the shim sends session.status, which the screen ignores."),
("Turn","session.execution.succeeded","saved","Sets idle and adds the turn boundary marker.","emit","S1","Turn ended, completed."),
("Turn","session.execution.failed","saved","Idle, boundary marker with the error.","emit","S1","Turn ended, failed or lost."),
("Turn","session.execution.interrupted","saved","Idle, boundary marker 'interrupted'.","emit","S1","Turn ended, cancelled."),
# --- prompts waiting and delivered
("Prompts","session.inbox.enqueued","saved","Shows a user message row at once, as pending.","emit","S1","A User Message item. With a prompt sent from this TUI (M4), must carry the id the screen made. Emitted today."),
("Prompts","session.inbox.delivered","saved","Moves the row to the end and makes it permanent.","emit","S1","The same item, once the agent has it. Emitted today straight after enqueued."),
("Prompts","session.inbox.delivery.changed","saved","Switches a waiting prompt between steer and queue.","ask","M4","The Router cannot change a queued prompt. Proposed: never send."),
("Prompts","session.inbox.cancelled","saved","Removes a waiting prompt.","emit","M4","A queued prompt was cancelled or was never sent."),
# --- notices and other rows
("Rows","session.synthetic","saved","Adds a notice line (hidden when its description is empty).","emit","S1","Session Notice, SettingChange and Other items; assistant Other items. Emitted today for notices."),
("Rows","session.instructions.updated","saved","Adds a 'system' row.","no","never","OpenCode's own instruction files."),
("Rows","session.agent.selected","saved","Adds an 'agent switched' row and changes the footer.","ask","M4","A mode change, if agents are our modes."),
("Rows","session.model.selected","saved","Adds a 'model switched' row; then fetches that one message by id.","emit","M4","A model change as a typed fact. Today the item only has it as text."),
("Rows","session.moved","saved","Adds a 'location switched' row.","no","never","Sessions do not move."),
("Rows","session.shell.started","saved","Adds a user-shell row ('!' mode).","no","never","Not offered."),
("Rows","session.shell.ended","saved","Completes it.","no","never","Not offered."),
# --- compaction
("Compaction","session.compaction.started","saved","Shows a 'Compaction' divider with a spinner.","ask","later","The typed item has no compaction body. Claude reports compaction as a tool row today; Cursor and Antigravity report nothing. Either add a body to the item or show it as a notice."),
("Compaction","session.compaction.delta","live","Streams the summary.","ask","later","Same."),
("Compaction","session.compaction.ended","saved","Shows the summary.","ask","later","Same."),
("Compaction","session.compaction.failed","saved","Shows the failure.","ask","later","Same."),
# --- approvals and questions
("Approvals","permission.asked","live","Shows the approval prompt.","emit","S2","A pending approval this viewer may answer."),
("Approvals","permission.replied","live","Removes the prompt.","emit","S2","The approval was settled, by anyone."),
("Approvals","form.created","live","Shows a question (needs the event's location field).","emit","S2","A pending question."),
("Approvals","form.replied","live","Removes it.","emit","S2","Settled."),
("Approvals","form.cancelled","live","Removes it.","emit","S2","Withdrawn."),
# --- the session's own record
("Session","session.created","saved","Adds a session to the list. Marks its messages as already loaded.","emit","later","A child session appearing. Needs child sessions from the Router."),
("Session","session.deleted","saved","Drops the session.","no","never","Not offered."),
("Session","session.usage.updated","live","Sets the session's cost and token totals.","emit","S1","A session-scope usage reading."),
("Session","session.renamed","saved","Refetches and sets the title.","emit","S2","The Router's title changed."),
("Session","session.permissions","saved","Sets the session's permission rules.","no","never","OpenCode's rule list."),
("Session","session.metadata.updated","saved","Replaces free metadata.","no","never","Unused."),
("Session","session.archived","saved","Marks archived.","no","never","Not offered."),
("Session","session.unarchived","saved","Clears it.","no","never","Not offered."),
("Session","session.viewed","saved","Refetches session info.","no","never","Read markers are not shared."),
("Session","session.revert.staged","saved","Shows the undo banner.","no","never","Not offered."),
("Session","session.revert.cleared","saved","Clears it.","no","never","Not offered."),
("Session","session.revert.committed","saved","Drops rows after a message, comparing ids as text.","no","never","Not offered. This is the one place the screen orders by message id."),
# --- catalogs changed
("Catalogs","model.updated","live","Refetches the model list.","emit","M4","The harness's model or effort choices changed."),
("Catalogs","agent.updated","live","Refetches the agent list.","emit","M4","The harness's modes changed."),
("Catalogs","command.updated","live","Refetches commands.","emit","M4","The harness's commands changed."),
("Catalogs","skill.updated","live","Refetches skills.","emit","M4","The skills in scope changed."),
("Catalogs","provider.updated","live","Refetches providers.","no","never","One fixed provider per harness."),
("Catalogs","reference.updated","live","Refetches references.","no","never","Not offered."),
("Catalogs","integration.updated","live","Refetches integrations, models, providers, limits.","no","never","Not offered."),
("Catalogs","config.updated","live","Refetches config.","no","never","Our profile is fixed for a launch."),
("Catalogs","websearch.updated","live","Refetches web search providers.","no","never","Not offered."),
("Catalogs","mcp.status.changed","live","Refetches MCP servers.","no","later","Only if the Router reports the session's MCP servers."),
("Catalogs","mcp.resources.changed","live","Refetches MCP resources.","no","never","Not offered."),
("Catalogs","credential.updated","live","Refetches integrations.","no","never","Not offered."),
("Catalogs","credential.switched","live","Same.","no","never","Not offered."),
# --- workspace
("Workspace","project.updated","live","Replaces project info.","no","never","One fixed project per session."),
("Workspace","worktree.resolved","saved","Re-homes sessions to a project.","no","never","Not offered."),
("Workspace","vcs.branch.updated","live","Refetches the branch.","no","later","Only if the Router reports the branch."),
("Workspace","shell.created","live","Tracks a running OpenCode shell.","no","never","Not offered."),
("Workspace","shell.exited","live","Stops tracking it.","no","never","Not offered."),
("Workspace","shell.deleted","live","Same.","no","never","Not offered."),
# --- events that drive the screen itself (app.tsx:1337-1342)
("Screen","tui.toast.show","live","Shows a toast.","emit","S1","The shim's own warnings: connection lost, watch ended. Emitted today."),
("Screen","tui.command.execute","live","Runs any registered command as if the user chose it.","no","never","Not needed."),
("Screen","tui.prompt.append","live","Types text into the composer.","no","never","Not needed."),
("Screen","tui.session.select","live","Switches the open session.","no","never","Not needed."),
]
