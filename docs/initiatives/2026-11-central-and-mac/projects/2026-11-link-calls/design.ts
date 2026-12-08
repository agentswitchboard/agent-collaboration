import { defineDesign, defineRule, defineCheck, defineNeed } from './design-sdk.generated.ts';
import signinTransient5xxBackoff from './records/signin-transient-5xx-backoff.ts';

export default defineDesign({
  pages: [
    { "id": "overview", "title": "The Mac and central call each other", "href": "overview.html", "icon": "file" },
    { "id": "project", "title": "The Mac and central can call each other", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "requirements", "title": "Requirements", "href": "requirements.html", "icon": "users" },
    { "id": "specification", "title": "Specification", "href": "specification.html", "icon": "book-open" },
    { "id": "program-design", "title": "Program design", "href": "program-design.html", "icon": "stack" },
    { "id": "verification", "title": "Verification design", "href": "verification.html", "icon": "test-tube" },
    { "id": "home", "title": "Records carried over", "href": "moved-records.html", "icon": "file" }
  ],
  mapGroups: [],
  "acceptances": [
    {
      "deliverableId": "DEL-04",
      "build": "80a012e8d77a3c73e6de502d08ba61179fe87bd7",
      "evidence": "moved-records.html#DEL-04"
    },
    {
      "deliverableId": "DEL-13",
      "build": "6766fecb1dd175a9979401e2e862b313edbb6122",
      "evidence": "../2026-11-staging/v0.1.180-cutover-readiness.md"
    }
  ],
  records: [
    defineRule({
    "id": "R45",
    "title": "An enrolled Mac keeps one connection to central, and typed calls go both ways on it",
    "statement": "A Mac is enrolled once by a person through sign-in's device login and keeps its credential encrypted, never in plain text. A Router on an enrolled Mac dials central and is connected only when the socket is open, central has welcomed it as that machine, and central has acknowledged that run's registration on that connection. It keeps the connection alive, renews its token on the open link, and dials again by itself after a loss. Only central closing the link as revoked or inactive, or sign-in refusing a refresh for good, ends the enrollment; then dialling stops until the Mac is enrolled again, and the Router says which it was. A refusal at the dial, a refused renewal, or a fault in the set-up is not an ending. Over the connection each side can make a typed call and get a typed answer; a call the Router made ends as answered, refused, not reached or answer lost, and the link never sends it again; a call from central is handled once and its answer is dropped with its connection. While not connected, no new work that needs central starts and it is refused as central unavailable; work already waiting on central keeps waiting and nothing is decided locally. One Mac runs one Router. Nothing from before the change-over is read.",
    "governedBy": [
      "initiative/D6",
      "D38"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineCheck({
    "id": "V13",
    "title": "A real Mac enrolls, connects, registers its run, calls central and is called by it, with each failure ending as the design says",
    "statement": "A real Mac enrolls, connects, registers its run, calls central and is called by it, with each failure ending as the design says",
    "journey": "A real Mac enrolls, connects, registers its run, calls central and is called by it, with each failure ending as the design says",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the real enrollment client against a scripted sign-in playing each answer in turn, then two refresh owners racing, a failed local write after a rotation, a lost refresh answer, and a completion arriving after its enrollment was ended or replaced",
        "expect": "each answer leads to the state the design names; exactly one rotation per version; no token is given out before it is stored; an ended or replaced enrollment is never restored; nothing the client emitted contains a secret the server issued"
      },
      {
        "given": "the driver welcomed by the real central running inside the test, with registration held, refused, timed out, then acknowledged on the matching attempt, and new work attempted at each point",
        "expect": "work is refused at once with nothing written to the wire until this attempt's registration is acknowledged; an acknowledgement from an earlier connection opens nothing"
      },
      {
        "given": "at the dial: unauthorised then success with a newer token; unauthorised twice with a fresh token; central busy; a malformed address; accepted then closed as Revoked or Inactive before any welcome",
        "expect": "one refresh and one more dial; a visible fault with a long wait, not an ended enrollment; a wait and another dial; a fault that stops until corrected; the enrollment ended with its exact reason and no further dial"
      },
      {
        "given": "while connected: a renewal carried across the old deadline; a renewal central refuses; a renewal in flight when the link drops; the wall clock moved forward and back; the link closed as Expired",
        "expect": "the link stays up and a real call completes after the old deadline; a refused renewal keeps the last confirmed deadline and does not end the enrollment; a stale renewal answer extends nothing; no extra lifetime and no burst of refreshes; one refresh and a new dial"
      },
      {
        "given": "a call to central with the writer's custody forced on each side of its time limit and of a close, a typed refusal, and answers with the wrong name, target or number",
        "expect": "not reached only when the frame was provably withdrawn; otherwise answer lost; a refusal settles its own call from its reason alone; a mismatched answer settles nothing; no frame is sent twice or carried to a later connection"
      },
      {
        "given": "a call from central sent twice, sent with no handler, sent to another run, handled slowly while the heartbeat and a renewal continue, and with the connection dropped after the handler acted and before its answer",
        "expect": "the handler runs once; unknown and wrong-target refusals; the link stays alive; no answer is written on a later connection, central records answer lost, and the handler's own record shows one effect"
      },
      {
        "given": "the injected clock driving: a welcome withheld past its limit, two real heartbeats unanswered, repeated registration failures, and a limit due at the same instant as a valid reply",
        "expect": "a new attempt after the welcome limit; a reconnect only after two heartbeats that were actually sent; the wait growing across registration failures and starting over only on an acknowledged registration; the limit wins the tie"
      },
      {
        "given": "the same run after a reconnect, and the approval-holding part of the Host replaced inside one process",
        "expect": "the same run id registered again; then a new run id, with no handler of the old run reachable"
      },
      {
        "given": "one debug Router on a real Mac, enrolled by a person against staging, with the encrypted store and no plain-file store",
        "expect": "each state seen through the Router's status, never a token; still enrolled and connected after a restart; back after the network is cut and restored"
      }
    ],
    "checks": [
      "R45"
    ]
  }),
    defineNeed({
    "id": "U3",
    "title": "Messages and thread posts wait in a Mac outbox and leave on the minute mark",
    "statement": "Messages and thread posts wait in a Mac outbox and are sent together on the minute mark. The agent is told \"in outbox\" and gets a short receipt."
  }),
    defineNeed({
    "id": "U10",
    "title": "Central resends to a Router only when it reconnects",
    "statement": "Central resends to a Router only when that Router reconnects."
  }),
    defineNeed({
    "id": "U13",
    "title": "A Mac is admitted by a token from sign-in and renews it on the open connection",
    "statement": "A Mac is admitted to central by a token its sign-in issued, checked against a live enrollment, and can renew that token without dropping the connection."
  }),
    defineRule({
    "id": "R21",
    "title": "Central admits only an enrolled machine's token",
    "statement": "Central admits a connection only with a machine token its sign-in issued for that machine, and only while that machine is enrolled.",
    "serves": [
      "U13"
    ]
  }),
    defineRule({
    "id": "R22",
    "title": "The token is renewed on the open connection",
    "statement": "A Router renews its token on the open connection before it lapses; a lapsed connection is refused at its next frame.",
    "serves": [
      "U13"
    ]
  }),
    defineRule({
    "id": "R23",
    "title": "A Router reconnects on its own",
    "statement": "A Router that loses its connection reconnects on its own and resumes sending and receiving without an operator.",
    "serves": [
      "U3",
      "U10"
    ]
  }),
    defineCheck({
    "id": "V4",
    "title": "The connection",
    "statement": "The connection against the real central with the network cut and restored in a simulated network. What the Mac stores is checked in the Mac cutover project (its check V13), where rules R24 and R25 live.",
    "journey": "The connection",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "rule R21: Central admits only an enrolled machine's token",
        "expect": "A forged token, another machine's token and a revoked machine are each refused"
      },
      {
        "given": "rule R22: The token is renewed on the open connection",
        "expect": "A connection held past one token lifetime keeps working; one that fails to renew is refused"
      },
      {
        "given": "rule R23: A Router reconnects on its own",
        "expect": "Cut the network for two minutes: sends made meanwhile arrive after it returns"
      }
    ],
    "checks": [
      "R21",
      "R22",
      "R23"
    ]
  }),
  ...signinTransient5xxBackoff,
  ],
});
