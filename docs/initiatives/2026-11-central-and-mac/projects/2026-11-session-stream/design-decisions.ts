import { defineChoice, defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    id: 'D1',
    title: 'The Router keeps its own log of the sessions it runs',
    statement: 'The Router keeps its own log of every session it runs, and that log is what readers read.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-26',
      source: {
        href: '../2026-11-sessions/session-persistence-requirements.html#r1-chosen',
        excerpt: 'You chose A on the question at the end of this page',
      },
    },
  }),



  defineRuling({
    id: 'D5',
    title: 'The first build changes nothing in the harness, its contract or the session machine',
    statement: 'The first build changes no harness, no part of the harness contract and nothing in the session\'s state machine; it adds two crates, changes the session-events crate, and changes two things in the Host: one arm of its adapter, and start-up passing the log\'s folder and the run\'s id to the hub.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'Two reviews found that carrying the agent\'s message through the controller beside its events needs an admission unit the code does not have: the reducer checks and publishes each fact on its own, so a message and its events can be split by a new turn or a full inbox. Recording what memory accepted needs none of that, and no longer waits for the controller to leave the Host.',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D6',
    title: 'A later reader is given what was shown',
    statement: 'A record stores its event as it was shown, and a later reader is given those events; nothing is decoded again when reading.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'Decoding the agent\'s messages again at read time needs the decoder\'s whole state and makes new random ids each time (provider_item_projection.rs:26 and 425 on main 0029bdf5b). Reading back what was shown needs none of that and gives the same ids.',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D7',
    title: 'Nothing waits for the log, and a log that cannot be written stops nothing',
    statement: 'No caller\'s answer and no live view waits for the log; when it cannot be written the session works on and the log records the gap when writing resumes.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'The agent did the work and keeps its own conversation; the log is the Router\'s account of it, and losing part of the account must cost only the account. Prompt, steer and restore read live state from memory, so the live view cannot stop either. The session database stays the one authority on whether an operation finished; the log settles none. Superseded in part on 6 December: the owner decided D28 (a lasting event is shown only after it is saved) and D38 (a forced save every 100 ms), so readers do wait for the log (D39).',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D8',
    title: 'Every piece is its own record and a log is one file, at first',
    statement: 'At first each agent message is its own record and a session\'s log is one file; joining text pieces, splitting a log into parts and compressing closed parts are added later, when measured sizes ask for them.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'The basic path (write the log, show the newest page, keep watching) works without any of the three, and each can be added later without changing a record already written or what a reader is promised. This applies the owner\'s rule of 20 November, no machinery before the basic path works. It changes the picture shown to the owner on 26 November, which joined pieces once per tick.',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D9',
    title: 'The session\'s row, its saved life and its operations are designed in the sessions project',
    statement: 'The session database\'s tables, a session\'s saved states and its operations are designed in the sessions project; this project only fixes how the log refers to a session.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'process',
      rationale: 'The owner\'s decisions on a session\'s identity, its start with Central and its row (sessions D24, D28, D46, D56) live in the sessions project. A second home for the same truth here would let the two drift. The store says what was received and tried; a saved fact in the log proves what was placed; the command owner reads both (Sol\'s kill test, 6 Dec). Revised 6 Dec: this sentence replaced "the log is not used to settle an operation after a crash", because the kill test showed that after a crash the log was needed to answer at 12 kill points; the decision itself is unchanged. Revised again 6 Dec: under the owner\'s D33 the receipts are events in the session\'s log; there is no separate receipts store, and the command owner reads the log alone.',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D10',
    title: 'Two new crates: the types and the log\'s files',
    statement: 'The record and read types are a crate of their own, the log\'s files are a second crate, and the hand-over and the per-session log writer live in the existing session-events crate.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'The daemon and every client need the types and nothing else. File handling changes for different reasons than the order of a session\'s facts. The event worker is already the one place where a session\'s published facts are accepted in order.',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D11',
    title: 'The in-memory history stays; reading by number is added beside it',
    statement: 'The in-memory history and today\'s attach stay exactly as they are; the past is read by number from the log through calls added beside attach, and the log is not put back into memory.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'The first version removed the in-memory history. The review listed its readers: prompt, compact and steer admission, restore baselines, the native and ACP interfaces and the collaboration service all read live state, skills and requests waiting on someone from it. Those are not display history and a page read from a file cannot give them. Adding beside costs nothing now and takes nothing away. The third review showed that putting a saved past back into live memory has no clean cut: a first attach that reads the file while a live batch arrives must either drop the batch or the past. So that is not done; filling attach from the log is a later deliverable if a screen needs it.',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineRuling({
    id: 'D12',
    title: 'Shown, then saved',
    statement: 'A record is appended right after its event is shown, by one writer per session and in the order shown; it is not saved first.',
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: 'The pages of 26 November said "log, then tell". Two reviews showed what that costs here: the task that applies a batch would have to write to disk between taking the batch and applying it, so the live view stands still behind a slow disk, and a batch written for a controller that was replaced during the write is in the file and never shown. Appending what was accepted, after it was accepted, makes the file a subset of what was shown, in the same order, and never delays anyone. What it gives up: after a kill the file can lack the last batch a client saw; the record of the next start says where the file stopped. Superseded on 6 December by D28: the owner decided that a lasting event reaches readers after it is saved (D39).',
      decidedOn: '2026-11-26',
      sourceKind: 'author',
    },
  }),
  defineChoice({
    id: 'D13',
    title: 'How a tool\'s action is typed',
    question: 'How is what a tool was asked to do typed in the item a client reads?',
    options: [
      { id: 'closed-set-and-other', title: 'A closed set of actions, and "other" with the raw input' },
      { id: 'raw-only', title: 'Only the raw input, as the agent sent it' },
      { id: 'typed-only', title: 'Only the typed actions; what is not recognised is dropped' },
    ],
    recommended: { option: 'closed-set-and-other', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: "No client should have to read an agent's own format, and nothing an agent reported should be hidden; the closed set gives the first and \"other\" with the raw input gives the second. Decided by the Lead on 26 November after the owner asked which of these were hard to undo and said: persistence is his, the rest the Lead may work on. Nothing stores this shape yet, one consumer reads it and has reviewed it three times, and the export is versioned, so changing it later costs days. The owner can overturn it on the page.",
      decidedOn: '2026-11-26',
      sourceKind: 'author',
      chosen: "closed-set-and-other",
      decision: "A tool's action is one of a closed set, or \"other\" carrying the raw input.",
    },
  }),
  defineChoice({
    id: 'D14',
    title: 'What a client gets for a kind it does not know',
    question: 'What does a client on an older version get for a kind of item or action it does not know?',
    options: [
      { id: 'router-falls-back', title: 'The Router falls back to "other", by the version the client asked for' },
      { id: 'client-accepts-unknown', title: 'The client\'s reader accepts what it does not know' },
      { id: 'version-refused', title: 'The version is refused until the client upgrades' },
    ],
    recommended: { option: 'router-falls-back', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: "Readers stay strict, as the read slice requires, and an older client keeps working with an honest generic row. The TUI's agent added the two safeguards: the fallback keeps id, place and group, and an unknown action falls back on its own. Decided by the Lead on 26 November after the owner asked which of these were hard to undo and said: persistence is his, the rest the Lead may work on. Nothing stores this shape yet, one consumer reads it and has reviewed it three times, and the export is versioned, so changing it later costs days. The owner can overturn it on the page.",
      decidedOn: '2026-11-26',
      sourceKind: 'author',
      chosen: "router-falls-back",
      decision: "The Router falls back to \"other\" for a kind a client's version does not know, keeping id, place and group.",
    },
  }),
  defineChoice({
    id: 'D15',
    title: 'Where an item sits',
    question: 'Where does an item sit in a session when it is updated after later items exist?',
    options: [
      { id: 'fixed-at-first-sight', title: 'Its place is fixed when it is first seen' },
      { id: 'where-it-last-changed', title: 'Its place is where it last changed, as today' },
      { id: 'client-sorts', title: 'No place; each client sorts' },
    ],
    recommended: { option: 'fixed-at-first-sight', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      rationale: "The read slice already requires it: a kept record must rebuild its item alone, at a place that does not change. That rule was set by the Lead on 22 November from the Phase 2 agent's answer; this choice applies it to the item.",
      decidedOn: '2026-11-26',
      sourceKind: 'contract',
      source: { href: "../2026-11-mac-side/del-11-read-slice.html#paging", excerpt: "where it sits in the transcript, which does not change when the item is updated" },
      chosen: "fixed-at-first-sight",
      decision: "An item's place is fixed when it is first seen.",
    },
  }),
  defineChoice({
    id: 'D16',
    title: 'Who names an item',
    question: 'Whose id does an item carry?',
    options: [
      { id: 'agent-id-where-safe', title: 'The agent\'s id where it is unique and stable; otherwise the Router\'s, kept' },
      { id: 'always-router', title: 'Always the Router\'s' },
      { id: 'always-agent', title: 'Always the agent\'s' },
      { id: 'router-id-agent-id-kept', title: 'Always the Router\'s own ordered id (UUIDv7); the agent\'s id, when it sends one, kept beside it' },
    ],
    recommended: { option: 'agent-id-where-safe', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-02',
      chosen: 'router-id-agent-id-kept',
      decision: "Every item carries the Router's own ordered id (a UUIDv7), which never changes. The agent's id, when it sends one, is kept beside it, unique in the session within its family (message ids, tool-call ids), and is what an approval is sent with and what a refill matches replayed items by.",
      source: { href: 'storage-options.html#D16-answer', excerpt: "yeah we can use the keep the prkovider id and still also hav eour own ordered uuidv7  no?", verbatim: true },
    },
  }),
  defineChoice({
    id: 'D17',
    title: 'How a session\'s kept view is stored on disk',
    question: 'How does the Router keep a session\'s current view on disk?',
    options: [
      { id: 'view-in-database', title: 'The view in a database, written in short batches by one writer' },
      { id: 'file-of-changes', title: 'A file of changes per session, rebuilt on open' },
      { id: 'both', title: 'Both, from the first day' },
    ],
    recommended: { option: 'view-in-database', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-26',
      source: { href: 'storage-what-the-router-keeps.html#your-answers', excerpt: "D17: the view in a database, written in short batches by one writer" },
      chosen: "view-in-database",
      decision: "The Router keeps a session's current view in a database, written in short batches by one writer.",
    },
  }),
  defineChoice({
    id: 'D18',
    title: 'Which history wins at a load',
    question: 'When a session is loaded and the agent replays its history, which history does a client read?',
    options: [
      { id: 'kept-view-stands', title: 'The Router\'s kept view while it is whole; the replay fills it only when there is none or it is in doubt' },
      { id: 'replay-replaces', title: 'The replay replaces the view at every load, as today' },
      { id: 'merge', title: 'The two are merged' },
    ],
    recommended: { option: 'kept-view-stands', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-26',
      chosen: 'kept-view-stands',
      decision: 'The Router\'s kept view while it is whole; the replay fills it only when there is none or it is in doubt',
      source: { href: 'storage-what-the-router-keeps.html#your-answers', excerpt: "D18: the Router's kept view while it is whole; the replay fills it only when there is none or it is in doubt" }
    },
  }),
  defineChoice({
    id: 'D19',
    title: 'The tables of the kept view',
    question: 'Are these the tables the Router keeps a session\'s view in?',
    options: [
      { id: 'three-tables', title: 'Three tables in the provider sessions database: views, items, and how each turn ended' },
      { id: 'turns-among-items', title: 'Two tables: a turn\'s ending is kept as a row among the items' },
      { id: 'change-them', title: 'Not these: change them as I comment' },
    ],
    recommended: { option: 'three-tables', by: { alias: 'mac-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-design-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-02',
      sourceKind: 'author',
      chosen: 'change-them',
      decision: 'Not these tables. The Router saves a numbered event log per session, with the view and the search derived from it (D26), so the kept-view tables are not built. The event log\'s tables are drawn in the program design and come to the owner there.',
      rationale: 'The owner asked on 2 December for an event-log based system (D26). The three kept-view tables answer a question that design no longer asks. Reopen if the owner reverses D26.',
    },
  }),
  defineChoice({
    id: 'D20',
    title: 'One definition of what an agent reported, or two',
    question: 'Should the Router\'s internal events and the published item share one definition of what an agent reported, or keep two with a translation between them?',
    options: [
      { id: 'one-definition', title: 'One shared definition: the harness builds the published message, tool call, plan or usage, and the session hub adds its place' },
      { id: 'two-definitions', title: 'Two definitions: the Router keeps its own versions and a translation step makes the published ones' },
    ],
    recommended: { option: 'one-definition', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-01',
      chosen: 'one-definition',
      decision: 'One shared definition: the harness builds the published message, tool call, plan or usage, and the session hub adds its place. It changes only what the harness hands to the hub; how the harness runs its agent, and how it and the agent keep their own state and session logs, stay as they are.',
      source: { href: 'specification.html#D20-answer', excerpt: "this is good but dotn interfere with the harness's operantions and how it store sits own itnernal state and sesion logs", verbatim: true },
    },
  }),
  defineRuling({
    id: 'D21',
    title: 'The first-generation log design is retired',
    statement: 'The per-session log design of 25 and 26 November (its rules R1 to R20, realizations M1 to M10, checks V1 to V10 and deliverables DEL-01, DEL-02 and DEL-05) is retired, because the owner chose to keep a session\'s view in a database (D17); the Router\'s own record that D1 asks for is that kept view.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-01',
      source: { href: 'specification.html#D21-answer', excerpt: 'yup', verbatim: true },
    },
  }),
  defineChoice({
    id: 'D22',
    title: 'How big one item may get',
    question: 'What are the size limits that keep every item inside one watch frame?',
    options: [
      { id: 'frame-512-item-384', title: 'Frames up to 512 KiB, items up to 384 KiB: finished output 64 KiB (first 48 and last 16), running output the latest 16 KiB, raw input 64 KiB, all diffs in one item together 192 KiB' },
      { id: 'frame-256-item-224', title: 'Frames up to 256 KiB, items up to 224 KiB: finished output 48 KiB, raw input 32 KiB, all diffs in one item together 128 KiB' },
    ],
    recommended: { option: 'frame-512-item-384', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-01',
      chosen: 'frame-512-item-384',
      decision: 'Frames up to 512 KiB, items up to 384 KiB: finished output 64 KiB (first 48 and last 16), running output the latest 16 KiB, raw input 64 KiB, all diffs in one item together 192 KiB.',
      source: { href: 'specification.html#D22-answer', excerpt: 'Frames up to 512 KiB, items up to 384 KiB (D22--frame-512-item-384), selected in the owner review of 1 December' },
    },
  }),
  defineChoice({
    id: 'D23',
    title: 'How long the Router keeps a session\'s view',
    question: 'When does the Router let go of a session\'s kept view to save space?',
    options: [
      { id: 'idle-60-days', title: 'After 60 days untouched; the session stays listed and its next load refills the view from the agent' },
      { id: 'keep-forever', title: 'Never; every view is kept until the session is deleted' },
      { id: 'total-size-cap', title: 'When all views together pass a size cap, the least recently used go first' },
      { id: 'wait-for-log-shipping', title: 'Not built now: when and how a view leaves this Mac is decided together with log shipping' },
    ],
    recommended: { option: 'idle-60-days', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-01',
      chosen: 'wait-for-log-shipping',
      decision: 'Nothing lets go of a kept view in M3 or M4. When and how a view leaves this Mac is decided together with log shipping. The owner leaned toward 60 days untouched when it is built.',
      source: { href: 'specification.html#D23-answer', excerpt: "we wont build pruning now, we gonna ahve to figure out the log shippping", verbatim: true },
    },
  }),
  defineChoice({
    id: 'D24',
    title: 'What makes a kept view in doubt',
    sources: [
      { href: 'storage-what-the-router-keeps.html#D18-answer', excerpt: 'hwko do we defien doubt?f', verbatim: true, shown: 'How do we define doubt?' },
      { href: 'specification.html#D24-answer', excerpt: "can we not keep a marker? isnt there a msarter veriosn to do this?  i feel like this is nto be best soluiton", verbatim: true, shown: "Can we not keep a marker? Isn't there a smarter version of this? I feel this is not the best solution." },
    ],
    question: 'You asked how we define doubt. When should the Router stop trusting a session\'s kept view and refill it from the agent?',
    options: [
      { id: 'three-triggers', title: 'Three triggers: a write to it failed, its write queue dropped changes, or at start a turn may have reached the agent with no ending recorded' },
      { id: 'any-unclean-stop', title: 'Any time the Router did not stop cleanly, every view is in doubt' },
      { id: 'log-number-is-the-marker', title: 'No separate doubt state: the log\'s last number is the marker, and a restart closes open turns and items as interrupted' },
      { id: 'saved-through-marker', title: 'A stamp and two small state machines: each batch also saves "saved through change N in this Router run"; turns go admitted, may have been sent, ended; items go opened, finished. A hole in the number, or at start a turn not ended or an item still opened from an earlier run, puts the view in doubt from that turn; the next open refills only the turns from there, or the whole view when they do not line up' },
    ],
    recommended: { option: 'log-number-is-the-marker', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-design-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-02',
      sourceKind: 'author',
      chosen: 'log-number-is-the-marker',
      decision: 'There is no separate doubt state. The last number in a session\'s log is the marker the owner asked for; at start every turn and item still open gets an "interrupted" event, and the next load fills only those interrupted turns from the agent\'s replay, never replacing anything saved.',
      rationale: 'With an event log (D26) the saved-through stamp, the failed-write detector and the dropped-changes detector have nothing left to detect: an event is in the log with its view and search, or it is not there at all. What remains of the question is what a restart does to open work, which rule R40 states. The owner asked for a marker on 1 December; this is that marker with nothing extra saved. Reopen if a refill cannot be matched turn by turn (assumption A13).',
    },
  }),
  defineChoice({
    id: 'D25',
    title: 'Where each part of the item is made',
    question: 'Which part of the Router makes each part of an item: what the agent reported, and where it sits?',
    options: [
      { id: 'harness-body-hub-place', title: 'The harness makes the body from the agent\'s messages; the session hub alone gives ids, places and reading positions' },
      { id: 'harness-makes-everything', title: 'The harness makes the whole item, place included, and the hub only stores it' },
      { id: 'translate-at-read', title: 'The hub keeps today\'s events and a translator builds items when a client reads' },
    ],
    recommended: { option: 'harness-body-hub-place', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-m4-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-01',
      sourceKind: 'author',
      chosen: 'harness-body-hub-place',
      decision: 'The harness makes the body from the agent\'s messages; the session hub alone gives ids, places and reading positions.',
      rationale: 'Agent knowledge stays in front of the harness trait, so a new harness only fills bodies. Places need to see every session event in order, which only the hub does; a harness sees only its own agent. Translating at read time keeps today\'s lossy events, so the detail would already be gone. Reopen if a harness ever needs to place items across sessions.',
    },
  }),
  defineChoice({
    id: 'D26',
    title: 'What the Router saves as its record of a session',
    question: 'What does the Router save as its own record of a session?',
    supersedes: 'D17',
    options: [
      { id: 'event-log-with-derived-view-and-search', title: 'A numbered event log per session in the database; the readable view and the search index are derived from it in the same save' },
      { id: 'latest-state-rows', title: 'Only each item\'s latest state, one row per item (D17, chosen on 26 November)' },
      { id: 'file-of-changes', title: 'A file of changes per session, rebuilt on open (the retired first design)' },
    ],
    recommended: { option: 'event-log-with-derived-view-and-search', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-02',
      chosen: 'event-log-with-derived-view-and-search',
      decision: 'The Router saves a numbered event log per session. The readable view and the search index are derived from the log, and readers stream it through the daemon, the gateway and the client.',
      source: { href: 'specification.html#D26-answer', excerpt: "what i wnate dis a event lgo base dsytem that ha smatrizlation for sreachinb.  must allow stremaign thourhg deamon gateway and clent (opencod etui) and shoud b efast.", verbatim: true, shown: 'What I wanted is an event-log based system that has materialization for searching. It must allow streaming through daemon, gateway and client (OpenCode TUI) and should be fast.' },
    },
  }),
  defineRuling({
    id: 'D27',
    title: 'Plain event bodies now, in a format that can take compression later',
    statement: 'Event bodies are saved as plain JSON now, and every saved event names its format version and its body encoding so a compressed encoding can be added later without rewriting what is already saved.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-02',
      source: { href: 'specification.html#D27-answer', excerpt: "we can leave plain row sif we can design a future forward ssytem.", verbatim: true, shown: 'We can leave plain rows if we can design a future-forward system.' },
    },
  }),
  defineChoice({
    id: 'D28',
    title: 'Whether a lasting event is saved before readers see it',
    question: 'Does a lasting event (an item opened or finished, a turn admitted or ended) reach readers before it is saved, or after?',
    options: [
      { id: 'saved-then-shown', title: 'Saved, then shown: readers only ever see events that are in the log' },
      { id: 'shown-then-saved', title: 'Shown, then saved: nothing waits for the disk, as the earlier design ruled (D7, D12)' },
    ],
    recommended: { option: 'saved-then-shown', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      chosen: 'saved-then-shown',
      decision: 'A lasting event reaches readers after it is saved. His reason: live text already streams.',
      source: {
        href: 'm3-whole.html#yours',
        excerpt: 'after is fine as we have streaming alreadyf',
        verbatim: true,
        shown: 'After is fine, as we have streaming already.'
      }
    },
  }),
  defineChoice({
    id: 'D29',
    title: 'How streaming text reaches a reader',
    question: 'How does text reach a reader while an item is still being written?',
    options: [
      { id: 'additions-live-only', title: 'Only the added text, sent at most about ten times a second and never saved; the finished item is saved whole' },
      { id: 'whole-item-each-change', title: 'The whole item again at every change, as the code does today' },
      { id: 'save-every-addition', title: 'Every addition saved as its own event' },
    ],
    recommended: { option: 'additions-live-only', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-design-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-02',
      sourceKind: 'author',
      chosen: 'additions-live-only',
      decision: 'Additions are sent live, at most about ten times a second, and the text so far is also saved in the log\'s in-progress row at intervals (R37, R46) (this replaces the \'never saved\' part of the option chosen on 2 Dec).',
      rationale: 'Today each piece from the agent resends the whole item (acp-client-runtime/src/provider_item_projection.rs:313-321 at 62286940b), so a reply of L bytes in k pieces costs each reader about L times k over 2. Pieces are small and frequent: measured on 26 November, Claude sent 47 a second at 23 bytes and Cursor 363 a second under 5 bytes (assumption A1). Additions cost about L. OpenCode does the same: additions are batched at 100 ms and are never saved (vendors/opencode packages/core/src/session/runner/publish-llm-event.ts:106 and packages/schema/src/session-event.ts:420 at 521ceac). Saving every addition would write hundreds of rows a second for text the finished item already holds. Reopen if a client must replay a turn piece by piece. Revised 6 Dec: the owner\'s requirement is that live text is saved while it streams, in batches every X ms (his words of 6 Dec, in handoffs/m3-m4-lead-notes/owner-words.md).',
    },
  }),
  defineRuling({
    id: 'D30',
    title: 'Session data flows one way, and only the Router writes',
    statement: 'Session data flows one way, from the Router through the daemon and the gateway to the client; only the Router writes it, and the daemon, the gateway and the client hold nothing that is not derived from what the Router sent, unless a measured performance problem requires otherwise.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-02',
      source: { href: 'transport.html#D30-answer', excerpt: "we shoukd ukse one way dataflows for this deamon system i think it owul dmaek sense unles stehr sperformance issue, the router writes", verbatim: true, shown: 'We should use one-way dataflows for this daemon system; I think it would make sense unless there is a performance issue. The Router writes.' },
    },
  }),
  defineChoice({
    id: 'D31',
    title: 'Which text can be searched',
    sources: [
      { href: 'specification.html#D31-source', excerpt: "for some thign slike search we car eabout user messages and assistant mesages.  but mayb ecerttin typte sof toosl but nto system emssages eytc right?", verbatim: true, shown: 'For something like search we care about user messages and assistant messages, but maybe certain types of tools, and not system messages, right?' },
    ],
    question: 'Which text in a session can be found by search?',
    options: [
      { id: 'messages-only', title: 'What the person typed and the agent\'s replies' },
      { id: 'messages-and-what-tools-were-asked', title: 'Those, plus what each tool was asked to do: the command a shell ran, the paths a file tool touched' },
      { id: 'messages-and-all-tool-text', title: 'Those, plus every tool\'s output as well' },
    ],
    recommended: { option: 'messages-and-what-tools-were-asked', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      chosen: 'messages-and-what-tools-were-asked',
      decision: 'Search covers what the person typed, the agent\'s replies, and what each tool was asked to do.',
      source: {
        href: 'm3-whole.html#yours',
        excerpt: 'this make sese to me',
        verbatim: true,
        shown: 'This makes sense to me.'
      }
    },
  }),
  defineChoice({
    id: 'D32',
    title: 'Where the session log lives',
    question: 'Does the session log (events, item index, frame index, search) get its own database file, apart from the session store\'s operations tables?',
    options: [
      { id: 'own-file', title: 'Its own database file, with its own single writer' },
      { id: 'same-file-one-connection', title: 'The session store\'s file and connection, with a prompt\'s writes going ahead of event saves' },
      { id: 'same-file-two-connections', title: 'The session store\'s file, on a second connection' },
    ],
    recommended: { option: 'own-file', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-02',
      chosen: 'own-file',
      decision: 'Its own database file, with its own single writer',
      source: {
        href: 'specification.html#D32',
        excerpt: 'Its own database file, with its own single writer'
      }
    },
  }),

  // ---- Owner questions of M4, 6 December (driving); asked on m4-driving.html#yours
  defineChoice({
    id: 'D33',
    responsibleLead: 'm3-m4-lead',
    title: 'Where a command\'s receipt lives',
    sources: [
      { href: 'm4-driving.html#yours-receipt', excerpt: 'Where a command\'s receipt lives (asked on 5 Dec, still open)' },
      { href: 'decision-where-a-requests-receipt-is-kept.html', excerpt: 'Where does the Router keep the receipt for a request about a session (a prompt, a steer, an interrupt, an answer): as an event in that session\'s own log, or in a separate operations table?' },
    ],
    question: 'Where does the Router keep a command\'s receipt? This was first asked on 5 December; Sol\'s kill test of 6 December is the new evidence; and an earlier agent decision (D9) places the Router\'s session tables with the Sessions project, so the store\'s home is the Initiative Lead\'s to name. Nothing lasting was studied as a baseline and is rejected: it cannot meet at most once.',
    options: [
      { id: 'event-in-the-log', title: 'An event in the session\'s log' },
      { id: 'private-rows-in-the-log-file', title: 'Private rows in the log\'s file, not part of the history' },
      { id: 'session-store-apart-from-the-log', title: 'The Router\'s session store, apart from the log, joined by the request id the log\'s events carry' },
    ],
    recommended: { option: 'session-store-apart-from-the-log', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'event-in-the-log',
      decision: 'The Router keeps a command\'s receipt as an event in the session\'s log. The cost shown on the option when he chose does not apply in the design that followed: receipt events are not messages and are not searchable (R36); an unauthorized refusal writes nothing.',
      source: { href: 'decisions.html#D33', excerpt: 'An event in the session\'s log (D33--event-in-the-log), selected in the owner review of 6 December' },
    },
  }),
  defineChoice({
    id: 'D35',
    responsibleLead: 'm3-m4-lead',
    title: 'A queued prompt after the Router restarts',
    sources: [
      { href: 'm4-driving.html#yours-restart', excerpt: 'A queued prompt after the Router restarts' },
    ],
    question: 'What happens to a prompt that was waiting in the queue when the Router restarts?',
    options: [
      { id: 'kept-and-paused', title: 'Kept, and paused until you act' },
      { id: 'dropped-and-told', title: 'Dropped, and you are told' },
      { id: 'runs-by-itself', title: 'Runs by itself' },
    ],
    recommended: { option: 'kept-and-paused', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'kept-and-paused',
      decision: 'A prompt waiting in the queue when the Router restarts is kept, and paused until you act.',
      source: { href: 'decisions.html#D35', excerpt: 'Kept, and paused until you act (D35--kept-and-paused), selected in the owner review of 6 December' },
    },
  }),
  defineChoice({
    id: 'D36',
    title: 'The Router keeps start, steer and auto distinct',
    sources: [
      { href: 'm4-driving.html#yours-enter', excerpt: 'What does Enter mean when you drive a session?' },
    ],
    question: 'Does the Router offer one verb for text that should act at once, or keep explicit start, explicit steer and auto as three?',
    options: [
      { id: 'three-distinct-verbs', title: 'Three distinct verbs' },
      { id: 'one-verb', title: 'One verb' },
    ],
    recommended: { option: 'three-distinct-verbs', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-design-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-06',
      sourceKind: 'author',
      chosen: 'three-distinct-verbs',
      decision: 'The Router offers three verbs and keeps them distinct: an explicit start (only if still idle as named), an explicit steer (only the named running turn; initiative D48 and harness-contract D83), and \'auto\' (start if idle, steer if running, what is current). Which one the TUI\'s Enter uses is daemon-gateway-tui D20.',
      rationale: 'What the TUI\'s Enter uses is the owner\'s choice in daemon-gateway-tui/D20; the Router keeps explicit and auto distinct (initiative D48, harness-contract D83). This was an owner question until 6 December; the Lead\'s round 12 decisions (tmp/2026-12-06-round12/DECISIONS.md, section E) made it a ruling after the independent review found it could not be chosen apart from D20.',
    },
  }),
  defineChoice({
    id: 'D37',
    responsibleLead: 'm3-m4-lead',
    title: 'The queue after you stop a turn',
    sources: [
      { href: 'm4-driving.html#interrupt', excerpt: 'After an interrupt the unchanged TUI keeps queued prompts parked' },
    ],
    question: 'After you stop a turn yourself, what happens to prompts waiting in the queue? Initiative D47 says the Router holds a queued prompt and sends it when the turn ends. It did not say what happens when you end the turn yourself. The unchanged TUI keeps the queue parked after an interrupt.',
    options: [
      { id: 'wait-until-you-send', title: 'They wait until you send: what the unchanged TUI itself does' },
      { id: 'next-one-runs', title: 'The next one runs: your earlier decision that the Router sends a queued prompt when the turn ends (initiative D47), read literally' },
    ],
    recommended: { option: 'wait-until-you-send', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'wait-until-you-send',
      decision: 'After you stop a turn yourself, the prompts waiting in the queue wait until you send, as the unchanged TUI does.',
      source: { href: 'decisions.html#D37', excerpt: 'They wait until you send: what the unchanged TUI itself does (D37--wait-until-you-send), selected in the owner review of 6 December' },
    },
  }),

  // ---- Owner question of M3, 6 December: how strong a save must be (apart from D28, which asks when a reader sees a lasting event)
  defineChoice({
    id: 'D38',
    title: 'How strong a save must be',
    sources: [
      { href: 'm3-whole.html#yours', excerpt: 'Ordinary save, then show (recommended); or forced save, batched every X ms, then show' },
    ],
    question: 'How strong must a save be?',
    options: [
      { id: 'ordinary-save', title: 'An ordinary save: survives the Router crashing; a power cut can lose the last moments (text in progress saved at intervals; in one run of a model, not the product: 0.13 to 0.14 ms typical, about 8 ms at the 99th, rare stalls of seconds)' },
      { id: 'forced-save-in-batches', title: 'A forced save, in batches every X ms: survives a power cut; every confirmed event waits for it (about 5 ms typically and about 25 ms at the 99th in one model run, with one wait of about 350 ms; not measured on the product) (proved by V35, a real power cut on a test machine)' },
    ],
    recommended: { option: 'ordinary-save', by: { alias: 'm3-design-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      chosen: 'forced-save-in-batches',
      decision: 'A forced save, batched every 100 ms; losing up to 100 ms of data is acceptable.',
      source: {
        href: 'm3-whole.html#yours',
        excerpt: 'i think  this is better every 100ms batched, and 100ms of data is fine to loose',
        verbatim: true,
        shown: 'I think this is better: every 100 ms, batched, and 100 ms of data is fine to lose.'
      }
    },
  }),

  // ---- Round 15, 6 December: the owner's D28 and D38, designed
  defineChoice({
    id: 'D39',
    title: 'What "saved" means under D28 and D38',
    question: 'Under the owner\'s D28 (saved, then shown) and D38 (a forced save in batches every 100 ms), when is a lasting event confirmed and shown?',
    options: [
      { id: 'confirmed-after-forced-batch', title: 'Only after the forced batch that holds it has succeeded' },
      { id: 'shown-after-ordinary-save-forced-later', title: 'After an ordinary save, with the force coming later' },
    ],
    recommended: { option: 'confirmed-after-forced-batch', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-m4-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-06',
      sourceKind: 'author',
      chosen: 'confirmed-after-forced-batch',
      decision: 'A lasting event is confirmed, and shown, only after the forced batch that holds it has succeeded. One forced batch holds the event, the session\'s head, the view row, the search entry and any removal of draft rows together. A power cut loses only work since the last forced batch: text in progress and events not yet confirmed. Nothing a reader was told is confirmed is ever lost, and no event number is ever reused. Live text still streams on its own path, before any save.',
      rationale: 'The option the owner chose in D38 says every confirmed event waits for the forced save. The Lead\'s first reading (show after an ordinary save, force later) was wrong and is not adopted: a power cut could roll back an event number a reader was shown and let a different event take it, which breaks R34 and R38 (Sol, round 72, section 1: tmp/2026-12-05-partner/sol/round72/FINDINGS.md, "commit=successful forced batch, atomic event/head/view/search/delete; add power cuts"). The first text of a message or part is held until its "opened" event is confirmed, at most one batch. The 100 ms is the target age of the oldest unforced work, measured and reported; under a disk stall it can be exceeded, recording falls behind, readers are told, and no new risky work is admitted (Sol, round 72, section 3).',
    },
  }),
  defineChoice({
    id: 'D40',
    title: 'Force now, or wait for the 100 ms tick',
    sources: [
      { href: 'm3-whole.html#yours', excerpt: 'A forced save in batches every X ms' },
    ],
    question: 'When a lasting event is waiting, does the Router force now or wait for the 100 ms tick? (This follows your D38: a forced save in batches every 100 ms.) A third policy, a 15 ms minimum gap between forces, saved a quarter to a third of the forces and added wait in a model; it is kept as a fallback if the disk is overloaded, not offered as a choice.',
    options: [
      { id: 'force-when-an-event-waits', title: 'Force as soon as a lasting event is waiting: at most one force in flight; whatever arrives meanwhile rides the next one; the 100 ms tick still sets the target age of unsaved text in progress. In a model, not the product (124 lasting events in 8 s with bursts, two repeats), a lasting event waited 8 to 11 ms typically, 11 to 17 ms at the 90th, 17 to 22 ms at the 99th, worst 44 ms, for about 18 to 20 forces a second. Pays: more forces to the disk when events come in bursts' },
      { id: 'only-on-the-tick', title: 'Only on the 100 ms tick (your words read literally): fewest forces, 10 a second in the model. Pays: a lasting event, and the first text of every message, waited 68 ms typically, about 100 ms at the 90th and about 111 ms at the 99th in the model, plus any stall' },
    ],
    recommended: { option: 'force-when-an-event-waits', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      chosen: 'force-when-an-event-waits',
      decision: 'Flush as soon as a lasting event is waiting. He accepted the recommendation and asked for the pros and cons, which the Lead gave him in chat; he may revisit. The 15 ms minimum gap named in the question is a candidate, not adopted; it would be proposed from measurement.',
      source: {
        href: 'm3-whole.html#yours',
        excerpt: 'so9unds good pros and cons?',
        verbatim: true,
        shown: 'Sounds good. Pros and cons?'
      }
    },
  }),
  defineChoice({
    id: 'D41',
    title: 'Is your 100 ms a target or a hard limit',
    sources: [
      { href: 'm3-whole.html#yours', excerpt: 'A forced save in batches every X ms' },
    ],
    question: 'Is your 100 ms (D38) a target or a hard limit? Clarification of 6 December, which the Lead will put to the owner: under the target, while recording is behind, a stop of the running turn is still accepted (it only reduces what can be lost), reading and "what happened" always answer, and an approval already waiting is answered through Central as before; a new turn, prompt, steer or queue change is refused, and a queued prompt waits until recording has caught up.',
    options: [
      { id: 'a-target-in-normal-running', title: 'A target in normal running: the age of the oldest unconfirmed work is measured and shown; when the disk falls behind, the Router says recording is behind, admits no new turn and accepts no new command for that session, and lets a turn that is already running finish; more than 100 ms of unconfirmed work can then be lost in a power cut, never anything confirmed' },
      { id: 'a-hard-limit', title: 'A hard limit: this design cannot give it (a running agent keeps producing while a disk stalls; the model saw drafts 240 to 350 ms old under every policy); it would need the Router to pause or cut the agent when the disk is late, which is new design and a different experience' },
    ],
    recommended: { option: 'a-target-in-normal-running', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      chosen: 'a-target-in-normal-running',
      decision: 'The 100 ms is a target in normal running, not a hard limit.',
      source: {
        href: 'm3-whole.html#yours',
        excerpt: 'target.',
        verbatim: true,
        shown: 'Target.'
      }
    },
  }),
  defineChoice({
    id: 'D42',
    responsibleLead: 'm3-m4-lead',
    title: 'Fork, rename and rewind from the TUI',
    question: 'Should the TUI expose fork, rename and rewind in M4, or later in the TUI-actions stub?',
    options: [
      { id: 'later-tui-actions-stub', title: 'Later, in the TUI-actions stub' },
      { id: 'in-m4', title: 'In M4' },
    ],
    recommended: { option: 'later-tui-actions-stub', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'in-m4',
      decision: 'Fork and rename are in M4. Rewind was moved to a later milestone by the owner on 6 December (daemon-gateway-tui D28).',
      source: { href: 'decisions.html#D42', excerpt: 'In M4 (D42--in-m4), selected in the owner review of 6 December' },
    },
    sources: [
      { href: 'm4-driving.html#yours-actions', excerpt: 'Fork, rename and rewind: in M4 or later?' },
      { href: '../2026-11-harness-contract/index.html#D85', excerpt: 'Earlier wish for fork, rename and rewind; not a milestone assignment.' },
      { href: '../../handoffs/m3-m4-lead-notes/owner-words.md', excerpt: 't5ui commadn s i need to actualy use thte tui, so it need sto be fucntional', verbatim: true, shown: 'TUI commands: I need to actually use the TUI, so it needs to be functional.' },
      { href: '../../handoffs/m3-m4-lead-notes/owner-words.md', excerpt: 'rewind is less important than fork and renam and others, so you can puksht aht to alte rlmielstone', verbatim: true, shown: 'Rewind is less important than fork and rename and others, so you can push that to a later milestone.' },
    ],
  }),

  // ---- Round 20, 6 December: who may read and drive (owner-approved through the Initiative Lead), and the owner's idea for a user message's id
  defineRuling({
    id: 'D43',
    title: 'Who may read and drive a session: workspace membership and named permissions, from day one',
    statement: 'One authorization model from the start: workspace membership plus named permissions, read_sessions in M3 and drive_sessions in M4; every session header row holds the session\'s workspace_id, bound by Central at registration, and a local-only session with none is invisible to any remote ticket; every read call is allowed only for sessions in the verified caller\'s readable workspaces and refuses anything else with no hint that the session exists; search filters by the caller\'s readable workspace ids, with room for per-session grants later; a revocation pushed by Central ends that caller\'s follows at once and stale tickets are refused; who may drive is drive_sessions for the session\'s workspace, checked at admission and again at effect. The shortcut "in M3 the reader is you alone" is gone. Built on initiative D116, D123 and D92 and workspace-collaboration D8.',
    sources: [
      { href: '../../handoffs/m3-m4-lead-notes/FROM-INITIATIVE-LEAD-WORKSPACE-TICKET-SEAM.md', excerpt: 'Workspace membership (`workspace_members`) + `D123` concrete `WorkspacePermission` capabilities (`read_sessions` in M3, `drive_sessions` in M4) is the **single authorization model from day one**' },
    ],
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      source: { href: '../../handoffs/m3-m4-lead-notes/FROM-INITIATIVE-LEAD-WORKSPACE-TICKET-SEAM.md', excerpt: 'yes to 1, it does look like it alines', verbatim: true, shown: 'Yes to 1; it does look like it aligns.' },
    },
  }),
  defineChoice({
    id: 'D44',
    title: 'Who makes a user message\'s id',
    sources: [
      { href: '../../handoffs/m3-m4-lead-notes/owner-words.md', excerpt: 'ok i don know if it shokud b eliek thi sfor user messages, why ckant the client creaqt uuidv7 and send it to us so it keeps cache so when soemthing is down it can keep wmessages and correaltion? until synce din alog?', verbatim: true, shown: 'OK, I don\'t know if it should be like this for user messages. Why can\'t the client create the UUIDv7 and send it to us, so it keeps a cache, so when something is down it can keep messages and correlation, until synced in a log?' },
    ],
    question: 'Who makes a user message\'s id? (The Lead changed the recommendation to the Router making it before the owner answered.)',
    options: [
      { id: 'your-mac-makes-it', title: 'Your Mac makes it and keeps the message until the Router has it (your idea)' },
      { id: 'the-router-makes-it', title: 'As designed before: the Router makes it; a prompt typed while the link is down is refused' },
    ],
    recommended: { option: 'the-router-makes-it', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-06',
      chosen: 'the-router-makes-it',
      decision: 'The Router makes a user message\'s id; his Mac makes the send id, as designed before; no outbox in M4.',
      source: {
        href: '../../handoffs/m3-m4-lead-notes/owner-words.md',
        excerpt: 'yes make sensese',
        verbatim: true,
        shown: 'Yes, makes sense.'
      }
    },
  }),
  defineChoice({
    id: 'D45',
    title: 'A prompt that could not be sent, when things are back',
    sources: [
      { href: '../../handoffs/m3-m4-lead-notes/owner-words.md', excerpt: 'ok i don know if it shokud b eliek thi sfor user messages, why ckant the client creaqt uuidv7 and send it to us so it keeps cache so when soemthing is down it can keep wmessages and correaltion? until synce din alog?', verbatim: true, shown: 'OK, I don\'t know if it should be like this for user messages. Why can\'t the client create the UUIDv7 and send it to us, so it keeps a cache, so when something is down it can keep messages and correlation, until synced in a log?' },
    ],
    question: 'A prompt that could not be sent when you pressed Enter: what happens when things are back?',
    options: [
      { id: 'waits-shown-as-not-sent', title: 'It waits, shown as not sent; you press send again (a prompt arriving late can land in a session that has moved on)' },
      { id: 'sends-by-itself-within-a-window', title: 'It sends by itself if things are back within a short window you set' },
      { id: 'not-applicable', title: 'Not applicable: with D44 as the Router making the id, a prompt typed while the link is down is refused, so nothing waits on your Mac to be sent' },
    ],
    recommended: { option: 'waits-shown-as-not-sent', by: { alias: 'm3-m4-lead', role: 'lead' } },
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-m4-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-06',
      sourceKind: 'author',
      chosen: 'not-applicable',
      decision: 'Not applicable: D44 keeps the design as it was (the Router makes a user message\'s id; no outbox in M4), so a prompt typed while the link is down is refused and nothing waits to be sent later.',
      rationale: 'This question existed only for the client-made id and its outbox. The owner answered D44 at 19:47 on 6 December ("yes make sensese", owner-words.md) to the Lead\'s recommendation to keep the design as it was, in which this question falls away.',
    },
  }),

  // ---- Round 23, 6 December: the stop when the disk cannot write at all
  defineChoice({
    id: 'D46',
    title: 'If the disk cannot write, is a stop still sent once?',
    sources: [
      { href: 'm4-driving.html#yours-disk-stop', excerpt: 'If the disk cannot write, is a stop still sent once?' },
    ],
    question: 'If the disk cannot write, is a stop still sent once?',
    options: [
      { id: 'send-the-stop-once', title: 'Send the stop once' },
      { id: 'send-nothing-the-disk-cannot-record', title: 'Send nothing the disk cannot record' },
    ],
    recommended: { option: 'send-the-stop-once', by: { alias: 'm3-m4-lead', role: 'lead' } },
    responsibleLead: 'm3-m4-lead',
    authority: { state: 'owner-open' },
  }),

  // ---- Round 26, 6 December (Z9): what is cut when text or metadata would push an item over its limit, under D22
  defineRuling({
    id: 'D47',
    title: 'What is cut when a message\'s text or an item\'s metadata would exceed the item limit',
    statement: 'Under D22 (an item at most 384 KiB encoded): a message\'s or a thinking part\'s text is at most 320 KiB per item, the first 256 KiB and the last 64 KiB, marked cut with the full size; within the 64 KiB left for metadata a title is at most 1 KiB, a shell command as shown at most 16 KiB, and file locations are kept in the agent\'s order while they fit, each path at most 4 KiB, the rest counted ("and N more"); every cap is measured on the encoded part; an item that would still encode over the limit is replaced by a notice item that keeps its id, place, kind and full size; what is cut is cut in the Router\'s log and search too, and changing the numbers later does not bring back what was already cut; the agent\'s own history still holds the whole. This is the Lead\'s decision, not D22\'s.',
    responsibleLead: 'm3-m4-lead',
    authority: {
      state: 'agent-decided',
      by: { alias: 'm3-m4-lead', role: 'lead' },
      weight: 'design',
      decidedOn: '2026-12-06',
      sourceKind: 'author',
      rationale: 'D22 (the owner\'s) fixes the item at 384 KiB encoded and the caps for a tool\'s output, raw input and diffs, but names no cap for a message\'s own text or for an item\'s metadata; R32 already says every item fits and every cut says so. 320 KiB is the sum of D22\'s three tool caps, so every kind of item has the same content budget and the same 64 KiB left for everything else. The owner can change the numbers: they are a two-way door, because the format carries a cut marker with the full size either way. A plain string cannot say it was cut, so text that can be cut is a bounded-text type (DEL-11\'s issue sizes-for-cut-text-and-cut-diffs). The draft journal\'s cut (R46) follows R32 unchanged. From the Lead\'s round 26 decision Z9 (tmp/2026-12-06-round26/DECISIONS.md), on the M3 Lead\'s question about DEL-12.',
    },
  }),
];
