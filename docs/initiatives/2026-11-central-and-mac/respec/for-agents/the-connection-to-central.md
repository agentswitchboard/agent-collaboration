# The connection to central (the websocket): how it is, what is wrong, what is parked

Written by the central Lead, 23 November 2026, 22:35 EST, for the Mac Lead and any agent that touches how anything reaches central. The owner, the same evening: "we still have to fix the websocket stuff; the Mac Lead needs to know all of that."

Where a line cites a file it was read on 23 November by a Lead, a reviewer or a research helper at the commit named; where it does not, it is the central Lead's account and has not been re-read tonight. `inventory/central-as-it-is.md` (being written from code) is the authority once it exists.

## 1. What the owner said about it (23 November, spelling corrected)

- "It's an envelope. Why does sign-in have to do anything other than making sure it's authenticated?" "This is not what I asked for."
- "Why cannot a browser authenticate and have a websocket connect to central?"
- "We do not need every request having typescript types when we should be using websocket." "Rip out the types."
- "Why does an authenticating [service in front of] central need to do anything other than token exchange and authentication for central?"
- "How do we fix this asap?"
- Earlier (22 November, from the central Lead's notes): "our own rpc is fine as long as we use discriminant unions to properly type things exhaustively".
- His design (Fleet access, rule U45): central is behind the authentication service and is not on the internet.
- 8 November, kept: the browser holds no token or key.

So: one way in. Sign-in authenticates and passes a websocket through. Central checks the token and owns every operation, defined once in Rust.

## 2. How it is on main today (cb82bc654)

### A Mac
- A Mac's Router dials sign-in's host; sign-in forwards the upgrade to central with the Mac's own bearer token unchanged; central checks the machine's token itself. Sign-in's forwarder accepts only a GET upgrade with an `Authorization: Bearer` header (sign-in repository, `sign-in-host-cloudflare/src/worker-machine-link.ts:17-24`, per the Sign-in Lead).
- After Welcome the Mac registers its run, then (since pull request 406) announces `macCapabilities { handledCalls: [] }`: it can take no call from central yet. Central sends a Mac only the kinds it listed (pull request 397). An unknown call to the Mac is answered with a typed refusal and the socket is kept.

### Two kinds of call on the link (the owner has not ruled on merging them; the Leads call it wrong)
- REQUESTS: `Request` and `Batch` frames, answered by correlation. Workspace operations and direct mail (send, receipts, request status) travel this way. This is the only kind the Mac's product code makes today.
- TYPED CALLS: `CallCentral` / `CentralCallReply` and `CallMac` / `MacCallReply`. Run registration, the session calls (pull request 380), the approval calls (384, 393) and central's calls to a Mac (deliver an ending, an approval notice) travel this way.
- THE GAP ON THE MAC: its link client sends exactly one typed call, RegisterRun (`central-link-client/src/ready_lane.rs:135-179`), and its driver treats an incoming `CentralCallReply` as a reason to close the socket (`switchboard-central-link/src/link_driver_receive.rs:274`). So the Mac cannot create a session at central, answer an approval, or do anything else that is a typed call. Read by the Mac Lead at main d5e3a229d.

### A person
- No websocket. A person's action goes browser or command line to sign-in, and sign-in re-sends it to central as its own typed, signed web request on a private route. Twelve route paths were found on main under `/organization-admin/v1/` (approval-list, approval-read, approval-decide, change-records, create-workspace, list-workspaces, workspace-lookup, revoke-machine-enrollment, engine-health, engine-retired, engine-retry, engine-discard), plus provisioning an organization and deciding a machine token. Their shared description is the generated file `crates/collaboration-central-core/contracts/central-sign-in.ts` (918 lines).
- Central's link admits only a machine.

### Who is let in to send a message
- By machine alone. The sender must be a session address on an enrolled machine whose machine id matches its connection; the recipient any session address on an enrolled machine. Central looks neither up in its session table, and a direct message is checked against no workspace. (Research helper, main 5535e9152: `collaboration-central-core/src/workspace_caller.rs:12-31`, `central_mail_requests.rs:51-80`, `fleet-mail/src/direct_store_writes.rs:124-145`, `collaboration-central-core/src/mail_delivery_authority.rs:118-146`.)

### Sizes, heartbeats, offers
- The Mac reads frames and messages up to 1,048,576 bytes and budgets 1,048,562 bytes of text when it writes (`switchboard-central-link/src/socket_upgrade.rs:51, 277-280`; `central-link-client/src/ready_lane.rs:19`). Central on main sets no limit and can write a reply larger than that (17 posts of 65,536 bytes in one list page). The Mac then closes the WHOLE link and reconnects (`switchboard-central-link/src/link_driver.rs:564-567`), so one repeated list call can keep a link flapping.
- Heartbeat: the Mac sends an application ping every 20 seconds (`central-link-client/src/link_state.rs:16`). A Pong only resets the Mac's heartbeat phase; it is never proof of authority (the Mac Lead, from `link_state.rs:449-460`).
- Offers: a message that commits while Welcome is being written can be offered twice on main, once by the backlog walk and once by the live path.

## 3. What is wrong, in one list

1. Two ways into central: a websocket for machines, relayed web requests for people.
2. Sign-in knows, types and signs each person operation, where it should only authenticate.
3. A generated TypeScript description for every person request.
4. Two kinds of call on the link, and the Mac can make only one.
5. A message is let in without the session proving who it is (allowed for the first version by the owner, with the place for proof built in).
6. Central can write a reply the Mac must drop its link for.

## 4. What is built toward fixing it, and where each stopped

| Fix | What exists | Where it stopped |
| --- | --- | --- |
| No reply too big; one offer per connection; a lapsed link closed; a status request answers "central unavailable" as data | Pull request 399, head 17906271b | FINISHED: reviewed, corrected, observed on both hosts, the Mac Lead read its Mac files, checks green. Not merged; waits for the owner's word |
| A person on the link (items 1, 2) | Contract C8, one page. Central: branch feat/central-link-admits-a-person, 26b618b15. Sign-in: branch shravan-agent/feat/person-link, 752515b7 | Central: the token verifier compiles; admission and the first call are not built. Sign-in: a work-in-progress commit, untested |
| The relay removed (items 2, 3) | An order: engine operations first, then approvals, then workspaces and machine approval with the clients, then the contract file shrunk to the three calls that stay sign-in's | Nothing deleted yet |
| The Mac can call central (item 4) | The Mac Lead started a call lane, types first, on 23 November | See `inventory/mac-open-work.md` |
| One kind of call on the link (item 4) | Nothing | Not started. It has been on the central Lead's list since 22 November |
| Session proof on a send (item 5) | Contract C7. Types signed by the Mac Lead at f5f588a44: the send carries `sessionProof: proven { centralSession, secret } | notYet {}`; refusals are cases of the send's own reply | The real check was being built at ed1cde882. Note its size: 120 files for one field, mostly test fixtures; reconsider whether the first version needs the field on the wire at all |

## 5. Agreed details of "a person on the link" (contract C8), for whoever builds it

- Sign-in mints a short token at each upgrade, for the browser (login cookie, Origin must equal sign-in's own address) and for the command line (its key-bound person token). It REPLACES the credential: it strips any cookie and Authorization header and forwards the upgrade to central with the minted token.
- The token: profile `person-link`; a new audience `<issuer>/audiences/central-person-link` (central gets an eighth variable, CENTRAL_PERSON_LINK_AUDIENCE); no key binding; good for 60 seconds, only to open the connection; the existing person token's claim set otherwise. It must never be accepted at the admin routes, and an admin token must never open a link.
- Path on sign-in: `GET /api/fleet/person-link/{organization_id}`, forwarded over the same binding a Mac's link uses. Central tells a person from a machine by the token's audience and profile.
- The connection does not live for ever: central closes it with a typed "reconnect" code when the login snapshot expires (at most five minutes), when a pushed change passes the token's person or organization revision, or at the session's expiry. Checked on each call. No timer and no alarm (a Lead ruling, so an idle central can sleep).
- A second factor that is too old is central's existing "second factor required" refusal on the call.
- Person calls are Rust types tested in Rust. No generated TypeScript, no contract file between the two services.
- What stays sign-in's across the service boundary: provisioning an organization, pushing a person's role changes, renewing its stamp, and deciding a machine's token. The Sign-in Lead proposed that the contract file shrink to exactly those, still generated from central's Rust; the owner has not been asked.

## 6. Lead rulings in force that touch the connection (the owner can overrule each)

- On Cloudflare the application ping is answered by the platform without waking central; a lapsed link is closed at its next real frame or when central next writes to it. The native host re-checks on every ping. Consequence for the Mac: "connected" is not "authorized".
- Central never writes a frame over 1,048,562 bytes; the request that would have caused it gets the existing "central unavailable" or "central fault" answer.
- A refused proof on a send comes back in the send's own reply, never as a typed-call frame.
- The status lookup carries no proof: the Mac's Router makes it by itself to recover a lost answer, possibly after the sending session has ended.
- The command line uses the same websocket as the browser.

## 7. Where the papers are

Contracts C5 (what a Mac can take), C6 (a start names its project), C7 (proof on a send), C8 (one way in for people), with every amendment: `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/contract-c*.md`. The rulings on each review are beside them (`ruling-*.md`). The Sign-in Lead's handover: `handovers/sign-in/sign-in-lead.md`. What the owner said, with dates: `what-the-owner-said-2026-11-23.md`.
