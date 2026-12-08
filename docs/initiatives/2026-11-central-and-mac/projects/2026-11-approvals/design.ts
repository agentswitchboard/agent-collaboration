import { defineDesign, defineNeed, defineRule, defineCheck } from './design-sdk.generated.ts';
import parentApprovalsAndAuthHardening from './records/parent-approvals-and-auth-hardening.ts';

export default defineDesign({
  "pages": [
    { "id": "overview", "title": "Approvals", "href": "overview.html", "icon": "globe" },
    { "id": "requirements", "title": "Requirements", "href": "requirements.html", "icon": "flag" },
    { "id": "specification", "title": "Specification", "href": "specification.html", "icon": "book-open" },
    { "id": "program-design", "title": "Program design", "href": "program-design.html", "icon": "stack" },
    { "id": "verification", "title": "Verification design", "href": "verification.html", "icon": "shield-check" },
    { "id": "decision-what-approvers-see", "title": "For you: What approvers see (D44)", "href": "decision-what-approvers-see.html", "icon": "key" },
    { "id": "plan-del-15", "title": "Plan: DEL-15 Parent Approvals", "href": "plans/2026-12-05-del-15-parent-approvals.html", "icon": "rocket" },
    { "id": "track-2-overview", "title": "Track 2: Timed Leases (Overview)", "href": "track-2-overview.html", "icon": "clock" },
    { "id": "track-2-spec", "title": "Track 2: Requirements & Spec", "href": "track-2-requirements-and-spec.html", "icon": "book-open" },
    { "id": "track-2-program", "title": "Track 2: Program & Verification", "href": "track-2-program-and-verification.html", "icon": "stack" },
    { "id": "home", "title": "Legacy approvals records (DEL-01..14)", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
  ],
  "mapGroups": [],
  "acceptances": [
    {
      "deliverableId": "DEL-01",
      "build": "6a9ca7b56f8e3ddbcc662afcb9ff530994521664",
      "evidence": "index.html#DEL-01"
    },
    {
      "deliverableId": "DEL-02",
      "build": "213f693151f3a101dc5a5a8d863e11417acdc029",
      "evidence": "index.html#DEL-02"
    },
    {
      "deliverableId": "DEL-03",
      "build": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
      "evidence": "../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a"
    },
    {
      "deliverableId": "DEL-04",
      "build": "cd0659f220316dc1373e07f8cbeb9d8cf53343c5",
      "evidence": "../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a"
    },
    {
      "deliverableId": "DEL-06",
      "build": "271281e3ce6087111069954ffb2259220e10f8e2",
      "evidence": "index.html#DEL-06"
    },
    {
      "deliverableId": "DEL-14",
      "build": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
      "evidence": "../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a"
    },
    {
      "deliverableId": "DEL-15",
      "build": "fe73505628cf6fa0fd0bac088437e58c549d19f7",
      "evidence": "../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-del15"
    }
  ],
  records: [
  defineNeed({
    "id": "N1",
    "title": "An approval can be answered from any client, so its one list lives in central",
    "statement": "A request for permission raised on one Mac can be seen and answered from any of the owner's clients, because central holds the one record of it."
  }),
  defineNeed({
    "id": "N2",
    "title": "What needs the owner's say goes through the approval system",
    "statement": "A call that shows no proof of who it is does nothing on its own; it becomes a request the owner approves in a client, through the same approval system."
  }),
  defineNeed({
    "id": "N3",
    "title": "The whole system, not a reduced one",
    "statement": "The approval system is built whole: requests and their lifecycle, central's store, the link, the owner's signed-in way to answer, the Mac's half, delegates and passing on, attached clients, and questions. Components set the order of building; no smaller system is the finish line."
  }),
  defineNeed({
    "id": "N4",
    "title": "A delegate's request goes to whoever started it, who can pass it on",
    "statement": "A delegate's request goes to its parent session first, passing up the parent chain until a session without a parent passes it to central's people."
  }),
  defineRule({
    "id": "R1",
    "title": "One record per request, and a replay never makes a second one",
    "statement": "A request is named by a UUIDv7 the Router mints when the wait begins. Central first checks that the caller is the enrolled holder on its registered run, and for a provider's request that its session is still live, then looks the id up within that organization, enrollment and run. A raise whose checked contents and holder equal the stored ones is a replay: it returns the receipt saved at the first raise, with the same deadline, even when the run is at its bound, and has no other effect. Different contents under the same id are refused with no effect. A raise for a provider session central has already ended is answered 'session ended' and creates nothing. The raise, its first destinations, its deadline and its notice obligations commit together. From 60 days after its ending a request answers as its marker does, whether or not its bytes are erased yet: the id, the run and which ending it had, with no offer, answer or destinations; a raise of that id is answered 'already ended' and creates nothing. The marker stays until its Router run is retired.",
    "governedBy": [
      "D1",
      "D11",
      "D25"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R2",
    "title": "Every request gets exactly one ending, and central alone decides it",
    "statement": "A request is Waiting, shown as pending or as passed on, until it is Decided, Cancelled or Timed out, and it never leaves an ending. The lifecycle is one explicit state machine in central's approvals crate and is the only writer of a request's state. Each answer is one operation with its own id, bound to its target, the actor central admitted and the value given. Central applies the deadline first, then checks the answer against the stored offer: the option was offered, required fields are present, values have the declared types and counts, and nothing extra or repeated is given. The first valid answer central commits wins. The same operation sent again returns its saved result; a different operation is told the ending that stands, in the form its audience may see: another destination learns who decided, the one who gave an answer can read its own value, and the full ending goes only to the holder.",
    "governedBy": [
      "D6",
      "D13"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R3",
    "title": "An unanswered request times out one hour after central first saved it",
    "statement": "Central stores the time of the first save and a deadline exactly one hour later. Every change to a request reads central's clock inside the same guarded write as the state check: an answer, a cancel or a pass-on acts only while now is before the deadline; at or after the deadline, timing out wins. An ending committed before the deadline stands afterwards, however late it reaches the Mac. A read at or after the deadline shows Timed out even if the alarm has not run. The engine expires from no earlier than its batch's start time and the write re-checks the clock, so nothing expires early.",
    "governedBy": [
      "D3",
      "D20"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R4",
    "title": "Three kinds of request, each with only its own legal contents",
    "statement": "A raise is one of three closed cases: a provider's approval, a provider's question, or an unproven call. Each case carries only the holder and the offer that are legal for it, and the stored kind is derived from the case; a row whose kind and contents disagree is rejected when read. An offer never changes: if the provider asks something different, that wait ends and a new one begins under a new id. A stored kind, state, ending or reason the code does not know is rejected, never guessed.",
    "governedBy": [
      "D2",
      "D4",
      "D9",
      "D11"
    ],
    "serves": [
      "N1",
      "N2"
    ]
  }),
  defineRule({
    "id": "R5",
    "title": "Where a request is shown, and how it goes up the chain",
    "statement": "When a request is raised, central works out its destinations from its own records. A delegate's request goes to its parent session, which central knows from the session's own record. Any other session's request goes to central's people, which today is the organization's owner signed in. A destination is counted once however it was added. A session that is a destination, admitted as itself, can pass a Waiting request on: the next destination is the passer's own parent, and central's people when the passer has no parent. Approvals read the chain from the session record and hold no depth limit of their own. A pass-on keeps every earlier destination, who can still read and answer, and keeps the one deadline; only the latest destination can pass on, and repeating one's own pass-on returns its first result. At or after the deadline a pass-on is told too late, and after an ending it changes nothing. A request whose parent session has ended stays with that parent and times out at the hour: nothing is stepped over, and a request is never passed on by itself.",
    "governedBy": [
      "D5",
      "D7",
      "D32",
      "initiative/D15",
      "initiative/D18"
    ],
    "reliesOn": [
      "A2"
    ],
    "serves": [
      "N1",
      "N4"
    ]
  }),
  defineRule({
    "id": "R6",
    "title": "Only a destination may answer, admitted as who it really is",
    "statement": "An answer is accepted only from a destination of that request, and never from the session that raised it. A signed-in person is admitted on their own websocket (including from a client or CLI directly attached to the session, initiative/D13). A session is admitted by central with its own current secret, organization and enrollment, for listing, reading, answering and passing on alike; the Router it runs on cannot vouch for it. The decider recorded is the one central admitted, never a name written in the answer. The Router's own frames (raise, stop, report) are admitted separately, as the enrolled holder on its registered run, and can never supply a decider. Everyone else is refused, and a caller who is not a destination cannot learn that the request exists.",
    "governedBy": [
      "D6",
      "D16",
      "D21",
      "initiative/D13"
    ],
    "reliesOn": [
      "A2"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R7",
    "title": "The ending is owed to the holder until the holder says what happened",
    "statement": "When an ending needs a reply to the waiting thing, central commits the ending and the debt to deliver it together, and can rebuild what it owes after a crash. It offers the ending to the holder's Router, and again after a reconnect or a lost offer. The Mac answers each offer with exactly one of: received, when its wait claimed that exact ending; stop owed, when the wait has stopped and its stop is not yet acknowledged; not held, only from a registered run that can say with authority it has no such wait; not ready, from a connection that cannot yet say; or ending differs. Received settles the delivery as received by the holder; not held settles it as closed without a receipt; the others leave it owed. The Mac's wait owner hands the reply over once: one capability per waiting thing, shared by central's ending and a refusal the Mac writes itself, and claimed, permitted, started and observed in that order, so that a stop, a close or a lost binding before the start prevents the write and nothing is written twice. Once the wait is finished the Mac keeps nothing of it, so a repeated offer is answered not held. Nothing says the provider applied a reply, because no harness can show it. A stop that stands, and a Router run being retired, close the delivery without a receipt. A report of what the Mac saw when it wrote the reply is a later component.",
    "governedBy": [
      "D15",
      "D31"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R8",
    "title": "A Router registers its run, and an older run can never act again",
    "statement": "After each Welcome a Router registers its run on that connection, and central acknowledges it before any approval call is accepted; the Mac counts as connected only then. One Mac runs one Router, so nothing orders two connections against each other: a restart is the only case. Registering a new run retires the older one in the same guarded write, cancels that run's Waiting requests as requester gone, and closes its unpaid deliveries without a receipt; a run central has retired is told so, and that process stops for good. The same run reconnecting keeps its requests. When an enrollment is replaced on the same machine, the old one is ended before the new one is admitted, and only its own requests are settled. A call from a retired run or an ended enrollment is refused and changes nothing. A request that already had a winning answer keeps it.",
    "governedBy": [
      "D14",
      "D25",
      "D33"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R9",
    "title": "A session is told that a request waits for it, until it has read it",
    "statement": "When a session becomes a destination of a request, at the raise or at a pass-on, central owes that session's Mac one notice naming the request and the session and nothing of the offer. Central keeps it owed until that session's read of the request commits or the request ends, and sends what is still owed again after each reconnect. The Mac stores nothing durable for it, so after a Router restart an unread request can be announced a second time. A notice never opens a closed session and never passes a request on. No notice is owed for an ending: a destination that did not answer sees the result when it reads, and a person sees the same in their list.",
    "governedBy": [
      "D7",
      "D26",
      "initiative/D19"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R10",
    "title": "A person answers on their own websocket to central, signed in and holding the permission",
    "statement": "A person lists, reads and answers requests on their own websocket to central, not through sign-in; the machine link keeps refusing a person, and a signed-out client sends nothing. Each answer is a decide call addressed to the organization, carrying the request id, the complete answer and the operation's own id; nothing is signed per answer, and who is answering comes from the admitted connection. Approvals have their own admission, separate from organization administration: every answer, lasting ones and held starts and endings included, needs a valid sign-in with the permission approval:decide and no second factor. Only the organization's owner holds that permission until workspace membership exists; from then a person lists, reads and answers only the requests of a workspace they belong to. The write that commits the answer re-checks the person, the permission, the proof window, reuse of the operation id and that the person is still a destination.",
    "governedBy": [
      "D16",
      "D22",
      "initiative/D16",
      "initiative/D17",
      "initiative/D31"
    ],
    "reliesOn": [
      "A1"
    ],
    "serves": [
      "N1",
      "N2"
    ]
  }),
  defineRule({
    "id": "R11",
    "title": "An unproven call waits as a request and runs exactly what was approved, at most once",
    "statement": "On the owner's own Mac a call with no proof is parked by the Router under a request id, held by the enrolled Router run and attributed to no session. What it asked for is fixed when parked and bound to the request by a digest; central stores the operation's name, a bounded summary and that digest, and the arguments stay on the Mac. Its only destination is central's people. The caller is answered at once with 'waiting for approval' and a separate ticket of its own; the request id by itself reads nothing and runs nothing, and the ticket shows the caller only the state of its own call. An allow lets the Router claim that exact parked call once; dispatch, effect and result are recorded separately, and a crash in between is reported as not known, never as done. Declined, timed out, lost and full-access calls never run. Turning on full access always needs the owner's own sign-in.",
    "governedBy": [
      "D9",
      "D11"
    ],
    "reliesOn": [
      "A5"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineRule({
    "id": "R12",
    "title": "A wait that stops while the link is down is reconciled in order",
    "statement": "The Mac records for each raise whether it was never sent, may have reached central, or was acknowledged; the first possible sending and that record change together. A wait that stops before its raise was sent is never raised. If the raise may have arrived, the Mac keeps one exact stop owed to central until central answers it with authority, across a reconnect. Central accepts a stop for an id it has not seen from the registered holder run: it stores a marker bound to that id and its contents, with no destinations and no notices, and a raise of that id arriving afterwards is answered 'already stopped' and creates nothing. So a request can never appear Waiting after central has accepted its stop. A stop for a Waiting request ends it before the deadline, and at or after it the request reads Timed out; a stop for an ended request is told the ending that stands and closes its delivery; a stop whose contents differ from the stored request changes nothing and discloses nothing. When central refuses for good a raise already sent, the Mac refuses the provider through the same one-time handover as any reply. A provider's ask on a session central has not yet bound is refused locally and never raised. While central cannot be reached nobody can answer and nothing is decided locally: the wait continues. When only the holder's link is down, destinations can still answer a saved request through central. Central ending a session ends all of that session's Waiting requests in one write, and ending the enrollment does the same for the enrollment. Showing an outage as a status is a later component.",
    "governedBy": [
      "D6",
      "D31"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R13",
    "title": "A request is read only by its destinations, and holds only what is asked",
    "statement": "Every list, read, ending and readback is checked against that request's destinations inside its organization. Anyone else cannot learn the request, its winner, its report, or whether its id exists. The record, the link and every notice carry only a typed, bounded view: a title, a description, a subject, and the choices or fields, each choice and field named by a small number within its offer; the provider's own ids stay on the Mac, and a parked call's digest is never part of what a destination reads. Lists are read a page at a time. A provider's raw request, a call's arguments, command output, file contents and credentials never enter it. Submitted answer values are stored so they can be delivered, and are shown only to the one who gave them and to the holder; other destinations see who answered.",
    "governedBy": [
      "D19",
      "D23"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R14",
    "title": "Nothing that depends on approvals is served before the whole system is accepted",
    "statement": "The assembled system is run through its real interfaces only in isolated acceptance staging, once every deliverable here, the Mac's half and sign-in's half are built. Outside that staging, no interface, tool or read that depends on an approval is served until the whole system is accepted, and the new system is deployed only at the owner's change-over. There is no interim rule, no fallback, and no temporary flag that opens an interface early.",
    "governedBy": [
      "D10"
    ],
    "serves": [
      "N3"
    ]
  }),
  defineRule({
    "id": "R15",
    "title": "A session can list the requests waiting for it",
    "statement": "For one session, central answers a page of the Waiting requests for which that session is a destination, each as the same thin summary a person's list uses, with a cursor that is null at the end. A parent that missed every notice still finds its requests there. When central cannot be reached the Mac says the pending list is unavailable, which is not the same as empty.",
    "governedBy": [
      "D1"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R16",
    "title": "An ended request is readable for 60 days and then erased",
    "statement": "From the recorded ending, a request stays readable by its destinations for 60 days. At that moment on central's clock, whether or not the cleanup has run, reads, answer replays and passing on stop, no new delivery evidence is stored, and a delivery still unreported is settled as receipt unknown and stops counting toward the run's bound. Central's own cleanup then erases the offer, answers, destinations, saved operation results and receipt evidence, and can be retried. What outlives it is only its marker (R1), until the Router run is retired.",
    "governedBy": [
      "D18"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R17",
    "title": "The Mac binds a request to the exact thing that can use the answer",
    "statement": "When the Router mints a request id it binds it, once, to the exact live responder: the provider binding and its incarnation, the Host session, the turn when there is one, and the provider's own method and callback id. A provider request with no turn has its own scope. That binding stays in the Mac's wait owner and is never rebuilt from a session, a turn or a provider id, so a late answer cannot reach a later callback that reuses an id. An ACP reply the queue has accepted waits only for the other replies of its own batch. On a native connection, abandoning a write that may have reached the provider retires that connection for every reply not yet started on it. ACP has one peer by construction; for Codex, per settled owner ruling D35, Remote Control is left alone while the Router starts the app server as its only local client—if Remote Control answers a request, Codex resolves it and the Mac sends central a stop as withdrawn. Central addresses the holder by organization, machine, enrollment, run and request id, with the bound session for provider work.",
    "governedBy": [
      "D12",
      "D30",
      "D35"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R18",
    "title": "A client attached to a session can view and answer its approvals as the signed-in person",
    "statement": "Per settled owner ruling initiative/D13 (overturning D21's view-only limit), a client attached to a session—including a directly attached CLI client—can view and answer that session's approvals through central's approval system as the signed-in person (R10), and the answer is recorded as that person. A client attached to a session also sees, through the watch (R15), requests for which that session is a destination, while an unauthenticated process gains no authority from being attached and a session cannot answer its own request by attaching to itself.",
    "governedBy": [
      "D21",
      "initiative/D13"
    ],
    "reliesOn": [
      "A1"
    ],
    "serves": [
      "N1",
      "N2"
    ]
  }),
  defineRule({
    "id": "R19",
    "title": "Every change has a named guard and writes everything or nothing",
    "statement": "For each change to a request (open, answer, stop, time out, pass on, retire a run, record a report, erase) the design names the stored condition it requires, what it reports when the condition fails, and the set of rows that commit together, including the due time, notices and delivery debt. Both hosts execute the same compile-time-checked statements. Kinds, states and reasons are validated in Rust on every write and every read; the database checks only booleans.",
    "governedBy": [
      "D4",
      "D13",
      "D20"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R20",
    "title": "Only a person can grant something that lasts",
    "statement": "Each offered option carries its effect (allow, decline or abort), how long it lasts as the provider will really apply it (this request, this turn, this session, or kept until changed), and where it is kept (nowhere, the agent's memory, the agent's settings or rules file), as the Mac's adapter states it for that provider and method; where the adapter cannot establish it, the option says not verified. A choice said to be kept in a settings or rules file and also to last only this request, turn or session contradicts itself and cannot be offered. Central never infers a lasting grant from a label and stores no standing permission of its own. An option that is kept or not verified, whether it allows or denies, can be chosen only by a signed-in person (no second factor beyond sign-in, initiative/D16); a session destination choosing it is refused.",
    "governedBy": [
      "D17",
      "D22",
      "initiative/D16"
    ],
    "reliesOn": [
      "A4"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R21",
    "title": "Every write that ends many requests is bounded",
    "statement": "A Router run holds at most 256 requests that retirement would have to settle: those Waiting plus those ended with their delivery still owed. A raise beyond that is refused with a typed reason and writes nothing, and the Mac refuses the provider through the ordinary one-time reply; there is no queue. So retiring a run, ending a session and ending an enrollment each change a bounded number of requests in their one write. A read that sees a Waiting request past its deadline applies the timeout through the same transition, for the rows it read and no others. Erasing at 60 days, its markers and their cleanup are a later component that lands before anything is deployed.",
    "governedBy": [
      "D13",
      "D20",
      "D25",
      "D31"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineCheck({
    "id": "V1",
    "title": "The shared types carry exactly the contract and refuse what they must",
    "statement": "The expected wire roots are listed by hand, apart from the exporter, and specimens go through the shipping codec.",
    "journey": "index.html#DEL-01",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "each expected Rust and TypeScript wire root, listed independently of the exporter",
        "expect": "present; removing a root from the exporter and the generated file together fails the check"
      },
      {
        "given": "a raise whose kind and contents disagree: a call with a provider approval's body, a question with options",
        "expect": "cannot be constructed and is refused when decoded"
      },
      {
        "given": "a kind, state, ending, reason or report the code does not know",
        "expect": "refused on both the Mac's and central's side"
      },
      {
        "given": "an approval with no options or duplicate option ids; a question with no fields; an answer naming an option or field that was not offered",
        "expect": "cannot be constructed, or is refused by the offer's own check"
      },
      {
        "given": "a title, description, subject or collection over its bound",
        "expect": "cannot be constructed (content provenance and R13/D19 disclosure are verified separately at callback ingress -> Raise wire -> persisted/projected view in V11/V7, not by string-bound constructors)"
      },
      {
        "given": "the crate built for wasm32 with only workspace-ids from this repository",
        "expect": "builds"
      },
      {
        "given": "the TypeScript regenerated",
        "expect": "byte-identical to the committed file"
      },
      {
        "given": "every call and every reply case of the protocol tables, listed by hand",
        "expect": "equal to the types by exhaustive match; adding or removing a case without changing the list fails"
      },
      {
        "given": "each wire root given as a positional JSON array, with an unknown tag, and with no tag",
        "expect": "refused"
      }
    ],
    "checks": [
      "R4",
      "R13",
      "R17",
      "R20",
      "R7"
    ]
  }),
  defineCheck({
    "id": "V2",
    "title": "Generated lifecycles against a separately written description",
    "statement": "The machine is compared with a separately written description, as central's message lifecycle is.",
    "journey": "index.html#DEL-02",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "generated histories of raise, valid and invalid answers from several destinations, pass-on, stop, the clock, a new Router run, offers and reports",
        "expect": "state and effects equal the separately written description at every step"
      },
      {
        "given": "every pair of state and event",
        "expect": "either a declared transition or a declared refusal; none is missing"
      },
      {
        "given": "an answer, a stop and a pass-on one tick before the deadline, at it, and one tick after",
        "expect": "each acts before; timing out wins at and after"
      },
      {
        "given": "two answers in either order; an answer against a stop in either order",
        "expect": "the first committed wins and the other is told the ending"
      },
      {
        "given": "pass-on twice by the parent; pass-on after an ending",
        "expect": "one effect; then no change"
      },
      {
        "given": "a report before any ending, a different second report, a report from another run",
        "expect": "refused"
      },
      {
        "given": "a run retired with a debt unpaid, and with a report already stored",
        "expect": "receipt unknown; the stored report is not replaced"
      },
      {
        "given": "pass-on of a request that is not a delegate's, to another target, by a non-destination, or by a prior visible parent (before vs at deadline) in the pure reducer",
        "expect": "non-destination or non-delegate pass-on is refused with zero state change; a prior visible parent at the deadline applies TimedOut (returning its prior-hop ending) with zero new destination added (store-level retained replay vs fresh TooLate is proven separately in V6/V13)"
      },
      {
        "given": "a second destination's operation after another has won, and the winner's own later read",
        "expect": "the second learns who decided and not the value; the giver reads its own value"
      },
      {
        "given": "a session ending while one of its raises is in flight, in both orders",
        "expect": "the late raise is answered session ended; a saved one is ended with the rest, and a parked call is untouched"
      },
      {
        "given": "received and not held for one ending, in both orders",
        "expect": "the debt is closed once and the receipt is kept in both"
      }
    ],
    "checks": [
      "R2",
      "R3",
      "R5",
      "R7",
      "R8",
      "R12",
      "R16",
      "R21"
    ]
  }),
  defineCheck({
    "id": "V3",
    "title": "Central's store, on both hosts",
    "statement": "The same cases on Tokio storage and on Workerd storage, with the store reopened between writes.",
    "journey": "Central's store, on both hosts",
    "unverified": "V3 has not yet closed all cases (including case 5 guard removal), so DEL-03 remains unaccepted.",
    "cases": [
      {
        "given": "the same raise twice; the same id with different contents; the same id from a different holder",
        "expect": "one record, one set of destinations, one deadline and one set of notices, and the first receipt again; then two typed refusals"
      },
      {
        "given": "two answers committed concurrently",
        "expect": "exactly one Decided; the other told who decided"
      },
      {
        "given": "the alarm held back while central's clock passes the deadline",
        "expect": "a read shows Timed out; an answer is refused as too late"
      },
      {
        "given": "a failure injected between the writes of each change",
        "expect": "the store shows either all of that change or none of it after reopening"
      },
      {
        "given": "each named guard removed in turn",
        "expect": "its named test fails with a specific counterexample"
      },
      {
        "given": "a stored row with an unknown kind, state, ending or report, or a kind that disagrees with its contents",
        "expect": "rejected when read, not coerced"
      },
      {
        "given": "the rows read to find due requests with 20 and with 10,000 waiting",
        "expect": "do not grow with the number waiting"
      },
      {
        "given": "an ended request one tick before 60 days, at it, and after; a lost cleanup tick; a replay after erasure",
        "expect": "readable before; not readable at and after; erased by the next cleanup; the replay is refused and creates nothing"
      },
      {
        "given": "a run with 256 requests outstanding, Waiting or with delivery unreported, and one more raise; a report then frees one; that run then retired",
        "expect": "the extra raise is refused and writes nothing; after the report a raise is accepted; retirement is one write that settles all outstanding, measured on both hosts"
      },
      {
        "given": "a page read over requests of which some are past their deadline",
        "expect": "those rows read Timed out and are stored so; no other row changes"
      },
      {
        "given": "a fresh schema",
        "expect": "applies on an empty store on both hosts"
      }
    ],
    "checks": [
      "R1",
      "R2",
      "R3",
      "R4",
      "R16",
      "R19",
      "R21"
    ]
  }),
  defineCheck({
    "id": "V4",
    "title": "The link family",
    "statement": "The approval frames are strict frames like the rest of the link, and no frame is accepted before the run is registered.",
    "journey": "The link family",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "an approval frame with an unknown variant or an extra field; an approval frame before registration is acknowledged",
        "expect": "refused"
      },
      {
        "given": "two overlapping connections of one Router: a new run registers, then the old run's late registration, raise and report arrive",
        "expect": "the old run's requests are cancelled as requester gone once; every late frame is refused; the new run is not cancelled"
      },
      {
        "given": "the same run reconnecting",
        "expect": "keeps its requests and is offered its unpaid endings again"
      },
      {
        "given": "central stopped just before and just after an ending commits; the offer dropped; the report dropped; the acknowledgement dropped",
        "expect": "one ending; the same offer again; the same report again; one stored report"
      },
      {
        "given": "a raise's acknowledgement lost before and after commit, then the raise replayed",
        "expect": "one record and the first receipt"
      },
      {
        "given": "a wait that stops with its raise never sent, possibly sent, and acknowledged, while the link is down",
        "expect": "never raised; the stop alone is accepted for the unseen id, with no destinations or notices, and a late raise of that id is answered already stopped; cancelled"
      },
      {
        "given": "central ends the session or the enrollment while the Router is offline",
        "expect": "its Waiting requests are cancelled; a committed ending stands"
      },
      {
        "given": "a raise already sent for a provider's wait refused for good while the provider withdraws the callback",
        "expect": "one negative through the one-time handover, or none; never two"
      },
      {
        "given": "a run at its bound of 256 and one more raise",
        "expect": "refused as too many outstanding, nothing written, and the provider is refused once through the ordinary reply; no retry is queued"
      }
    ],
    "checks": [
      "R1",
      "R7",
      "R8",
      "R12",
      "R17",
      "R21"
    ]
  }),
  defineCheck({
    "id": "V5",
    "title": "A person's direct WebSocket way in (/ws/web & /ws/cli)",
    "statement": "Observed on central's direct Person WebSocket routes (/ws/web & /ws/cli, people-without-relay/DEL-09) on both hosts using connection-admitted Person identity and typed RPCs.",
    "journey": "A person's direct WebSocket way in (/ws/web & /ws/cli)",
    "unverified": "Workspace membership scoping awaits workspace-collaboration/DEL-04; today only the organization's owner holds approval:decide. Historical signed-relay route evidence (retired DEL-05, removed in #445) is preserved separately as audit history and is no longer an active V5 oracle.",
    "cases": [
      {
        "given": "a signed-in person holding approval:decide listing and reading over /ws/web or /ws/cli",
        "expect": "exactly the requests where central's people are a destination; nothing hidden from them and nothing of another organization; a hidden request answers exactly as a missing one"
      },
      {
        "given": "that person choosing a once or session option over the admitted Person socket",
        "expect": "Decided by the connection-derived person (never a payload-supplied actor)"
      },
      {
        "given": "a kept option, an option whose duration is not verified, or an answer to a held start or ending, with no second factor (initiative/D16)",
        "expect": "accepted; no reply says a factor is required"
      },
      {
        "given": "the request's deadline or the person's socket authority passing between verification and the applying write",
        "expect": "too late with one owed ending and no decision; or authority refusal with nothing written"
      },
      {
        "given": "a still-admitted caller reusing an operationId with changed contents versus a fresh admitted operationId against an already-decided or timed-out/cancelled request",
        "expect": "changed-content reuse returns OperationConflict leaving the original runtime_request_log row single and byte-identical; fresh operationId returns AlreadyDecided { by, at } or TooLate retaining its own receipt row with zero new ending/debt"
      },
      {
        "given": "the same operationId and contents sent again after its reply was lost, including after approval:decide permission was removed, versus a changed payload or fresh operationId after permission removal",
        "expect": "exact same (operationId, contents) recovers the byte-identical retained result; changed payload or fresh operationId after permission removal is refused as not_permitted"
      },
      {
        "given": "a person's answer racing the holder's stop, the deadline and the end of the enrollment, in both orders",
        "expect": "one ending in each order, and the loser is told it"
      },
      {
        "given": "a person without approval:decide",
        "expect": "refused and nothing changes"
      }
    ],
    "checks": [
      "R6",
      "R10",
      "R13",
      "R18",
      "R20"
    ]
  }),
  defineCheck({
    "id": "V6",
    "title": "Destinations, passing on, sessions answering, and being told",
    "statement": "With real session admission on the machine link of both hosts: a session acts only with its own secret.",
    "journey": "Destinations, passing on, sessions answering, and being told",
    "unverified": "A stale session proof, as distinct from a wrong one. A fault placed exactly between a neighbouring owner's write and the approval settlement (they share one transaction by source). Recovery raises no typed corruption for a request already ended with an invalid read mark; accepted, because no notice is owed for an ended request. The Mac's half of the notice.",
    "cases": [
      {
        "given": "a delegate's request",
        "expect": "its parent is the destination and is owed one notice; central's people cannot see it, and to anyone who is not a destination it answers exactly as a request that does not exist"
      },
      {
        "given": "a destination passes it on, and the next destination passes it on again",
        "expect": "the passer's own parent is added, then central's people at the top; nobody is removed, an earlier destination still reads and decides but cannot pass on again, and repeating one's own pass-on returns its first result"
      },
      {
        "given": "a pass-on or a session's answer racing a stop, the deadline, the end of the enrollment, the end of the asking session and a person's answer, in both orders",
        "expect": "one ending in each order, and the loser is told it"
      },
      {
        "given": "a call made with another session's secret",
        "expect": "refused on the link as session proof not accepted; nothing is written and the link stays up"
      },
      {
        "given": "a session choosing a kept option or one whose duration is not verified, or answering a held start or ending",
        "expect": "person required; nothing is written"
      },
      {
        "given": "a notice whose request is read or ends before it is sent; a read whose reply is lost",
        "expect": "no stale notice; the read stays committed, repeats with the same view, and the request stays listed while it waits"
      },
      {
        "given": "a parent session that has ended",
        "expect": "the request stays with it and times out at the original hour"
      },
      {
        "given": "a chain with a gap, an impossible time or a parent record that cannot be decoded",
        "expect": "a central fault with nothing changed"
      }
    ],
    "checks": [
      "R5",
      "R6",
      "R9",
      "R13",
      "R15"
    ]
  }),
  defineCheck({
    "id": "V7",
    "title": "The whole system through its real interfaces, on each host",
    "statement": "In isolated acceptance staging on both pairs, every claim read through the product, with the real provider effect observed.",
    "journey": "The whole system through its real interfaces, on each host",
    "unverified": "Unresolved R14/V7 prerequisites: (1) no production Host UnprovenCall producer is wired on main (6766fecb1), (2) live browser Person WS adapter in switchboard-public (replacing M2 fixtures) is unbuilt, and (3) R13/D19 callback-ingress-to-view disclosure gap on approval_presentation.rs / translate_permission.rs must be closed or explicitly ruled before acceptance.",
    "cases": [
      {
        "given": "the dependent interfaces, outside acceptance staging and before acceptance",
        "expect": "not served"
      },
      {
        "given": "a delegated agent raises a permission request on each staging pair (Tokio and Cloudflare) with its live parent session running on a Mac",
        "expect": "the live parent receives ApprovalNotice, calls approval_read and approval_decide, the real provider executes the chosen effect on the holder Mac, and Central records Decided by that parent session (never satisfied by owner-only wins or scripted peers)"
      },
      {
        "given": "a real provider permission callback carrying raw tool arguments, command output, provider tool-call IDs, and offered labels observed from callback ingress through Raise wire into persisted Central storage and audience RequestView (V11/V7 disclosure gate)",
        "expect": "title, name, description, subject, and option labels satisfy literal R13/D19 (or an explicitly cited successor owner ruling) with zero unpermitted provider IDs, raw arguments, or command output"
      },
      {
        "given": "an agent on the second Mac asks permission; the owner approves from the first Mac's CLI and separately from the live browser Person WS inbox",
        "expect": "the action runs; the record reads Decided by that person, with the holder's own report"
      },
      {
        "given": "a delegate asks; its parent and, after pass-on, the owner answer at the same moment",
        "expect": "one winner; the other is told who decided; both see the ending"
      },
      {
        "given": "a client attached to the session on the same Mac and on the other Mac shows the request; the person answers from it; a second unproven process tries",
        "expect": "accepted as that person; the unproven process is refused"
      },
      {
        "given": "an agent asks a question, including from a Codex session",
        "expect": "the agent receives exactly the submitted answer"
      },
      {
        "given": "an unproven call on the owner's own Mac: approved; declined; left for an hour; its arguments changed after parking; its response lost and retried; a full-access call",
        "expect": "exactly the parked operation runs once; none of the others runs; full access is refused"
      },
      {
        "given": "a request nobody answers",
        "expect": "Timed out after one hour and the agent is refused with that reason"
      },
      {
        "given": "the Router holding a waiting request is restarted; a wait is stopped during a partition",
        "expect": "Cancelled, requester gone; reconciled in order"
      },
      {
        "given": "signed out; an unauthorized actor",
        "expect": "nothing is sent; nothing is shown"
      }
    ],
    "checks": [
      "R7",
      "R8",
      "R11",
      "R12",
      "R13",
      "R14",
      "R18"
    ]
  }),
  defineRule({
    "id": "R44",
    "title": "The approval core on the Mac: one machine per waiting request, and central decides the ending",
    "statement": "When a Claude or Cursor agent asks for a permission or asks a question on a session the Router manages, the Mac raises one request to central under an id the Router makes, for the central session id the Router already holds for that session, and keeps the agent's waiting request. The request's id and whole contents are fixed before the first raise; every raise attempt carries the same body with a new call number, and a stop carries the same request id, run and fingerprint in its own body with the proved cause. One explicit state machine per waiting request owns the single step where 'the wait ended on the Mac' and 'a reply is handed to the agent' cannot cross, so at most one reply is started, on the exact live capability, and never on a later turn; a stop before the start blocks the reply central decided, and a request known gone or fenced gets nothing. Central alone decides the ending: the Mac never picks one, never times a request out, and with central unreachable or the run not registered holds an ask on a known session without raising or refusing it. A session with no central id and an ask that cannot be carried without loss are refused on the Mac; with all 256 places of a run taken, the extra ask gets the Mac's own no-room refusal through the same last check, never a raise. An ending is claimed before it is acknowledged as received; received means held by the Mac, not told to the agent. A wait that ends on the Mac after it may have been raised, before any ending was claimed, owes central one stop with its cause, kept across reconnects; after a claim no stop is owed. After a hand-over the Mac knows only: not handed over, handed to the agent's connection, or cannot tell. The Router registers its run after each welcome through one gate; a new run means the earlier run's waiting requests are gone and nothing about them is restored from disk. Nothing that depends on approvals is served until the approval core works with central, including a delegate's ask answered by its parent or passed on to the owner.",
    "governedBy": [
      "mac-cutover/D34",
      "mac-foundation/D23",
      "D35",
      "initiative/D6"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
  defineCheck({
    "id": "V11",
    "title": "Stop and reply cannot cross, on the real harness paths, with central deciding",
    "statement": "Stop and reply cannot cross, on the real harness paths, with central deciding",
    "journey": "Stop and reply cannot cross, on the real harness paths, with central deciding",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the per-request machine and the run gate alone, under generated orders of raise, saved, ending, duplicate ending, turn stopped, session closed, take-back, link lost, link back, authority ended, and a lost stop answer across two reconnects",
        "expect": "a reply is started at most once and never after the wait ended; an owed stop survives every reconnect until central answers it; a finished request is never answered received"
      },
      {
        "given": "custody with a scripted link: the agent's same request number used again after the first finished, with a different offer; one request retried and then stopped; an ask on a session with no central id; an ask arriving before registration; an attempt dropped before and after central could have saved it; a 257th ask; central answering too many",
        "expect": "two Router ids for the two asks; an identical body and fingerprint on every raise attempt, and the same id, run and fingerprint on the stop; no raise for the unknown session; the early ask held and raised once the gate is ready, with a new call number and the same body; no second raise after an acknowledgement; the 257th given the Mac's own no-room refusal with no raise, the too-many refused once to the agent, and nothing queued"
      },
      {
        "given": "central made unreachable while a request waits, for longer than the one-hour limit measured on the injected clock, then reachable again",
        "expect": "the request is still waiting on the Mac, no ending was chosen locally, and the ending that arrives is the one central decided"
      },
      {
        "given": "each ending answer forced through the real custody service: gate not ready, no such request in this run, a stop still owed, a different ending for a claimed request, the same ending twice, an ending from an earlier connection",
        "expect": "not ready, not held, stop owed, differs with the conflict recorded first, received with no second write while the claim is held and not held once it is let go, and ignored; in every accepted case the claim is recorded before received is sent"
      },
      {
        "given": "the real ACP client library with a scripted agent: a stop, a take-back and an end of authority placed just before and just after the hand-over point; the reply queue refusing; the queue accepting and the connection failing before the reply leaves; a batch with a sibling request; a batch member let go while its connection is open; a take-back for a renumbered request and one that matches two requests",
        "expect": "before the point the reply is not handed over, after it nothing is undone or repeated; the refusal is reported as not handed over and the accepted-then-lost reply as handed to the connection, never as received; the sibling is answered without waiting on central; no automatic error is sent where nothing may be sent; the renumbered take-back reaches its exact request and the ambiguous one reaches none"
      },
      {
        "given": "for the Claude permission, the Cursor permission, the Cursor question and a session form: a real request body, each of central's endings, an all-optional form answered with nothing, a form with a number field, a form with a range, and an always option",
        "expect": "the ask matches field by field; the exact bytes written match the agent's protocol; the empty answer is written as accept with nothing; the number and range forms are refused before any raise; the always option is stated as not verified"
      },
      {
        "given": "with a real registration against central running in the test: the Router restarts during a wait; the part that holds waiting approvals is replaced; the same holder reconnects",
        "expect": "central shows the old run retired and its request cancelled; an ending for the old run reaches nothing; no wait is restored from disk; the reconnect keeps the run and its owed stop"
      },
      {
        "given": "a real provider permission callback carrying raw arguments, provider text, provider tool-call ID, and offered option labels translated through approval_presentation.rs / translate_permission.rs into a Raised wire frame and stored RequestView",
        "expect": "title, name, description, subject, and option labels satisfy literal R13/D19 (or an explicitly cited successor owner ruling) with zero unpermitted provider IDs or raw arguments (must be closed before DEL-12/DEL-08 acceptance)"
      },
      {
        "given": "a debug Router enrolled against staging with central's real authority: a Claude session (Haiku) asks for a permission and a person answers it at central; a delegate asks and its parent answers, and in a second run passes it on to the owner; the turn is stopped before the answer; a Cursor question is answered; and the same journey on the second host, recorded with the delivery",
        "expect": "for each answered request the reply is seen at the agent, once; for the stopped turn central shows the request stopped with its cause and the agent got the refusal only if its request could still be answered; nothing is made up on the Mac"
      }
    ],
    "checks": [
      "R44",
      "R13"
    ]
  }),
  defineRule({
    "id": "R45",
    "title": "Runtime approval_requests record workspace_id, origin_kind, and machine_id provenance",
    "statement": "Every runtime approval_requests row records workspace_id NOT NULL, origin_kind (machine_session or workspace_bot; renamed from switchboard_bot per initiative/D112), and machine_id required for machine_session and nullable for workspace_bot.",
    "governedBy": [
      "D36",
      "initiative/D112"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R46",
    "title": "Governance approvals live in dedicated state-machine-core tables outside approval_requests",
    "statement": "Governance approvals for workspace_collaborations and external_bot_workspace_grants use their own state-machine-core tables approved by Caller::Person, never mixed into runtime approval_requests.",
    "governedBy": [
      "D37"
    ],
    "serves": [
      "N3"
    ]
  }),
  defineRule({
    "id": "R47",
    "title": "RecordOwnerDecision one-tap approval commits decisionOwner work logs atomically",
    "statement": "RecordOwnerDecision allows a session to propose a decisionOwner work-log entry that Central commits atomically bound to Caller::Person approval.",
    "governedBy": [
      "D38"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineCheck({
    "id": "V12",
    "title": "Provenance fields, governance-table separation, and RecordOwnerDecision one-tap commit verified",
    "statement": "Both Central hosts prove approval_requests provenance validation, clean separation from governance tables, and atomic RecordOwnerDecision commits.",
    "journey": "index.html#DEL-14",
    "unverified": "Not yet built; covers 28 November D36-D38 additions without invalidating DEL-06 V6.",
    "cases": [
      {
        "given": "runtime approval raises for machine_session (with and without machine_id) and workspace_bot (with nullable machine_id), plus a raise missing workspace_id",
        "expect": "valid provenance commits workspace_id, origin_kind, and machine_id; missing workspace_id or machine_session without machine_id is refused in Rust before storage"
      },
      {
        "given": "workspace_collaborations and external_bot_workspace_grants governance transitions alongside runtime approval_requests queries",
        "expect": "governance rows live exclusively in their own state-machine-core tables approved by Caller::Person and never appear in approval_requests"
      },
      {
        "given": "a session proposing a RecordOwnerDecision draft approved by Caller::Person versus attempted directly by a session",
        "expect": "Caller::Person approval atomically commits the decisionOwner work-log entry bound to the approval while direct session approval is refused"
      }
    ],
    "checks": [
      "R45",
      "R46",
      "R47"
    ]
  }),
  ...parentApprovalsAndAuthHardening,
  ],
});
