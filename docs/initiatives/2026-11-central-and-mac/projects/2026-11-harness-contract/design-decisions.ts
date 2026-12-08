import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D7",
    "title": "The three old client interfaces and both bridge commands are retired",
    "sources": [
      {
        "href": "moved-records.html#D7",
        "excerpt": "we are nto suign teh appserver -> apc shipm for clietn."
      },
      {
        "href": "moved-records.html#D7",
        "excerpt": "Retire it (recommended)"
      },
      {
        "href": "moved-records.html#D7",
        "excerpt": "yeah we dont need the nateive thing"
      }
    ],
    "statement": "The pass-through to the Codex app-server, the ACP interface with agent-collaboration acp, the app-server-shaped interface, and agent-collaboration native are retired. A terminal client is the Phase 2 work.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D7",
        "excerpt": "we are nto suign teh appserver -> apc shipm for clietn."
      }
    }
  }),
  defineRuling({
    "id": "D9",
    "title": "One session program, separate crates, clear boundaries",
    "sources": [
      {
        "href": "moved-records.html#D9",
        "excerpt": "A · One session program, with the seam kept clean"
      },
      {
        "href": "moved-records.html#D9",
        "excerpt": "seperate crates and clear baordanreis pelase."
      }
    ],
    "statement": "Everything about sessions runs in one program made of separate crates with boundaries the build enforces. The harness side can be lifted into its own program later.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D9",
        "excerpt": "seperate crates and clear baordanreis pelase."
      }
    }
  }),
  defineRuling({
    "id": "D11",
    "title": "One harness service; the deciding crate owns the interface",
    "sources": [
      {
        "href": "moved-records.html#D11",
        "excerpt": "our harness service talsk to all harness"
      },
      {
        "href": "moved-records.html#D11",
        "excerpt": "A · No. The deciding crate owns the interface; the providers implement it (recommended)"
      }
    ],
    "statement": "One harness service talks to every harness. The crate that decides declares the provider interface and cannot import the crate that implements it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D11",
        "excerpt": "our harness service talsk to all harness"
      }
    }
  }),
  defineRuling({
    "id": "D12",
    "title": "Codex through generated formats, no Codex crates imported",
    "sources": [
      {
        "href": "moved-records.html#D12",
        "excerpt": "the shcema lead shoud work on this we have a schema genaerion ssytem"
      }
    ],
    "statement": "Codex goes behind the same provider interface. Its message formats come from the schema generation system and no Codex crate is imported. The Schema Lead does this work.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D12",
        "excerpt": "the shcema lead shoud work on this we have a schema genaerion ssytem"
      }
    }
  }),
  defineRuling({
    "id": "D14",
    "title": "Codex Remote Control stays on for now",
    "sources": [
      {
        "href": "moved-records.html#D14",
        "excerpt": "we can turn it off later, its usefkul for me for now"
      }
    ],
    "statement": "Codex's own Remote Control stays switched on for the Router's Codex until the owner turns it off.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D14",
        "excerpt": "we can turn it off later, its usefkul for me for now"
      }
    }
  }),
  defineRuling({
    "id": "D15",
    "title": "The Router says what close is, and never changes queue into steer",
    "sources": [
      {
        "href": "moved-records.html#D15",
        "excerpt": "its what we tell it we control wthorkuhg our router what close is."
      },
      {
        "href": "moved-records.html#D15",
        "excerpt": "Refuse, and say why (recommended"
      },
      {
        "href": "moved-records.html#D15",
        "excerpt": "i think later rotuer can offer it sown memroy queue"
      }
    ],
    "statement": "For a Codex session the Router defines close. A request to queue on a Codex with no queue is refused with the caller's alternatives named. A queue of the Router's own is a later option.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D15",
        "excerpt": "its what we tell it we control wthorkuhg our router what close is."
      }
    }
  }),
  defineRuling({
    "id": "D17",
    "title": "The whole picture is right",
    "sources": [
      {
        "href": "moved-records.html#D17",
        "excerpt": "The whole picture looks good"
      }
    ],
    "statement": "The picture on the Router side plan page is confirmed: callers, one interface, four interfaces, one harness controller, providers behind its interface, agent programs below.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "moved-records.html#D17",
        "excerpt": "The whole picture looks good"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D19",
    "title": "What a paired Codex client does is recorded, not ruled on",
    "sources": [
      {
        "href": "moved-records.html#D19",
        "excerpt": "recorded as resolved elsewhere"
      }
    ],
    "statement": "A turn started from a paired Codex client counts as a running turn. The Router's own rules apply only to requests that come through the Router. A permission request resolved by a paired client is recorded as resolved elsewhere, without naming who.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner kept Remote Control on (D14) and read this treatment on the answers page without confirming it by name. Codex does not say who resolved a request, so the Router cannot attribute it.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D21",
    "title": "The two mode rules are scoped by cause",
    "sources": [
      {
        "href": "moved-records.html#D21",
        "excerpt": "Scoped by cause they do not"
      }
    ],
    "statement": "A reopened session whose saved mode could not be confirmed stays usable and permits nothing on the unconfirmed value. A requested change of setting that may have been sent holds later prompts until settled or accepted. A change known not to have been sent holds nothing.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The session-control design keeps a reopened session usable when its saved mode is unconfirmed; the 18 November design holds prompts after an ambiguous change of setting. Each is right for its own cause, and the Schema Lead proposed scoping them that way.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D22",
    "title": "A managed Codex keeps refusing permission requests until central's approvals exist",
    "sources": [
      {
        "href": "moved-records.html#D22",
        "excerpt": "This work keeps that behaviour exactly"
      }
    ],
    "statement": "This work keeps the refusals at main exactly, kind by kind, and decides no approval on the Mac.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner decided on 19 November that approvals are central's. Central's approvals are not built, and the Router at main refuses each kind of Codex request in the form that grants nothing.",
      "decidedOn": "2026-11-21",
      "sourceKind": "contract",
      "source": {
        "href": "moved-records.html#D22",
        "excerpt": "This work keeps that behaviour exactly"
      }
    }
  }),
  defineRuling({
    "id": "D26",
    "title": "The provider interface is a small trait, and each harness keeps its own mechanics behind it",
    "sources": [
      {
        "href": "../2026-11-mac-side/decision-provider-interface.html#harness-contract/D26",
        "excerpt": "Use traits, yes? So yes."
      }
    ],
    "statement": "B: the provider interface is a small Rust trait declared by the controller crate (open, send, cancel, apply a setting, answer a request, release, and facts coming back), and each harness implements it and keeps its own mechanics behind it. Its abstractions must work with ACP, the Codex app-server and the Claude Code SDK. Corrected 22 November 2026 after reading the source and shown to the owner on the D33 page: the deciding code decides what is offered and what is withdrawn, and the check-and-send runs inside each harness under its own connection lock, written once as shared code; and by D33 the trait is declared in a small crate underneath both sides, not in the controller crate.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "../2026-11-mac-side/decision-provider-interface.html#harness-contract/D26",
        "excerpt": "Use traits, yes? So yes."
      }
    }
  }),
  defineRuling({
    "id": "D54",
    "title": "Claude Code is driven through its SDK",
    "sources": [
      {
        "href": "moved-records.html#D54-source",
        "excerpt": "Just do sdk then for Claude code",
        "verbatim": true
      },
      {
        "href": "moved-records.html#D54-source",
        "excerpt": "Yes, use Claude SDK.",
        "verbatim": true
      }
    ],
    "supersedes": "mac-side/D13",
    "statement": "The structure is built with Codex over its app-server, Claude Code through its SDK, and Cursor and the other ACP agents over ACP; Antigravity is added afterwards as a new provider.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "moved-records.html#D54-source",
        "excerpt": "Just do sdk then for Claude code",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D75",
    "title": "The Router controls the sign-in of Cursor and Antigravity; Cursor stays on ACP",
    "sources": [
      {
        "href": "index.html#D75-source",
        "excerpt": "yes for agy i do want us to control lgoin",
        "verbatim": true,
        "shown": "Yes, for Antigravity I do want us to control the login."
      },
      {
        "href": "index.html#D75-source",
        "excerpt": "we will jsut keep cusor acp i dont want to go into sdk",
        "verbatim": true,
        "shown": "We will just keep Cursor on ACP; I don’t want to go into the SDK."
      }
    ],
    "statement": "The Router controls the sign-in of Cursor and of Antigravity, one credential store per account that the Router owns, and neither depends on the login the Mac already has for that program. Cursor is driven over ACP, as D54 says; its SDK is not used, because it gives a person no way to approve what the agent does.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D75-source",
        "excerpt": "we will jsut keep cusor acp i dont want to go into sdk",
        "verbatim": true,
        "shown": "We will just keep Cursor on ACP; I don’t want to go into the SDK."
      }
    }
  }),
  defineChoice({
    "id": "D60",
    "title": "When the Router says done, is it done?",
    "sources": [
      {
        "href": "decision-what-a-success-answer-guarantees.html#the-choice",
        "excerpt": "The choice"
      }
    ],
    "question": "The Router tells a caller that something is finished, the caller sends its next request straight away, and that request goes wrong because the Router was not quite finished. It happened in three places last night; one is repaired. Do you want one promise that covers all of them: when the Router says done, the next request works?",
    "options": [
      {
        "id": "one-rule",
        "title": "One promise: when the Router says done, the next request works. The two remaining cases are fixed now"
      },
      {
        "id": "fix-each",
        "title": "No promise: a case is repaired when it makes something fail"
      },
      {
        "id": "callers-retry",
        "title": "Done may be a little early; callers wait and retry"
      }
    ],
    "recommended": {
      "option": "one-rule",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "../../decisions-2026-12-04-evening-review.html#settled-d4a-done",
        "excerpt": "review c21692f2",
        "verbatim": true
      },
      "chosen": "one-rule",
      "decision": "One universal promise: the Router never replies done until its declared settling state completes the required join, SQLite save, or publish so the very next caller request works immediately."
    }
  }),
  defineChoice({
    "id": "D80",
    "title": "May the crate every harness shares use our state machine library?",
    "sources": [
      {
        "href": "decision-shared-crate-and-state-machine-library.html#harness-crates",
        "excerpt": "The crates around a harness, and the one new dependency"
      }
    ],
    "question": "The Router's own record of what is on offer to an agent, which runs are closing and which turn owns a request is moving out of ACP's code into the crate every harness shares, written as three declared state machines. Your layer table lets that crate use one crate of ours, the contracts. May it also use state-machine-core, the library our machines are written with?",
    "options": [
      {
        "id": "allow",
        "title": "Yes: the shared crate may use the state machine library"
      },
      {
        "id": "other-home",
        "title": "No: its row stays as it is, and the record lives in a crate I name"
      }
    ],
    "recommended": {
      "option": "allow",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "decision-shared-crate-and-state-machine-library.html#D80-source",
        "excerpt": "yeah becuse sataste amchien lbiary is common infra crate",
        "verbatim": true,
        "shown": "Yeah, because the state machine library is a common infra crate."
      },
      "chosen": "allow",
      "decision": "The crate every harness shares, switchboard-harness-shared-mechanics, may use state-machine-core, because the state machine library is a common infrastructure crate."
    }
  }),
  defineRuling({
    "id": "D82",
    "title": "The ACP harness hardcodes no agent: an agent is a parameter, built in or passed in from configuration",
    "sources": [
      {
        "href": "index.html#D82-source",
        "excerpt": "acp for gemini and acp for claude should not be hardcoded for cursor anyways",
        "verbatim": true,
        "shown": "ACP for Gemini and ACP for Claude should not be hardcoded for Cursor anyway."
      },
      {
        "href": "index.html#D82-source",
        "excerpt": "it shoud take paramter and be open plugable.",
        "verbatim": true,
        "shown": "It should take a parameter and be open and pluggable."
      },
      {
        "href": "index.html#D82-source",
        "excerpt": "i shoukdl able to ahve certain ones built in descrimtan uknion or passed in kcusotm form configknow?",
        "verbatim": true,
        "shown": "I should be able to have certain ones built in, as a discriminated union, or passed in in custom form from config, you know?"
      },
      {
        "href": "index.html#D82-source",
        "excerpt": "whats the point of the acp if eveyrting is custom to one impemeation?",
        "verbatim": true,
        "shown": "What's the point of ACP if everything is custom to one implementation?"
      }
    ],
    "statement": "The ACP harness speaks the protocol once and names no agent. Which agent it drives, and everything particular to that agent, is given to it as a parameter. An agent is one of a closed list of built-in agents, chosen by name, or a custom agent described in configuration. Adding an agent changes no code inside the ACP harness. This holds for every agent on ACP at any time, including one that is due to leave it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D82-source",
        "excerpt": "it shoud take paramter and be open plugable.",
        "verbatim": true,
        "shown": "It should take a parameter and be open and pluggable."
      }
    }
  }),
  defineRuling({
    "id": "D83",
    "title": "We decide what the Router supports; Antigravity runs on standard ACP with a working steer; a steer goes only into a running turn",
    "sources": [
      {
        "href": "index.html#D83-source",
        "excerpt": "we dont really want to skupor tplan and noder mode we deice what to skupport?",
        "verbatim": true,
        "shown": "We don't really want to support plan and other modes; we decide what to support."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "so do we want acp for antigravity owith teh standard with makign srue steer works",
        "verbatim": true,
        "shown": "So we want ACP for Antigravity with the standard, making sure steer works."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "(steer is when the agent is runnign then it steers).",
        "verbatim": true,
        "shown": "(Steer is when the agent is running; then it steers.)"
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "if nto we provide error and why and what is proper sate transion yes)",
        "verbatim": true,
        "shown": "If not, we provide the error and why and what the proper state transition is, yes."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "qeutsion are important.",
        "verbatim": true,
        "shown": "Questions are important."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "ask and quetiosn are the same type of thing.",
        "verbatim": true,
        "shown": "An ask and a question are the same type of thing."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "async quetison are one thing we wnt to sukpoprt.",
        "verbatim": true,
        "shown": "Async questions are one thing we want to support."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "im not certain we nee dto support todos",
        "verbatim": true,
        "shown": "I'm not certain we need to support to-dos."
      },
      {
        "href": "index.html#D83-source",
        "excerpt": "no we dont need todo its lame",
        "verbatim": true,
        "shown": "No, we don't need to-do; it's lame."
      }
    ],
    "statement": "The Router's own contract says what is supported. Something an agent offers beyond the standard is carried only where we choose to carry it. Chosen: a person's approval, which is one thing; and a question an agent asks, where an ask and a question are the same kind of thing and are answered asynchronously. Not chosen: plan mode, and to-do lists. Antigravity runs on the ACP harness with the standard protocol, and steering must work there. A steer is for an agent that is running: with no running turn, or on an agent that cannot steer, nothing is done in its place and the caller is told the error, why, and the valid moves.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D83-source",
        "excerpt": "(steer is when the agent is runnign then it steers).",
        "verbatim": true,
        "shown": "(Steer is when the agent is running; then it steers.)"
      }
    }
  }),
  defineRuling({
    "id": "D84",
    "title": "Skills, compaction, plugins, sub-agents and the Router's own tools are supported on every harness",
    "sources": [
      {
        "href": "index.html#D84-source",
        "excerpt": "skills and compaction are crkucial yes.",
        "verbatim": true,
        "shown": "Skills and compaction are crucial, yes."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "we need our router stool allweod in antigravity via tools or mcp .",
        "verbatim": true,
        "shown": "We need our Router's tools allowed in Antigravity, via tools or MCP."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "what else is cursual like skilsl and compaciton and lugins?",
        "verbatim": true,
        "shown": "What else is crucial, like skills and compaction and plugins?"
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "all thos thign are very imporant",
        "verbatim": true,
        "shown": "All those things are very important."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "subagents shodu be skupportede",
        "verbatim": true,
        "shown": "Sub-agents should be supported."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "codemode shodu be skuporte dmcp shodu be skuported.",
        "verbatim": true,
        "shown": "Code mode should be supported; MCP should be supported."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "mcp is curcial.",
        "verbatim": true,
        "shown": "MCP is crucial."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "othe rnorma bash and tools like harness tools are imporotant or web serach or whatever the hrensses kuse",
        "verbatim": true,
        "shown": "Other normal bash and tools, like harness tools, are important, or web search, or whatever the harnesses use."
      },
      {
        "href": "index.html#D84-source",
        "excerpt": "i mean we need to make sure we use the sup0orted code mode and mcp server for it and we configure it proeprly when startin the harness for each harness",
        "verbatim": true,
        "shown": "I mean we need to make sure we use the supported code mode and MCP server for it, and we configure it properly when starting the harness, for each harness."
      }
    ],
    "statement": "Skills and compaction are crucial and stay supported. Plugins are supported. Sub-agents are supported. MCP is crucial and supported, and code mode is supported: for each harness the Router uses that harness's own supported code mode and the MCP server for it, and configures both properly when it starts the harness. A harness's own tools (its shell, its file tools, web search, whatever it uses) are important and are carried. The Router's own tools must be usable by an agent on every harness, Antigravity included, as tools or through MCP. What else belongs on this list is to be found by looking at OpenCode, ACP, Codex, Cursor, Antigravity and Pi, mapped out concretely, and shown to the owner.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D84-source",
        "excerpt": "skills and compaction are crkucial yes.",
        "verbatim": true,
        "shown": "Skills and compaction are crucial, yes."
      }
    }
  }),
  defineRuling({
    "id": "D85",
    "title": "More that the Router supports: the common things most harnesses have, and fork, rename, rewind, a queue, cost, image generation and schema-constrained replies",
    "sources": [
      {
        "href": "index.html#D85-source",
        "excerpt": "i agree with what you said for support now.",
        "verbatim": true,
        "shown": "I agree with what you said for support now."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "fork yes, rename yes, rewind yes,.",
        "verbatim": true,
        "shown": "Fork yes, rename yes, rewind yes."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "queue is shoud be skuproted.",
        "verbatim": true,
        "shown": "A queue should be supported."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "cost and iamge generateion yes.",
        "verbatim": true,
        "shown": "Cost and image generation, yes."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "browser use if there.",
        "verbatim": true,
        "shown": "Browser use, if it is there."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "schema cosntrain replies yes.",
        "verbatim": true,
        "shown": "Schema-constrained replies, yes."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "i dotn want message to be sent in the queue by default is what i meant.",
        "verbatim": true,
        "shown": "I don't want messages to be sent in the queue by default, is what I meant."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "so dotn get confsued with harness what it skupsorts and the featusre w enee dto skupport as a cleint of the harness?",
        "verbatim": true,
        "shown": "So don't get confused between what a harness supports and the features we need to support as a client of the harness."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "pkugins an dksills for sure.",
        "verbatim": true,
        "shown": "Plugins and skills, for sure."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "yes fork and rewwin and rename fo rsure.",
        "verbatim": true,
        "shown": "Yes, fork and rewind and rename, for sure."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "okk for the rest we can do thes and do ethe rest later.",
        "verbatim": true,
        "shown": "OK, for the rest: we can do these and do the rest later."
      },
      {
        "href": "index.html#D85-source",
        "excerpt": "iw aten subagenets stuff bkut htis is godo enoguh we can ad dmroe aslter. or make them non implemented. ir fit seasy allwo acess to them right /",
        "verbatim": true,
        "shown": "I want the sub-agents stuff, but this is good enough; we can add more later, or make them not implemented. Or if it's easy, allow access to them, right?"
      }
    ],
    "statement": "The list is of what the Router must do as a client of a harness, which is not the same as what a harness can do by itself. A queue is something a caller asks for; nothing is queued by default. This list is enough for now: what is on it is built; anything beyond it comes later, and until then it is either answered as not implemented, or, where a harness already gives it and passing it through is easy, simply allowed. Sub-agents are wanted. Also supported, on the Lead's list the owner agreed to: images and files attached to a prompt; more than one working folder; the output in order, with which sub-agent is speaking; context and token usage; slash commands apart from skills; permission presets and sandbox, with which one means full access; quota and rate-limit resets; and a truthful account of work that keeps running after a turn ends. And by his own words: forking, renaming and rewinding a session; a queue of inputs; cost; image generation; schema-constrained replies; and browser use on a harness that has it. Hooks are the harness's own.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D85-source",
        "excerpt": "i agree with what you said for support now.",
        "verbatim": true,
        "shown": "I agree with what you said for support now."
      }
    }
  }),
  defineRuling({
    "id": "D86",
    "title": "Structure before expedience: no extra crate for a test fixture; controller moves cleanly out of the Host",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#harness-D86",
        "excerpt": "Structure before expedience"
      }
    ],
    "statement": "Structure comes before expedience: do not add an extra crate to keep a test fixture compiling; PR #471 stays closed and the controller moves cleanly out of the Host.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#harness-D86",
        "excerpt": "Structure before expedience"
      }
    }
  }),
  defineRuling({
    "id": "D87",
    "title": "Antigravity on ACP must run its Neon model with working steer (distinct from 1.5.18 Hydrogen Low probe observations)",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#harness-D87",
        "excerpt": "Antigravity must work on ACP with its Neon model"
      }
    ],
    "statement": "Extending D83, Antigravity must run on ACP with its Neon model and working steer; this owner requirement stays distinct from earlier 1.5.18 Hydrogen Low probe observations (where the Router-specific steer RPC returned -32601 method-not-found, HTTP MCP transport capability was unadvertised in that hello triggering the Router's HTTP injection gate while stdio MCP injection was observed, and session load reset the model).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#harness-D87",
        "excerpt": "Antigravity must work on ACP with its Neon model"
      }
    }
  }),
  defineRuling({
    "id": "D88",
    "title": "Busy-steer refusal returns structured session state and valid transitions; summary/differences tracked as follow-up",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#harness-D88",
        "excerpt": "Review 9, 11a-session-control"
      }
    ],
    "statement": "A busy-steer refusal returns structured session state and valid transitions, and summary/differences (11c) is tracked as a follow-up deliverable.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-20",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#harness-D88",
        "excerpt": "Review 9, 11a-session-control"
      }
    }
  }),
];
