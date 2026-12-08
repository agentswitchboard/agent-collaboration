# Research frame: the same questions for every family (4 December 2026)

You are one of seven research helpers, each covering one family of systems. The Lead owns the conclusions; you bring evidence it can check. Read `BRIEF.md` beside this file first, all of it.

## The questions, for each system in your family

Answer only what a primary source supports. "Not found" with the query you ran is a valid and useful answer.

1. **Unit.** What is the thing being synced (bytes, screen state, events, rows, messages, objects), and what crosses the wire for one small change?
2. **Position and completeness.** How does a receiver name where it is (sequence, offset, token, version vector, byte count)? How does it know it has everything up to some point? What happens to positions when the sender restarts?
3. **Opening.** What is sent first when a client opens something, and how quickly can the person act? Snapshot, newest page, a log from the start?
4. **History.** How does older content load: on request, fetched ahead of the reader, streamed in the background, never? Newest first or oldest first? How is a gap in the middle represented?
5. **Live updates under loss.** How do live updates travel on a lossy or slow link: ordered and reliable, unreliable with repeats, newest-state-wins? What does one lost packet cost?
6. **Drop and resume.** After a dropped connection, how does it resume: from an exact position, by re-reading state, by replaying an unacknowledged tail? For how long is resume possible, and what happens after that?
7. **Priority and demand.** Does the receiver say what it is looking at? Who decides what is sent first, and where is that decided? How is starvation of the rest avoided? What happens to work for something that left the view?
8. **The person's own input.** How is input shown before the far side confirms it, how is it ordered against the far side's events, and how are repeats avoided?
9. **Many clients, many machines, a central service.** Can several devices watch or drive the same thing at once? Does each have its own position and view? What does a relay or central service carry and store, and what does it not see? Direct path or always relayed?
10. **What is stored where.** On the device, on the relay, on the machine. What survives a restart of each.
11. **Published numbers.** Measurements with their method. Mark advertised claims as advertised.
12. **Known failures.** Complaints, postmortems, issues, design regrets, things the builders say they got wrong.

Then, for your family as a whole:
- The two or three **ideas** in it that most apply to the problem in the brief, each with its source.
- The **strongest design in the family for a terrible link**, and what it costs.
- What in the family is **a dead end for us**, and why, with evidence.
- Anything the brief or the Lead's proposal has **wrong or missing**, with evidence.

## Method

- Breadth first: cover every system named for your family at least briefly before going deep on any. Then go deep on the three most relevant. Add systems the list missed and say why.
- Prefer primary sources: specifications, official documentation, source code, the builders' own talks and posts. Use DeepWiki `ask_wiki_question` for open-source repositories, then read the cited files. Use Perplexity and Tavily for the web, and open the page before quoting it.
- Labels on every claim: OBSERVED (you read the code line or ran it), SOURCE (quote plus URL), INFERRED (yours), UNRESOLVED. Keep quotes short and exact.
- Record every query verbatim and every null result.
- Queries may contain only public product, library and concept names.

## What to hand back

1. Write your ledger to `families/<your-family-name>.md` beside this file (use the shell: a heredoc or a short script). Structure: a table of the systems against the twelve questions with one-line answers and source links; then the deep sections for your three; then the four family-level answers; then queries and null results; then what you did not get to.
2. Send the Lead a message of at most 50 lines: the file path, the five findings that matter most for the brief's problem with their sources, and what you could not establish. If writing the file fails, say so and send the ledger as several messages of at most 55 lines each.
3. Budget about 50 minutes. If time runs short, finish the table for every system before deepening any.
