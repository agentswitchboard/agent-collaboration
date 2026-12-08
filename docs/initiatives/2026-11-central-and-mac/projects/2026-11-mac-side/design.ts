import { defineDesign, defineNeed, defineRule, defineCheck, defineRealization } from './design-sdk.generated.ts';

export default defineDesign({
  "pages": [
    {
      "id": "home",
      "title": "The Mac side: the records",
      "href": "index.html",
      "icon": "stack"
    },
    {
      "id": "entities",
      "title": "Entities and the types that carry them",
      "href": "entities.html",
      "icon": "book-open"
    },
    {
      "id": "requirements",
      "title": "Requirements",
      "href": "requirements.html",
      "icon": "users"
    },
    {
      "id": "specification",
      "title": "Specification",
      "href": "specification.html",
      "icon": "book-open"
    },
    {
      "id": "program-design",
      "title": "Program design",
      "href": "program-design.html",
      "icon": "stack"
    },
    {
      "id": "verification",
      "title": "Verification design",
      "href": "verification.html",
      "icon": "test-tube"
    },
    {
      "id": "del-01",
      "title": "DEL-01: store and events crates",
      "href": "del-01-store-and-events.html",
      "icon": "package"
    },
    {
      "id": "del-06",
      "title": "DEL-06: the controller crate",
      "href": "del-06-controller-crate.html",
      "icon": "package"
    },
    {
      "id": "del-07",
      "title": "DEL-07: the provider interface",
      "href": "del-07-provider-interface.html",
      "icon": "plug"
    },
    {
      "id": "del-11",
      "title": "DEL-11: the read slice",
      "href": "del-11-read-slice.html",
      "icon": "package"
    },
    {
      "id": "del-08",
      "title": "DEL-08: where history ends, for Phase 2",
      "href": "del-08-observation-cut.html",
      "icon": "plug"
    },
    {
      "id": "del-09",
      "title": "DEL-09: the interface's types",
      "href": "del-09-door-types.html",
      "icon": "code"
    },
    {
      "id": "decision-session-name",
      "title": "Decision: what names a session",
      "href": "decision-session-name.html",
      "icon": "key"
    },
    {
      "id": "decision-provider-interface",
      "title": "Decision: the provider interface",
      "href": "decision-provider-interface.html",
      "icon": "path"
    },
    {
      "id": "decision-harness-interface-home",
      "title": "Decision: which crate holds the harness interface",
      "href": "decision-harness-interface-home.html",
      "icon": "path"
    },
    {
      "id": "decision-read-slice-admission",
      "title": "Decision: what the Phase 2 client may do before approvals exist",
      "href": "decision-read-slice-admission.html",
      "icon": "key"
    },
    {
      "id": "decision-remote-control-and-approvals",
      "title": "Decision: Codex Remote Control and the approval system",
      "href": "decision-remote-control-and-approvals.html",
      "icon": "key"
    },
    {
      "id": "del-13",
      "title": "DEL-13: the Mac's connection to central",
      "href": "del-13-mac-connection.html",
      "icon": "package"
    },
    {
      "id": "del-12",
      "title": "DEL-12: the approval core on the Mac",
      "href": "del-12-approval-core-on-the-mac.html",
      "icon": "package"
    },
    {
      "id": "decision-machine-id-home",
      "title": "Decision: where a Mac keeps its one id",
      "href": "decision-machine-id-home.html",
      "icon": "key"
    },
    {
      "id": "del-14",
      "title": "DEL-14: sessions through central, on the Mac",
      "href": "del-14-sessions-through-central.html",
      "icon": "package"
    },
    {
      "id": "decision-session-start-record",
      "title": "Decision: what the Mac writes down about a session",
      "href": "decision-session-start-record.html",
      "icon": "key"
    },
    {
      "id": "decision-enrollment-record-home",
      "title": "Decision: where the Mac keeps the state of its enrollment",
      "href": "decision-enrollment-record-home.html",
      "icon": "key"
    },
    {
      "id": "del-15c",
      "title": "Handing a kept message to its session (K3), with D40 and D41",
      "href": "del-15c-inbox-hand-over.html",
      "icon": "package"
    }
  ],
  "mapGroups": [],
  "acceptances": [],
  records: [],
});
