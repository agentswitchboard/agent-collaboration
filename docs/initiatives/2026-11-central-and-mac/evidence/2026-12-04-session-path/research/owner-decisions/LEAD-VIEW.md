# The owner's decisions, examined by the Lead

Written 4 Dec 2026 at 20:12 ET, before asking the challenger for its view of the same decisions. The owner asked for this: "You should probably validate my decisions too, with Sol and your own thinking." For each: what supports it, what it costs and who pays, the assumption it leans on, the cheapest check, and my view.

## 1. Our own deltas cross the link; the shim converts next to OpenCode
- Supports it: machines and the Router stay free of OpenCode's version and format; one format serves Claude, Codex and Cursor sessions; converting one update costs 0.3 to 4 millionths of a second (measured, shim benchmark); tonight's probes show OpenCode's own event contract is fragile (a repeat doubles text, a late piece lands in the wrong part), so ordering and dropping repeats have to happen before OpenCode's format anyway, and our own format with positions is where that is possible.
- Costs: the shim has to stand in for a whole OpenCode server towards the client (the surface map counted 173 routes), and every OpenCode client update can break it. We pay, at each upgrade. Features our items cannot express degrade silently: today "viewed" never fires, turn status events do nothing, the goal request is answered "unavailable".
- Leans on: our item model being able to express everything the client's screen needs.
- Cheapest check: a conformance run per client version: the same made-up session through a stock OpenCode server and through our shim, screens compared. Not built.
- My view: right. The upkeep is real and needs that conformance run to stay honest.

## 2. The shim hides a dropped link and catches up; our plugin tells the person
- Supports it: measured with the real client: hidden, all 80 loaded rows and the scroll place were kept at 3, 30 and 120 s; shown, 62 rows were lost and 29 calls were made on return. A plugin status line worked in that test.
- Costs: the client believes it is connected, so everything it only refreshes on reconnect (permission and form lists) must be pushed by us on return. Prompts and interrupts made during the drop are held by the shim: tonight's probes show a held prompt reply blocks every later prompt with no time limit, and a held interrupt can hit a newer turn. So the shim must answer at once and say truthfully "not delivered yet", and must refuse or bind a stale interrupt. If the plugin does not load, a hidden outage is invisible: frozen text and a turning spinner.
- Leans on: our plugin loading under the app's real launch and in a signed build. Not shown yet: the app's launch passes no plugins today.
- Cheapest check: load the status plugin through the app's own launch path, signed.
- Also open: how long to hide. After hours away a re-read may be the right thing, and the client's own reconnect is the only thing that does one today.
- My view: right, on the evidence. The plugin loading is the first thing to prove, and "what happens to actions made while hidden" needs explicit rules.

## 3. Central introduces; sessions go direct; Central is a separate connection for other messages such as approvals
- Supports it: session text stays between the device and the machine; no extra hop on live text; a session already running does not need Central.
- Costs and risks:
  - Reaching a machine from a phone. A direct path is not always possible: behind some carrier address translation, or where UDP is blocked, two ends cannot reach each other without a packet relay. The handshake is out of scope here, but whoever designs it will need a fallback that forwards packets it cannot read, or accept "no session on that network". STUN finds a path only when the address translation allows one (to check against sources).
  - Two machines, one phone link: nothing sees both connections, so the gateway on the phone has to share the link out. Being tested.
  - Approvals through Central carry content. An approval names a command or a file. If that travels through Central in the clear, a slice of session content does pass through Central after all. Either it is sealed end to end, or Central is allowed to read approvals.
  - The same approval could arrive both in the session and through Central: one id, answered once, and only the Router's answer counts.
- Leans on: direct QUIC being reachable on the networks you use.
- Cheapest check: from a phone on cellular and on one restrictive Wi-Fi, try to establish direct QUIC to a home machine with the chosen handshake; count successes.
- My view: right as the rule for the session's path. The reachability fallback and what an approval through Central contains are the two things to settle on purpose.

## 4. The Router saves a numbered event log per session with the view derived from it (2 December; reopened 4 December)
- Under test now against latest-state rows and a folded log. My prediction, written before the run: the log stays.

## 5. Data flows one way and only the Router writes
- Supports it: one source of truth; a device copy is only ever derived.
- Costs: the person's own prompt is shown on the device before the Router has it. That is a pending command, not a write to the record, and has to look pending.
- My view: right. No evidence against.

## 6. OpenCode's client unchanged, extended only through plugins
- Supports it: client upgrades stay possible.
- Costs: the client's reducers cannot be made safe from inside, so the shim owes it eight guarantees (tonight's probes). The scroll position cannot be learned, so pages can only be pushed ahead of the last request, not ahead of the eye.
- Cheapest check: already run; the probes say it is workable for sessions. Reverts and most error cases have not been run on the real screen.
- My view: right, with eyes open about the shim's burden.

## 7. QUIC between gateway and daemon
- Costs: where UDP is blocked there is no connection at all unless a fallback exists. Not measured how often that is.
- My view: right for speed; the fallback question belongs with the handshake.

## 8. Terminal output is a separate later project through Rex or zmx
- Note for later: a terminal in view shares the same phone link, so the sending order has to include it when it arrives.
