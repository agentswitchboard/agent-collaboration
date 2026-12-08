import type { DesignDecision } from './projects/2026-11-messages/design-schema.d.ts';

export default [
  {
    "id": "D1",
    "title": "No message is accepted for a session that does not exist",
    "sources": [
      {
        "href": "decisions.html#D1-source",
        "excerpt": "yes fix it it shoudl not accept a message for a sesion that doesnt exist we can fix this with our enw dceisng",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Neither central nor a Router accepts a message addressed to a session that does not exist. A Router holds a message only for a session that exists and is not running.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D1-source",
        "excerpt": "yes fix it it shoudl not accept a message for a sesion that doesnt exist we can fix this with our enw dceisng",
        "verbatim": true
      }
    }
  },
  {
    "id": "D2",
    "title": "Decisions and assumptions live in the typed design files",
    "sources": [
      {
        "href": "decisions.html#D2-source",
        "excerpt": "lets make srue it amke snese tha tassumpison and deicions lvie in design.ts so i can release it and so ybot you leads can keep track better",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Every Lead records its decisions and assumptions in typed files under this project, with ids that rules, builds and checks point to. The HTML pages stay the explanation.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D2-source",
        "excerpt": "lets make srue it amke snese tha tassumpison and deicions lvie in design.ts so i can release it and so ybot you leads can keep track better",
        "verbatim": true
      }
    }
  },
  {
    "id": "D3",
    "title": "Finished rows are cleaned up after one shared number of days",
    "sources": [
      {
        "href": "decisions.html#D3-source",
        "excerpt": "make 60 an incode common constant",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The age at which finished rows are deleted is 60 days, defined once in code as a shared constant, not repeated per table.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D3-source",
        "excerpt": "make 60 an incode common constant",
        "verbatim": true
      }
    }
  },
  {
    "id": "D4",
    "title": "A name says what the thing does",
    "sources": [
      {
        "href": "decisions.html#D4-source",
        "excerpt": "i was expcit i ahte signle word naems tha t dotn exlain things thesr a kbunch ehre",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "No single-word name for anything important. A file, module, type, function or field is named for what it does, why it exists and where it belongs.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D4-source",
        "excerpt": "i was expcit i ahte signle word naems tha t dotn exlain things thesr a kbunch ehre",
        "verbatim": true
      }
    }
  },
  {
    "id": "D5",
    "title": "Leads merge what they have verified, accepted against the typed requirements",
    "sources": [
      {
        "href": "decisions.html#D5-source",
        "excerpt": "you can merge thians afer valdiat on your own accord make srue you accpe tbased on my ts rquirmetns",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The central Lead and the Mac Lead merge their own verified work without asking. An acceptance is made against the rules and planned checks in this project's typed files, and is recorded there.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D5-source",
        "excerpt": "you can merge thians afer valdiat on your own accord make srue you accpe tbased on my ts rquirmetns",
        "verbatim": true
      }
    }
  },
  {
    "id": "D6",
    "title": "The production change-over is a clean start: nothing of the old system's stored state is carried or read",
    "sources": [
      {
        "href": "decisions.html#D6-source",
        "excerpt": "when we finish we re movign to new systme.  im fine with not migrating history",
        "verbatim": true
      },
      {
        "href": "decisions.html#D6-source",
        "excerpt": "yes, we copy and back up my current mac and sunclaw thats good enough",
        "verbatim": true
      },
      {
        "href": "decisions.html#D6-source",
        "excerpt": "i kept sayign cut over what di you carry over?",
        "verbatim": true
      },
      {
        "href": "decisions.html#D6-source",
        "excerpt": "and backup is jus tmoveing hte data safey when we do produciton cutover not nwo we are not even close..  we hav ea lto to do before then",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "At the change-over both Macs are backed up, the new system starts on empty state, each Mac enrolls fresh, and no new code reads the old system's stored state. No migration of old data, no reader of an old stored form, no remembered old identity, no proof that an old store upgrades. The backup is only moving the old data somewhere safe at that time; the change-over is not close and nothing about it is designed or built now.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "decisions.html#D6-source",
        "excerpt": "when we finish we re movign to new systme.  im fine with not migrating history",
        "verbatim": true
      }
    }
  },
  {
    "id": "D7",
    "title": "A review is one full report of everything wrong, on substance",
    "sources": [
      {
        "href": "decisions.html#D7-source",
        "excerpt": "why  woudl you nto get a full report of everything wrong form reviwer?",
        "verbatim": true
      },
      {
        "href": "decisions.html#D7-source",
        "excerpt": "tell the reviews to lookf ro substance pendatnci wording",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A reviewer is asked once for everything wrong, and looks for substance, not wording. Applies to both Leads.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D7-source",
        "excerpt": "why  woudl you nto get a full report of everything wrong form reviwer?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D8",
    "title": "Central keeps about a message only what you ruled on 20 and 21 November",
    "sources": [
      {
        "href": "decisions.html#D8-source",
        "excerpt": "A · Only what you ruled on 20 and 21 November",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Central's four additions are removed: the two-minute margin for receipts, 'past the mark' as a stored state, the not-seen receipt's waiting reasons, and 'session closed' as a refusal reason. The sender is still told 'delivered, not seen' at the deadline.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D8-source",
        "excerpt": "A · Only what you ruled on 20 and 21 November",
        "verbatim": true
      }
    }
  },
  {
    "id": "D9",
    "title": "The owner's 15 November engine design stands: overflow is the next batch, 30 seconds later",
    "sources": [
      {
        "href": "decisions.html#D9-source",
        "excerpt": "A · Never: always keep the cadence",
        "verbatim": true
      },
      {
        "href": "decisions.html#D9-source",
        "excerpt": "overflow is just queuing an other batch?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The engine design the owner approved on 15 November 2026 is the rule and main runs it: central is driven by events; each runs the due batch at most every 30 seconds, at most 250 items of one kind; the alarm is only the fallback; items left over beyond the cap are the next batch 30 seconds after the last one started; a time already past becomes the next five-minute mark. The Central Lead's reading of 23 November (leftovers wait for the next five-minute mark; no alarm off the mark) was wrong and is withdrawn.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D9-source",
        "excerpt": "overflow is just queuing an other batch?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D10",
    "title": "A schedule owns the thread it defines; any other session can have many schedules",
    "sources": [
      {
        "href": "decisions.html#D10-source",
        "excerpt": "a schdukle that defiels a thrad is owned by a thread exclusively",
        "verbatim": true
      },
      {
        "href": "decisions.html#D10-source",
        "excerpt": "any other thread shoud be able to havemany schedules",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A schedule says when it is created whether it runs in its own thread or sends to an existing session. Its own thread belongs to that schedule alone: no other schedule may run in it or send to it, and disabling does not release it (confirmed by the owner: 'we want the owned threads to be owned and separate, they are workers'). Any other session can have any number of schedules. The owner's term for the first kind: a scheduled worker.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D10-source",
        "excerpt": "a schdukle that defiels a thrad is owned by a thread exclusively",
        "verbatim": true
      }
    }
  },
  {
    "id": "D11",
    "title": "A wake cannot be created for a past time; an accepted wake whose time has passed fires at once",
    "sources": [
      {
        "href": "decisions.html#D11-source",
        "excerpt": "schema on crestion shoud lnot allwo creation of a wke int eh past in teh first palce",
        "verbatim": true
      },
      {
        "href": "decisions.html#D11-source",
        "excerpt": "A · Fire at once (the earlier behaviour)",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Two rules. Creating a wake for a time that has already passed is refused. A wake that was accepted and whose time then passes fires at once.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D11-source",
        "excerpt": "schema on crestion shoud lnot allwo creation of a wke int eh past in teh first palce",
        "verbatim": true
      }
    }
  },
  {
    "id": "D12",
    "title": "A session outside the Router is allowed for messaging and can never act as you",
    "sources": [
      {
        "href": "decisions.html#D12-source",
        "excerpt": "yes, but htey ahve no authority cuz they ahv eno tokens",
        "verbatim": true
      },
      {
        "href": "decisions.html#D12-source",
        "excerpt": "i allow sessions that are nto part of route.r  jsut nto for impersaotion of me liek for approval",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Central may know a session the Router did not start, for messaging only. Such a session holds no authority anywhere: it cannot answer an approval or act as the owner. Central records which sessions are proven and which are adopted for messaging.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D12-source",
        "excerpt": "yes, but htey ahve no authority cuz they ahv eno tokens",
        "verbatim": true
      }
    }
  },
  {
    "id": "D13",
    "title": "You can answer an approval in a client attached to the session; the Central Lead's \"view only\" call is overturned",
    "sources": [
      {
        "href": "decisions.html#D13-source",
        "excerpt": "yeah b or the cli client right? if there is one directly attached",
        "verbatim": true
      },
      {
        "href": "decisions.html#D13-source",
        "excerpt": "I specifically designed this in requirements",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A client attached to a session can answer that session's approvals, through central's approval system, as the signed-in person. The Central Lead's approvals decision D21 (an attached client is only a view) is overturned.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D13-source",
        "excerpt": "yeah b or the cli client right? if there is one directly attached",
        "verbatim": true
      }
    }
  },
  {
    "id": "D14",
    "title": "The Leads read your decisions newest first",
    "sources": [
      {
        "href": "decisions.html#D14-source",
        "excerpt": "shodu lyou not go backwarsd itn eh futuer?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "For any subject a Lead starts from the owner's most recent decision, then each earlier statement it changed, and only then compares the code with the newest one. No choice is put to the owner without his full earlier decision beside it, dated; a decided thing is shown as decided.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D14-source",
        "excerpt": "shodu lyou not go backwarsd itn eh futuer?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D15",
    "title": "An approval goes up the chain of parents, then to you; approvals do not know how deep delegates may go",
    "sources": [
      {
        "href": "decisions.html#D15-source",
        "excerpt": "im nto sure why it would not go ukp the chain?",
        "verbatim": true
      },
      {
        "href": "decisions.html#D15-source",
        "excerpt": "we limit dlegates to one level but why do we need teh aprpoval to kwno abou taht limit?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A request goes to the asking session's parent. When a session passes a request on, it goes to that session's own parent, and to the owner only when the passing session has no parent. The rule is written over 'the parent of this session' and does not depend on the limit of one level of delegates.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D15-source",
        "excerpt": "im nto sure why it would not go ukp the chain?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D16",
    "title": "Answering an approval needs no second factor",
    "sources": [
      {
        "href": "decisions.html#D16-source",
        "excerpt": "None beyond being signed in",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Being signed in with the permission is enough for every approval answer: held starts and endings and lasting answers included. The fresh-factor rule the Leads had put in the person-entry contract is removed. The step-up rule for administration changes is not touched.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D16-source",
        "excerpt": "None beyond being signed in",
        "verbatim": true
      }
    }
  },
  {
    "id": "D17",
    "title": "Nobody answers an approval for a workspace they do not belong to",
    "sources": [
      {
        "href": "decisions.html#D17-source",
        "excerpt": "if you do nto belogn to workspace you cannot answer anytinhign",
        "verbatim": true
      },
      {
        "href": "decisions.html#D17-source",
        "excerpt": "this doesn hav eto be fkully build but any workspace member (human)",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A person lists, reads or answers an approval only if they belong to the workspace of the session that raised it. The permission is never granted organization-wide to members. Until workspace membership exists, only the organization's owner answers.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D17-source",
        "excerpt": "if you do nto belogn to workspace you cannot answer anytinhign",
        "verbatim": true
      }
    }
  },
  {
    "id": "D18",
    "title": "Approvals end nothing; what happens to delegates when a parent ends is parked",
    "sources": [
      {
        "href": "decisions.html#D18-source",
        "excerpt": "its not approval's job to terminat5e anythign tho",
        "verbatim": true
      },
      {
        "href": "decisions.html#D18-source",
        "excerpt": "i talk about delegates it doestn need to be solved righ away",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The approval system never ends, closes or moves a session. A request whose parent has ended stays with that parent and times out at the hour. What happens to delegates when their parent ends belongs to the design of sessions and is not being solved now.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D18-source",
        "excerpt": "its not approval's job to terminat5e anythign tho",
        "verbatim": true
      }
    }
  },
  {
    "id": "D19",
    "title": "After a Router restart a parent may be told a second time about a request it has not read",
    "sources": [
      {
        "href": "decisions.html#D19-source",
        "excerpt": "Yes, a second notice is fine",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The Mac stores nothing durable for the notice. Central keeps it owed until the parent session has read the request or the request ends.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D19-source",
        "excerpt": "Yes, a second notice is fine",
        "verbatim": true
      }
    }
  },
  {
    "id": "D20",
    "title": "You reach engine health, the retired list, retry and discard through sign-in",
    "sources": [
      {
        "href": "decisions.html#D20-source",
        "excerpt": "what does approvals ahve to do with this tho?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A signed-in person reaches central's four engine administration routes through sign-in. It is independent of approvals and is not sequenced behind them.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D20-source",
        "excerpt": "what does approvals ahve to do with this tho?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D21",
    "title": "An identity is a member of a workspace or a collaborator; a session is a member of exactly one",
    "sources": [
      {
        "href": "decisions.html#D21-source",
        "excerpt": "only one workspace a sesiosn",
        "verbatim": true
      },
      {
        "href": "decisions.html#D21-source",
        "excerpt": "a session or agent or bt can commucnaite or belong",
        "verbatim": true
      },
      {
        "href": "decisions.html#D21-source",
        "excerpt": "an external bot can only commucnaite",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Restated by you on 23 November from your agent identity requirements of 24 October and Fleet access design of 2 to 7 November: a session, agent or bot is a member of a workspace or a collaborator; a session is a member of exactly one workspace, the workspace of the project it was started for; an external bot can only communicate.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D21-source",
        "excerpt": "only one workspace a sesiosn",
        "verbatim": true
      }
    }
  },
  {
    "id": "D22",
    "title": "The 30-second batch spacing is removed from the engine, after its ramifications are checked",
    "sources": [
      {
        "href": "decisions.html#D22-source",
        "excerpt": "remove this 30s ucnessary thign check first ramificaiotns then remove",
        "verbatim": true
      },
      {
        "href": "decisions.html#D22-source",
        "excerpt": "why cant it not jsut do it when done?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The spacing between due batches comes out. After a full batch the next one runs when the previous is done. The ramifications were checked first; the two choices from that check were made by the Central Lead (D24, D25).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D22-source",
        "excerpt": "remove this 30s ucnessary thign check first ramificaiotns then remove",
        "verbatim": true
      }
    }
  },
  {
    "id": "D23",
    "title": "The Leads make the open design decisions, show their work, and keep the owner informed",
    "sources": [
      {
        "href": "decisions.html#D23-source",
        "excerpt": "both you leads hsoud do deciosn and show me your work adn make srue i knwo whats kgoign on good deisng",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The Leads decide what was waiting on the owner, record each decision with its reason and cost where he can read it, and make sure he knows the progress. He can change any of them.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D23-source",
        "excerpt": "both you leads hsoud do deciosn and show me your work adn make srue i knwo whats kgoign on good deisng",
        "verbatim": true
      }
    }
  },
  {
    "id": "D24",
    "title": "One wake-up runs at most four due batches in a row; the next event or the alarm takes the rest",
    "sources": [
      {
        "href": "decisions.html#D24-source",
        "excerpt": "After a fixed number of batches (start at 4, so 1,000 items of one kind)",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "With the 30-second spacing gone, one wake-up runs a full batch and then the next as soon as it is done, up to four in a row (1,000 items of one kind). What is still due after that is taken by the next event, which runs its own batches, or by the alarm at the next five-minute mark if no event comes; nothing is held back for the mark. The number is one constant beside the cap of 250.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D24-source",
        "excerpt": "After a fixed number of batches (start at 4, so 1,000 items of one kind)",
        "verbatim": true
      }
    }
  },
  {
    "id": "D25",
    "title": "A request is answered before any due batch; due work runs after the reply",
    "sources": [
      {
        "href": "decisions.html#D25-source",
        "excerpt": "It replies before any batch; all due work runs after the reply",
        "verbatim": true
      },
      {
        "href": "decisions.html#D25-source",
        "excerpt": "what does flood mean what does it mean?  why cant reqeuts be respnded to?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A request is answered before any due batch runs. All due work an event finds runs after its reply has left, carried by the host. No request waits for due work, whatever amount is due.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D25-source",
        "excerpt": "It replies before any batch; all due work runs after the reply",
        "verbatim": true
      }
    }
  },
  {
    "id": "D26",
    "title": "A bot is a collaborator only of the workspaces the admin allows, per workspace",
    "sources": [
      {
        "href": "decisions.html#D26-source",
        "excerpt": "The admin, per workspace",
        "verbatim": true
      },
      {
        "href": "decisions.html#D26-source",
        "excerpt": "bot can be a member, but me admin shoudl pick. a bot shoudl only be member in one workspace. rest collaborator.",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A bot is a member of at most one workspace, the one the admin picks, and a collaborator of another workspace only where the admin makes it one, per workspace. The owner closed this on 26 October 2026 in the identity design (U7, OD3); it was never open on 23 November.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-10-26",
      "source": {
        "href": "decisions.html#D26-source",
        "excerpt": "bot can be a member, but me admin shoudl pick. a bot shoudl only be member in one workspace. rest collaborator.",
        "verbatim": true
      }
    }
  },

  // weight: design
  {
    "id": "D28",
    "title": "Historical pre-membership approval access, superseded for M2b by D116",
    "sources": [
      {
        "href": "decisions.html#D28-source",
        "excerpt": "The organization's owner lists, reads and answers approvals"
      }
    ],
    "kind": "ruling",
    "statement": "Historical pre-membership rule, superseded for M2b by D116. Before workspace membership existed, Central allowed the organization's owner to list, read, and answer approvals without joining. D116 requires active workspace membership in M2b, including an audited join for an Org Owner who has not joined. D121 applies that boundary to D118 session joins.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Workspace isolation (D17) says a non-member answers nothing, and joining a workspace was not yet built; without this rule nobody could answer any approval in PR #389. Cost: the owner was the one exception to isolation until D116 superseded it for M2b.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  },
  {
    "id": "D29",
    "title": "The first version sends a message without session proof; the secret and session authentication are added after, without changing the design",
    "sources": [
      {
        "href": "decisions.html#D29-source",
        "excerpt": "yes for v0 we can add secreate adn sesion auth alte raslong as we dont fuck up a deisng to hav ekproof right?",
        "verbatim": true
      },
      {
        "href": "decisions.html#D29-source",
        "excerpt": "just put in the hooks and systems in pace.  when creating session it shoud call central to get token.  but we can ahve s tukb",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "For the first version (v0) a message between two Macs may be sent and read without the session proof being enforced. The hooks and systems for it are put in place now: creating a session calls central to get its token, and the places that will check it exist; any of them may be a stub in v0. The real secret and session authentication fill those places afterwards, with no change of design.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D29-source",
        "excerpt": "just put in the hooks and systems in pace.  when creating session it shoud call central to get token.  but we can ahve s tukb",
        "verbatim": true
      }
    }
  },
  {
    "id": "D30",
    "title": "Sign-in only makes sure a request is authenticated; what it carries to central is an envelope",
    "sources": [
      {
        "href": "decisions.html#D30-source",
        "excerpt": "its a fuckign envolope.",
        "verbatim": true
      },
      {
        "href": "decisions.html#D30-source",
        "excerpt": "whty teh fkuck dkoes sign ahav eto  any thign aothe rthan amkeign skure its autheticated?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "For a person's request, sign-in does one thing: it makes sure the person is authenticated, and passes the request to central in an envelope that says who they are. Sign-in does not know, type or sign each kind of operation. Central owns what the operations are and decides what that person may do. The per-operation relay the Leads built (thirteen separately typed and signed operations, with a generated contract between the two services) is not what he asked for.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "decisions.html#D30-source",
        "excerpt": "whty teh fkuck dkoes sign ahav eto  any thign aothe rthan amkeign skure its autheticated?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D31",
    "title": "Only authentication goes through the authentication system; its calls with central are internal",
    "sources": [
      {
        "href": "decisions.html#D31-source",
        "excerpt": "no fuckgin calls other than that shoud ahve gone thorugh autheicaiton system.",
        "verbatim": true
      },
      {
        "href": "decisions.html#D31-source",
        "excerpt": "the calsl form central and auth system are internal privalte link alls",
        "verbatim": true
      }
    ],
    "supersedes": "D20",
    "kind": "ruling",
    "statement": "Only authentication goes through the authentication system (sign-in): a person proves who they are there and their connection is passed on to central. Nothing a person does (workspaces, change records, revoking a Mac, approvals, the engine screens) goes through it; those go to central on the person's own websocket. Central and the authentication system call each other in both directions on the internal private link between the two services.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "decisions.html#D31-source",
        "excerpt": "no fuckgin calls other than that shoud ahve gone thorugh autheicaiton system.",
        "verbatim": true
      }
    }
  },
  {
    "id": "D32",
    "title": "Each milestone is accepted by one run on the real parts joined together, on staging",
    "sources": [
      {
        "href": "history/big-rocks.html#rock-4",
        "excerpt": "each of your milestones is accepted only by one run on the real parts joined together, on staging, with what each step returned kept on the page",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Each milestone is accepted only by one run on the real parts joined together, on staging, with what each step returned kept on the page; tests use fewer stand-ins at the joins, and the staging journey runs early instead of last.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "history/big-rocks.html#rock-4",
        "excerpt": "each of your milestones is accepted only by one run on the real parts joined together, on staging, with what each step returned kept on the page",
        "verbatim": true
      }
    }
  },
  {
    "id": "D33",
    "title": "The Leads may always deploy to staging",
    "sources": [
      {
        "href": "decisions.html#D33-source",
        "excerpt": "You can always deploy staging lets just do it",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The Leads may deploy to staging at any time without asking.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "decisions.html#D33-source",
        "excerpt": "You can always deploy staging lets just do it",
        "verbatim": true
      }
    }
  },
  {
    "id": "D34",
    "title": "A one-way door comes to the owner with why it is one, a default and a time",
    "sources": [
      {
        "href": "decisions.html#D34-source",
        "excerpt": "You need to explain why it's one way door too in each item. To validate your choice",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A decision that is the owner's comes to him with a default and a time, and each says why it is a one-way door, so he can check the Lead's judgment that it is one.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "decisions.html#D34-source",
        "excerpt": "You need to explain why it's one way door too in each item. To validate your choice",
        "verbatim": true
      }
    }
  },
  {
    "id": "D35",
    "title": "Builders and verifiers work on boards from the spec and design.ts projections",
    "sources": [
      {
        "href": "decisions.html#D35-source",
        "excerpt": "Make sure they come to you for decisions not for updates. You give them spec and design ts projections",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Implementers and verifiers each work on a board thread; the Lead gives them the spec and the design.ts projections as their governing source, and they come to the Lead for decisions, not for updates.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "decisions.html#D35-source",
        "excerpt": "Make sure they come to you for decisions not for updates. You give them spec and design ts projections",
        "verbatim": true
      }
    }
  },
  {
    "id": "D36",
    "title": "Focus 2b: staging verification agents can run without the owner",
    "sources": [
      {
        "href": "decisions.html#D36-source",
        "excerpt": "this just proves we need a cli for automation and staging",
        "verbatim": true
      },
      {
        "href": "decisions.html#D36-source",
        "excerpt": "this with be 2b you do make sure we have this after so autoamte verciaiotn in soem way so yo udont need me ok",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Focus 2b, after Focus 2, is a command line for automation and staging, so that agents verify staging end to end without any act of the owner's.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "decisions.html#D36-source",
        "excerpt": "this just proves we need a cli for automation and staging",
        "verbatim": true
      }
    }
  },
  {
    "id": "D37",
    "title": "An initiative orders its projects; a milestone is an outcome of deliverables, added later",
    "sources": [
      {
        "href": "decisions.html#D37-source",
        "excerpt": "ok inititaitve is what orders proejcts",
        "verbatim": true
      },
      {
        "href": "decisions.html#D37-source",
        "excerpt": "mile stone was suposed ot a be aoutcome of deivlelrsbs so we can add that alter.",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The plan is an initiative that holds its projects in order, and each project holds deliverables. A project is something that finishes, not a lane of work. A milestone is an outcome made of deliverables and is added later.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "decisions.html#D37-source",
        "excerpt": "ok inititaitve is what orders proejcts",
        "verbatim": true
      }
    }
  },
  {
    "id": "D38",
    "title": "The initiative is cut into eight projects",
    "sources": [ { "href": "decisions.html#D38-source", "excerpt": "A · Eight projects in three stages, as drawn" } ],
    "kind": "choice",
    "question": "How is the initiative cut into projects that finish?",
    "options": [
      { "id": "eight", "title": "Eight projects, each achieving one thing the owner checks" },
      { "id": "five", "title": "Five larger projects" },
      { "id": "keep-nine", "title": "Keep the nine folders and only add an order" }
    ],
    "recommended": { "option": "eight", "by": { "alias": "mac-lead", "role": "lead" } },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "source": { "href": "decisions.html#D38-source", "excerpt": "A · Eight projects in three stages, as drawn" },
      "chosen": "eight",
      "decision": "The initiative is cut into eight projects: one contract for every harness; the Mac and central can call each other; people reach central without the relay; staging proves itself; central knows every session; a message reaches any session and the sender is told; one interface with the old Mac retired; approvals, whole."
    }
  },
  {
    "id": "D39",
    "title": "Each project first runs the joined checks on what it already has",
    "sources": [ { "href": "decisions.html#D39-source", "excerpt": "before we agree on design we shoudl start this so design amek sense", "verbatim": true } ],
    "kind": "choice",
    "question": "What is done with work that is built and was never checked on real parts joined together?",
    "options": [
      { "id": "first", "title": "Each project starts by running the joined checks on what it already has" },
      { "id": "stage", "title": "One checking stage before anything new is built" },
      { "id": "end", "title": "Keep building and check at the end of each project" }
    ],
    "recommended": { "option": "first", "by": { "alias": "mac-lead", "role": "lead" } },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "source": { "href": "decisions.html#D39-source", "excerpt": "before we agree on design we shoudl start this so design amek sense", "verbatim": true },
      "chosen": "first",
      "decision": "Each project starts by running the joined checks on what it already has, before its design is settled, and its remaining list is corrected from the results."
    }
  },
  {
    "id": "D40",
    "title": "How the Router talks to the program that runs Claude through its SDK",
    "sources": [ { "href": "history/project-harness-contract.html#D40-source", "excerpt": "yes use claude sdk" } ],
    "kind": "choice",
    "question": "Claude will be reached through its SDK, which is TypeScript, so a small TypeScript program of ours sits between the Router and Claude. What does the Router speak to that program?",
    "options": [
      { "id": "own-protocol", "title": "Its own small typed protocol, matching the harness trait" },
      { "id": "acp-with-extension", "title": "ACP, with one extension that carries the steer priority" }
    ],
    "recommended": { "option": "own-protocol", "by": { "alias": "mac-lead", "role": "lead" } },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "chosen": "own-protocol",
      "decision": "The Router speaks its own small typed protocol, matching the harness trait, to the program that runs Claude through its SDK.",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#initiative%2FD40",
        "excerpt": "Its own small typed protocol, matching the harness trait"
      }
    }
  },
  {
    "id": "D41",
    "title": "Codex is reached over the global app-server socket, as today",
    "sources": [ { "href": "history/project-harness-contract.html#D41-source", "excerpt": "a global app server socket like we do now" } ],
    "kind": "ruling",
    "statement": "The Router reaches Codex through the global Codex app-server socket, as it does today. A private pipe to a Router-only app-server is not built.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": { "href": "history/project-harness-contract.html#D41-source", "excerpt": "a global app server socket like we do now" }
    }
  },
  {
    "id": "D42",
    "title": "The harness is built as a core, then traits, then what each model injects",
    "sources": [ { "href": "history/project-harness-contract.html#D42-source", "excerpt": "we want core -> traints -> model speciifng injecitons", "verbatim": true } ],
    "kind": "ruling",
    "statement": "The harness is built in three layers: a core, the traits the core speaks, and what each model injects behind them; the core and the traits are a good abstraction that does not assume ACP, because Cursor too may later be reached through an SDK.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": { "href": "history/project-harness-contract.html#D42-source", "excerpt": "we want core -> traints -> model speciifng injecitons", "verbatim": true }
    }
  },
  {
    "id": "D43",
    "title": "No magic in a state transition: a call that cannot be done is refused, with why and what is valid",
    "sources": [ { "href": "history/project-harness-contract.html#D43-source", "excerpt": "tell the caller, its invalid, why what teh right state transiotns are", "verbatim": true, "shown": "Tell the caller it's invalid, why, and what the right state transitions are." } ],
    "kind": "ruling",
    "statement": "When a call cannot be carried out in the present state, nothing is done in its place: the caller is told it is invalid, why, and which transitions are valid from here.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": { "href": "history/project-harness-contract.html#D43-source", "excerpt": "tell the caller, its invalid, why what teh right state transiotns are", "verbatim": true, "shown": "Tell the caller it's invalid, why, and what the right state transitions are." }
    }
  },
  {
    "id": "D44",
    "title": "A connection is not a session, and the transport is separate from the contract",
    "sources": [
      { "href": "history/project-link-calls.html#D44-source", "excerpt": "wwebsocket conenciotn not equal sesion", "verbatim": true, "shown": "A websocket connection is not equal to a session." },
      { "href": "history/project-link-calls.html#D44-source", "excerpt": "transport is diffrent and decoupeld form the schemas and hwo we talk", "verbatim": true }
    ],
    "kind": "ruling",
    "statement": "A connection is never the session: what must survive a lost connection is held above it, and the connection traits say plainly which transport is in use. The transport (a websocket for central on Cloudflare, QUIC where possible elsewhere) is separate from the typed contract and from how the two sides talk.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": { "href": "history/project-link-calls.html#D44-source", "excerpt": "wwebsocket conenciotn not equal sesion", "verbatim": true, "shown": "A websocket connection is not equal to a session." }
    }
  },
  {
    "id": "D46",
    "title": "No connection to the Router stops or stalls a turn",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/index.html#D46-source",
        "excerpt": "I don't want transient connection to the router dropping off harness work and harness sessions",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "No connection to the Router is a reason to end or stall a turn a harness is running: not a client’s connection to the Router, and not the Router’s link to central.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#D46-source",
        "excerpt": "I don't want transient connection to the router dropping off harness work and harness sessions",
        "verbatim": true
      }
    }
  },
  {
    "id": "D47",
    "title": "Does a caller’s own “queue this” stay?",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/index.html#D47-source",
        "excerpt": "a caller’s own queue request"
      }
    ],
    "kind": "choice",
    "question": "You said there is no queue for message notices. Separately, a caller can today ask the Router to hold an input until the running turn ends (the prompt call takes a delivery of auto, queue or steer). Does that caller-requested queue stay?",
    "options": [
      {
        "id": "keep-queue",
        "title": "Keep it: the Router holds the input and sends it when the turn ends"
      },
      {
        "id": "remove-queue",
        "title": "Remove it: a caller prompts an idle session or steers a running one, nothing waits in the Router"
      }
    ],
    "recommended": {
      "option": "keep-queue",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "chosen": "keep-queue",
      "decision": "Keep it: the Router holds the input and sends it when the turn ends",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#initiative%2FD47",
        "excerpt": "Keep it: the Router holds the input and sends it when the turn ends"
      }
    }
  },
  {
    "id": "D48",
    "title": "A steer sent to a session with no turn running: refuse, or start a turn?",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/index.html#D48-source",
        "excerpt": "tell the caller, its invalid, why what teh right state transiotns are",
        "verbatim": true
      }
    ],
    "kind": "choice",
    "question": "Today, when a caller explicitly steers a session that has no turn running, the Router starts a new turn with that text. Under your rule of no magic (D43), should it refuse and say there is no running turn?",
    "options": [
      {
        "id": "refuse",
        "title": "Refuse: “no running turn; send a prompt, or use auto”"
      },
      {
        "id": "start-turn",
        "title": "Keep today’s behaviour: the steer starts a new turn"
      }
    ],
    "recommended": {
      "option": "refuse",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "chosen": "refuse",
      "decision": "Refuse: “no running turn; send a prompt, or use auto”",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#initiative%2FD48",
        "excerpt": "Refuse: “no running turn; send a prompt, or use auto”"
      }
    }
  },
  {
    "id": "D49",
    "title": "The contract keeps all nineteen calls; the eleven that are the Router’s own bookkeeping are written once, for every harness",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#contract",
        "excerpt": "the contract keeps all nineteen"
      }
    ],
    "kind": "ruling",
    "statement": "The harness contract has the nineteen calls first written on the unmerged branch of 22 November. Eleven of them are bookkeeping the Router does on its own side; that code is written once and every harness uses it, so a harness writes only the calls that actually talk to it.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The call-by-call inventory shows no call is empty for any harness: the eleven local ones (the offer record, held attempts, binding a request to a turn, waiting for open requests before a cancel) are the Router’s rules, which today happen to live in ACP’s code. Cost: the contract is not small, and its shared code is a second crate to keep right. This replaces the choice I first put to the owner as D45, whose counts were wrong.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D50",
    "title": "The types the harness trait names move into the contracts crate as they are",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#work-calls",
        "excerpt": "the types move as they are, and the build rule on that crate is widened"
      }
    ],
    "kind": "ruling",
    "statement": "The harness trait and every type it names are declared in the contracts crate, as the owner ruled (Mac-side D33); the existing types move there unchanged, the build rule that held that crate to one outside library is widened to the three more those types already use, and the settings catalogue crosses as data while its behaviour stays with the session machine.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Two ways keep D33. A second, dependency-free copy of sixteen kinds of result, converted both ways on the live path, can build after silently losing a field, which is how the earlier trial lost them; moving the types keeps one model. Cost: the contracts crate gains three library dependencies, and the first piece is a wide move (about thirty to forty files). I first placed the trait beside the session machine, against D33; a review caught it and it was withdrawn the same hour.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D51",
    "title": "Every harness feature is offered through one common system, and the Agent Studio terminal client calls that",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/index.html#D51-source",
        "excerpt": "we need to support the features for harness through common system that agentstudio tui will call",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "What a harness can do is offered through one common system, the same for every harness, which the Agent Studio terminal client reaches through its gateway, a QUIC connection and a daemon; the shape of that system carries every harness feature, including those not yet built.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#D51-source",
        "excerpt": "we need to support the features for harness through common system that agentstudio tui will call",
        "verbatim": true
      }
    }
  },
  {
    "id": "D52",
    "title": "The Lead merges and advances the version without asking; nothing is released until the owner says the system is ready",
    "sources": [
      {
        "href": "decisions.html#D52-source",
        "excerpt": "You can merge whatever you want and bump whatever",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The Lead merges accepted work and advances the version without asking; no release is published, and the owner’s installed Router stays on 0.1.125 until he says the system is ready.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "decisions.html#D52-source",
        "excerpt": "You can merge whatever you want and bump whatever",
        "verbatim": true
      }
    }
  },
  {
    "id": "D53",
    "title": "The contract starts from the two traits already written on an unmerged branch, and completes them",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#contract",
        "excerpt": "the nineteen methods the unmerged trial declares"
      }
    ],
    "kind": "ruling",
    "statement": "The contract is built from the two traits written on 22 November on the branch trial/harness-contract-types (one commit, never reviewed or merged), completed and made real; it is not designed again from nothing.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "That branch follows the owner’s design of 21 November, and its list of calls holds for Claude, Codex and ACP. Cost: it was never reviewed, and its placeholder types hide the hard parts (prompt content, the request types), which each piece must make real.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D54",
    "title": "The contract is built in two parts, and the Router runs on each part before the next",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#pieces",
        "excerpt": "the contract grows in two steps, each with ACP working behind it"
      }
    ],
    "kind": "ruling",
    "statement": "Part one moves the work calls (prompt, steer, setting, cancel) behind the contract; part two moves everything else. After each part the Router runs on it, with ACP as the only harness behind it, so each part is tested on working code.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The plan of 22 November moved types for two steps before any trait existed, so nothing could be run end to end until late. Cost: the contract’s final shape is settled only after part two, and a mistake in part one’s types means moving them a second time.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D55",
    "title": "After part two, the controller moves out of the Host at once, alongside Codex and Claude",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#pieces",
        "excerpt": "Pieces 3, 4, 5 and 6 can run side by side once 2 is done"
      }
    ],
    "kind": "ruling",
    "statement": "When part two of the contract has landed, three things run side by side, each with its own pair: Codex behind the contract, Claude behind the contract, and the move of the session controller’s code out of the Host. The move is not left to the end.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The move needs part two first, because until then the controller’s files name ACP types; after that nothing blocks it. Putting Codex and Claude behind the contract gives something new (a message can reach a Codex session); the move is hygiene the owner wants done, in his words of 25 November that it is good hygiene to move the 19,000 lines out of the Host. Cost: the move and the harness work both touch the Host’s wiring files, so those merges need care.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D56",
    "title": "Each harness adapter keeps its own connection up; the controller hears only that a harness is gone (challenged in Review 28)",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#reconnect",
        "excerpt": "The controller is told one fact about a harness: gone."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D56-challenge",
        "excerpt": "expain mroe lets analyzxe this this seems not well thoguh tout of",
        "verbatim": true,
        "shown": "Explain more, let's analyze this; this seems not well thought out."
      }
    ],
    "kind": "ruling",
    "statement": "Each harness adapter keeps its own connection to its harness up, and the controller is told one fact, that the harness is gone. An ACP adapter’s pipe ends with its process, so a broken pipe is always “gone”. The Codex adapter reconnects its local socket and resumes the thread by itself while the app-server is alive. Our Claude program follows whichever of the two it is built as. A second fact that exists today stays as it is and does not say the harness is gone: one run can no longer be observed (the reader for that run failed).",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "DISPUTED BY OWNER (Review 28, 2026-11-26): the owner wrote \"Explain more, let's analyze this; this seems not well thought out.\" Remains unapproved pending owner analysis before Milestone 5. Original Mac Lead rationale: The owner meant connections to the Router in D46; this is the remaining case, the Router’s own connection to a harness. Every harness the Router holds a connection to is its own child process, so “gone” is known first-hand. Keeping the reconnect inside the adapter means no new fact on the contract and no new state in the session machine. Cost: the Codex adapter must make good what it missed after a resume, and that is not yet read in detail. It does not carry a turn across a Router restart, which ends every harness. Reopen if a harness appears that the Router connects to and does not own.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D57",
    "title": "A Router update waits until no turn is running",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/index.html#D57-source",
        "excerpt": "no a is good",
        "verbatim": true,
        "shown": "No, A is good."
      }
    ],
    "kind": "ruling",
    "statement": "An update of the Router waits until no turn is running, with a time limit and a way to force it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#D57-source",
        "excerpt": "no a is good",
        "verbatim": true,
        "shown": "No, A is good."
      }
    }
  },
  {
    "id": "D58",
    "title": "After an update, the Router restarts the sessions it cut and tells each to continue",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/index.html#D58-source",
        "excerpt": "an update shokud restart any runnign sesiosn",
        "verbatim": true,
        "shown": "An update should restart any running session."
      }
    ],
    "kind": "ruling",
    "statement": "When an update does cut sessions that had a turn running, the Router loads each of them again afterwards and sends it a short Router-written input saying its turn was interrupted by an update and to continue; it never sends the interrupted prompt again.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "projects/2026-11-harness-contract/index.html#D58-source",
        "excerpt": "an update shokud restart any runnign sesiosn",
        "verbatim": true,
        "shown": "An update should restart any running session."
      }
    }
  },
  {
    "id": "D59",
    "title": "Payload types the harness contract cannot name cross as type parameters the controller chooses",
    "sources": [
      {
        "href": "projects/2026-11-harness-contract/program-design.html#payloads",
        "excerpt": "Payload types the contracts crate cannot name cross as type parameters chosen by the controller."
      }
    ],
    "kind": "ruling",
    "statement": "The harness contract declares the structure of every fact, answer and request, and takes the session event, skill view, capability, settings, approval and question payloads as one set of associated types that the controller fixes once for every harness. There is one model of each payload and no copy of it in the contracts crate.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Those payloads live in a crate that depends on the contracts crate, and the contracts crate may depend on no crate of ours, so it can neither name them nor move them without a cycle. A second copy converted both ways is how the earlier trial lost fields. This qualifies D50. Cost: the trait is generic, so a reader must look at the controller to see the payloads, and every harness must build the controller's types. Checked by an independent review of the plan for part two, which found it feasible against the crate rules. Reopen if a harness needs a payload the controller's types cannot carry.",
      "decidedOn": "2026-11-25",
      "sourceKind": "author"
    }
  },
  {
    "id": "D61",
    "title": "Lifecycles kept outside a harness are declared state machines with Hegel tests",
    "sources": [
      {
        "href": "decisions.html#D61-source",
        "excerpt": "i need stamehicne sfor major impcikclit statemahcines dont for get this and hegal tests",
        "verbatim": true,
        "shown": "I need state machines for major implicit state machines, don’t forget this, and Hegel tests."
      },
      {
        "href": "decisions.html#D61-source",
        "excerpt": "also implcit state machiesn are state machines",
        "verbatim": true,
        "shown": "Also, implicit state machines are state machines."
      },
      {
        "href": "decisions.html#D61-source",
        "excerpt": "they should live in the service or crate which actually is related to their logic",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "Every major lifecycle that central or the Router keeps, including state the Router keeps about a harness outside the harness itself and changes on events, is a declared state machine on our state machine crate, living in the service or crate its logic belongs to, with Hegel tests. A lifecycle hidden in flags, tables or task structure is still a state machine and is owed one.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D61-source",
        "excerpt": "i need stamehicne sfor major impcikclit statemahcines dont for get this and hegal tests",
        "verbatim": true,
        "shown": "I need state machines for major implicit state machines, don’t forget this, and Hegel tests."
      }
    }
  },
  {
    "id": "D62",
    "title": "Every implementation stage is verified on the real app before it is accepted",
    "sources": [
      {
        "href": "decisions.html#D62-source",
        "excerpt": "lets move forward with proper verifications in each stage, that is real app works with debug router etc.",
        "verbatim": true,
        "shown": "Let’s move forward with proper verifications in each stage, that is, the real app works with the debug Router, etc."
      }
    ],
    "kind": "ruling",
    "statement": "No slice, milestone or pull request is accepted or merged on tests alone. Each has a recorded run on the real app: an isolated debug Router and Host, driven through the real command line and MCP, with what was observed written down. A plan names that run among its ending checks.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-10-14",
      "source": {
        "href": "decisions.html#D62-source",
        "excerpt": "lets move forward with proper verifications in each stage, that is real app works with debug router etc.",
        "verbatim": true,
        "shown": "Let’s move forward with proper verifications in each stage, that is, the real app works with the debug Router, etc."
      }
    }
  },
  {
    "id": "D63",
    "title": "No machinery before the basic path works",
    "sources": [
      {
        "href": "decisions.html#D63-source",
        "excerpt": "lets not careatse machineriy when basic funcitonality is not done",
        "verbatim": true,
        "shown": "Let’s not create machinery when basic functionality is not done."
      }
    ],
    "kind": "ruling",
    "statement": "A plan adds no mechanism that the basic path does not need in order to work; anything else is written as one deferred line and left unbuilt.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-20",
      "source": {
        "href": "decisions.html#D63-source",
        "excerpt": "lets not careatse machineriy when basic funcitonality is not done",
        "verbatim": true,
        "shown": "Let’s not create machinery when basic functionality is not done."
      }
    }
  },
  {
    "id": "D64",
    "title": "The types and contracts of a boundary exist as compiling code before either side builds",
    "sources": [
      {
        "href": "decisions.html#D64-source",
        "excerpt": "the types are necessary to build well. How do you build well if you don't have types?",
        "verbatim": true
      },
      {
        "href": "decisions.html#D64-source",
        "excerpt": "maybe you guys didn't define the contracts first?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "In any sequence of work, the types and traits of a boundary come first, as compiling code in a crate of their own; moves, implementations and wiring follow and are checked against them.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "decisions.html#D64-source",
        "excerpt": "the types are necessary to build well. How do you build well if you don't have types?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D65",
    "title": "Types are discriminated unions, errors are Rust types, and calls over a socket are typed",
    "sources": [
      {
        "href": "decisions.html#D65-source",
        "excerpt": "Make sure the types have good discriminate unions.",
        "verbatim": true
      },
      {
        "href": "decisions.html#D65-source",
        "excerpt": "Errors should be rust types not throws etc. we want type safety",
        "verbatim": true
      },
      {
        "href": "decisions.html#D65-source",
        "excerpt": "our own rpc is fine as long as we use discriminant unions to properly type things exhaustively",
        "verbatim": true
      },
      {
        "href": "decisions.html#D65-source",
        "excerpt": "then use anything from rust in ts with specta and transforms",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A value the rules forbid cannot be constructed: states and wire messages are closed tagged unions, every refusal and failure is a Rust enum in a Result with no panic or thrown error outside tests, request and reply over a socket go through our own typed RPC, and any Rust wire type TypeScript needs is generated with Specta, never restated by hand.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "decisions.html#D65-source",
        "excerpt": "Make sure the types have good discriminate unions.",
        "verbatim": true
      }
    }
  },
  {
    "id": "D66",
    "title": "The Host holds no logic and no schema",
    "sources": [
      {
        "href": "decisions.html#D66-source",
        "excerpt": "the host should have no logic, nothing, none of this should be in the host. it became some kind of master service amalgam",
        "verbatim": true
      },
      {
        "href": "decisions.html#D66-source",
        "excerpt": "none of the schema work should be in the host",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "The Host crate only builds components and injects them; no session logic, no state machine, no stored or wire type and no SQL lives in it, and a module is added to it only if it constructs or wires something.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D66-source",
        "excerpt": "the host should have no logic, nothing, none of this should be in the host. it became some kind of master service amalgam",
        "verbatim": true
      }
    }
  },
  {
    "id": "D67",
    "title": "Every design, brief and review names its crates, boundaries, seams, decoupling, invariants and implicit state machines",
    "sources": [
      {
        "href": "decisions.html#D67-source",
        "excerpt": "Yes be good about crates, boundaries, seams organizing and where decoupling, invariants and implicit state machines are.",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A design, a builder brief or a review brief states which crate owns each thing touched, the contract each side of a seam talks through, what must stay independent of what, the invariants with where each is checked, and every lifecycle carried by flags or ordering in the code touched.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "decisions.html#D67-source",
        "excerpt": "Yes be good about crates, boundaries, seams organizing and where decoupling, invariants and implicit state machines are.",
        "verbatim": true
      }
    }
  },
  {
    "id": "D68",
    "title": "Structure is shown as process, then services, then crates, with every seam explicit",
    "sources": [
      {
        "href": "decisions.html#D68-source",
        "excerpt": "there are clear boundaries going on here you need to be really clear about seams",
        "verbatim": true
      },
      {
        "href": "decisions.html#D68-source",
        "excerpt": "the services are more clear here: process → services → crates right?",
        "verbatim": true
      }
    ],
    "kind": "ruling",
    "statement": "A structure page or plan tags each box as a process, a service or a crate, and gives each seam a name, one contract with one home, what may cross it, and an owner on each side.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "decisions.html#D68-source",
        "excerpt": "there are clear boundaries going on here you need to be really clear about seams",
        "verbatim": true
      }
    }
  },
  {
    "id": "D69",
    "title": "Demistify is a subset of the Central workspace model",
    "sources": [
      {
        "href": "decisions.html#D69-source",
        "excerpt": "demsitfy can be a subset of wroksapce central.  but not the othe rway aorund",
        "verbatim": true,
        "shown": "Demistify can be a subset of workspace Central, but not the other way around."
      }
    ],
    "kind": "ruling",
    "statement": "Every fact Demistify holds has a home in the Central workspace model; Central may hold more, never the reverse.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-26",
      "source": {
        "href": "decisions.html#D69-source",
        "excerpt": "demsitfy can be a subset of wroksapce central.  but not the othe rway aorund",
        "verbatim": true,
        "shown": "Demistify can be a subset of workspace Central, but not the other way around."
      }
    }
  },
  {
    "id": "D70",
    "title": "Central’s workspace model can change for a good reason",
    "sources": [
      {
        "href": "decisions.html#D70-source",
        "excerpt": "also if some deicion icnetnral dosent work we can chagne titat its stil lbeing built with godo reason we are flexible",
        "verbatim": true,
        "shown": "Also, if some decision in Central doesn’t work we can change it; it’s still being built; with good reason we are flexible."
      }
    ],
    "kind": "ruling",
    "statement": "Central’s workspace model is still being built; a decision in it that does not work may change, given a good reason.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-26",
      "source": {
        "href": "decisions.html#D70-source",
        "excerpt": "also if some deicion icnetnral dosent work we can chagne titat its stil lbeing built with godo reason we are flexible",
        "verbatim": true,
        "shown": "Also, if some decision in Central doesn’t work we can change it; it’s still being built; with good reason we are flexible."
      }
    }
  },
  {
    "id": "D71",
    "title": "How Demistify and Central integrate is to be decided",
    "sources": [
      {
        "href": "decisions.html#D71-source",
        "excerpt": "Sync is one way and comes later. this is not need to be specified.  jus tsay itnegration is tbd",
        "verbatim": true,
        "shown": "Sync is one way and comes later: this doesn’t need to be specified. Just say integration is to be decided."
      }
    ],
    "kind": "ruling",
    "statement": "How Demistify and Central integrate is not decided; today the scope is only keeping their mental and data models compatible.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-26",
      "source": {
        "href": "decisions.html#D71-source",
        "excerpt": "Sync is one way and comes later. this is not need to be specified.  jus tsay itnegration is tbd",
        "verbatim": true,
        "shown": "Sync is one way and comes later: this doesn’t need to be specified. Just say integration is to be decided."
      }
    }
  },
  {
    "id": "D72",
    "title": "A project belongs to one area",
    "sources": [
      {
        "href": "decisions.html#D72-source",
        "excerpt": "its jsut a beongs to area fiel drigh?",
        "verbatim": true,
        "shown": "It’s just a belongs-to-area field, right?"
      }
    ],
    "kind": "ruling",
    "statement": "A project belongs to exactly one workspace area; Demistify carries it as the optional project area.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-26",
      "source": {
        "href": "decisions.html#D72-source",
        "excerpt": "its jsut a beongs to area fiel drigh?",
        "verbatim": true,
        "shown": "It’s just a belongs-to-area field, right?"
      }
    }
  },
  {
    "id": "D73",
    "title": "Central’s Project gets an acceptance field, later",
    "sources": [
      {
        "href": "decisions.html#D73-source",
        "excerpt": "central we add acceptance or wht?",
        "verbatim": true,
        "shown": "Central, do we add acceptance?"
      },
      {
        "href": "decisions.html#D73-source",
        "excerpt": "we can tell macp lead",
        "verbatim": true,
        "shown": "We can tell the Mac Lead."
      }
    ],
    "kind": "ruling",
    "statement": "Central’s Project gets an acceptance field saying when the project can close, as Demistify’s project acceptance sentence does; for later, not built now.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-26",
      "source": {
        "href": "decisions.html#D73-source",
        "excerpt": "central we add acceptance or wht?",
        "verbatim": true,
        "shown": "Central, do we add acceptance?"
      }
    }
  },
  {
    "id": "D74",
    "title": "A later deliverable shows as Open in Central for now",
    "sources": [
      {
        "href": "decisions.html#D74-source",
        "excerpt": "eyaah i think its fien for now? for central we ahav eopen and closed.",
        "verbatim": true,
        "shown": "Yeah, I think it’s fine for now; for Central we have open and closed."
      }
    ],
    "kind": "ruling",
    "statement": "A deliverable Demistify marks as later shows as Open in Central for now, since Central has only Open and Closed for deliverables; to revisit, nothing built now.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-26",
      "source": {
        "href": "decisions.html#D74-source",
        "excerpt": "eyaah i think its fien for now? for central we ahav eopen and closed.",
        "verbatim": true,
        "shown": "Yeah, I think it’s fine for now; for Central we have open and closed."
      }
    }
  },
  {
    "id": "D79",
    "title": "A new session's workspace is filled in without asking; the default workspace lives in the Router, not in central",
    "sources": [
      {
        "href": "decisions.html#D79-source",
        "excerpt": "i think this works, with teh default setting.",
        "verbatim": true,
        "shown": "I think this works, with the default setting."
      },
      {
        "href": "decisions.html#D79-source",
        "excerpt": "the router is the client it shoudl ask cetnral its nto the cetnrals job to knwo defaults.  taht cna be in the client and requried by the client",
        "verbatim": true,
        "shown": "The Router is the client; it should ask Central. It’s not Central’s job to know defaults. That can be in the client and required by the client."
      },
      {
        "href": "decisions.html#D79-source",
        "excerpt": "starting a sesion eiteh rquires a workapce or uses the default workspace it shodu be espcit on teh client in the scema.",
        "verbatim": true,
        "shown": "Starting a session either requires a workspace or uses the default workspace; it should be explicit on the client, in the schema."
      },
      {
        "href": "decisions.html#D79-source",
        "excerpt": "we need to be able to lsit the workpsaces for a machien righ twhy wokuld we not be?",
        "verbatim": true,
        "shown": "We need to be able to list the workspaces for a machine, right; why would we not be?"
      }
    ],
    "kind": "ruling",
    "statement": "Starting a session asks the user for nothing new. Its workspace is the one named on the start when the user gives one, otherwise the workspace of the session that started it, otherwise the Mac's default workspace. The start request's schema says which, explicitly: a named workspace, or the default. The default is a setting of the Router, which is the client: the Router asks central which workspaces its Mac may serve, keeps the default itself, and names the workspace when it registers a session. A Mac can list the workspaces it may serve. Central keeps which workspaces a Mac may serve and requires a workspace to be named; it knows nothing of defaults.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "decisions.html#D79-source",
        "excerpt": "the router is the client it shoudl ask cetnral its nto the cetnrals job to knwo defaults.  taht cna be in the client and requried by the client",
        "verbatim": true,
        "shown": "The Router is the client; it should ask Central. It’s not Central’s job to know defaults. That can be in the client and required by the client."
      }
    }
  },
  {
    "id": "D86",
    "title": "What a release needs: the core base, then all harnesses working, then the rest",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-27.html#D86-source",
        "excerpt": "yes i need what for a release.",
        "verbatim": true,
        "shown": "Yes, I need what [it takes] for a release."
      },
      {
        "href": "work-logs/worklog-2026-11-27.html#D86-source",
        "excerpt": "a rotuer workign, abiltity to enrole meahicnes, messigning, workpace and worklogs and prjeoct smcp and the 3 mcp aprtiallyw orkgin.",
        "verbatim": true,
        "shown": "A Router working, the ability to enroll machines, messaging, workspace and work logs and projects MCP, and the three MCPs partially working."
      },
      {
        "href": "work-logs/worklog-2026-11-27.html#D86-source",
        "excerpt": "agetns able to emssag eand set waeks and schemes. thats core base.",
        "verbatim": true,
        "shown": "Agents able to message and set wakes and schedules. That's the core base."
      },
      {
        "href": "work-logs/worklog-2026-11-27.html#D86-source",
        "excerpt": "all hanreses working.",
        "verbatim": true,
        "shown": "All harnesses working."
      },
      {
        "href": "work-logs/worklog-2026-11-27.html#D86-source",
        "excerpt": "then theres the rest",
        "verbatim": true,
        "shown": "Then there's the rest."
      }
    ],
    "kind": "ruling",
    "statement": "A release needs the core base: a working Router; machines can be enrolled; messaging; the workspace, work log and project tools over MCP, with the three MCP servers at least partly working; and agents able to message and to set wakes and schedules. With that, all harnesses working. Everything else is the rest and comes after.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "work-logs/worklog-2026-11-27.html#D86-source",
        "excerpt": "agetns able to emssag eand set waeks and schemes. thats core base.",
        "verbatim": true,
        "shown": "Agents able to message and set wakes and schedules. That's the core base."
      }
    }
  },
  {
    "id": "D87",
    "title": "The 19 November core deliverables are restored; the initiative reflects full reality, not the eight-project recut",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D87-source",
        "excerpt": "no i want my core shit to mvoe forwrad intive lvel 1 is ocnsnee hwo tht ehell is ctenral gonan work",
        "verbatim": true,
        "shown": "No, I want my core work to move forward; initiative level 1 is nonsense, how is central going to work."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D87-source",
        "excerpt": "then state teh proejcts we mapep dout arleayd or the low rish one liekt eh clents fo central and workpsace logs and wakes etc.",
        "verbatim": true,
        "shown": "Then state the projects we mapped out already, or the low-risk ones like the clients for central and workspace logs and wakes, etc."
      }
    ],
    "supersedes": "D38",
    "kind": "ruling",
    "statement": "The eight-project recut of 25 November is superseded. The initiative reflects the full set of real projects and restores the 19 November core deliverables (central board, board tools, wakes, schedules and runs, and notices) as typed projects with honest status.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D87-source",
        "excerpt": "then state teh proejcts we mapep dout arleayd or the low rish one liekt eh clents fo central and workpsace logs and wakes etc.",
        "verbatim": true,
        "shown": "Then state the projects we mapped out already, or the low-risk ones like the clients for central and workspace logs and wakes, etc."
      }
    }
  },
  {
    "id": "D88",
    "title": "Milestone 0 truthful typed map and owner harvest gate all builds and merges",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D88-source",
        "excerpt": "if im not back due to sleep/fam i want you to make srue the itnative and palns are specc te dout adn clearn vetted.",
        "verbatim": true,
        "shown": "Make sure the initiative and plans are specified and cleanly vetted."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D88-source",
        "excerpt": "its gonna beslop again with no plans",
        "verbatim": true,
        "shown": "It will be slop again with no plans."
      }
    ],
    "kind": "ruling",
    "statement": "Milestone 0 (the truthful typed initiative map and complete owner harvest) gates all further builds and merges. No implementation starts before its typed deliverables, rules, and checks exist and pass independent review.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D88-source",
        "excerpt": "if im not back due to sleep/fam i want you to make srue the itnative and palns are specc te dout adn clearn vetted.",
        "verbatim": true,
        "shown": "Make sure the initiative and plans are specified and cleanly vetted."
      }
    }
  },
  {
    "id": "D89",
    "title": "Cleanup of our own mistakes is core work when it blocks progress",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D89-source",
        "excerpt": "clean up of thigns that you messed up is a core part if its blcokign the work. ok lets rest im extremly frkustured",
        "verbatim": true,
        "shown": "Cleanup of things that you messed up is a core part if it is blocking the work."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D89-source",
        "excerpt": "all cruft removal in aprprorate palces in the r igh tproejcts.",
        "verbatim": true,
        "shown": "All cruft removal in appropriate places in the right projects."
      }
    ],
    "kind": "ruling",
    "statement": "Removing mistakes and cruft that block progress — such as deleting the signed relay through sign-in — is core milestone work, tracked in the owning project rather than deferred as optional cleanup.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D89-source",
        "excerpt": "clean up of thigns that you messed up is a core part if its blcokign the work. ok lets rest im extremly frkustured",
        "verbatim": true,
        "shown": "Cleanup of things that you messed up is a core part if it is blocking the work."
      }
    }
  },
  {
    "id": "D90",
    "title": "Outcome milestones M0–M6 order usable deliveries; Demistify P0/P1/P2 alignment is delegated while Central SQL stays untouched",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D90-source",
        "excerpt": "both of them allow sequencing of deliverables, not sequencing of projects, right?",
        "verbatim": true
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D90-source",
        "excerpt": "what you ahd with emrmaid and progrssi8ve disculare wa great woerk with him adn fix. but dont let this block any core devleopment work.",
        "verbatim": true,
        "shown": "What you had with Mermaid and progressive disclosure was great; work with the Demistify lead to fix it without blocking core development."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D90-source",
        "excerpt": "Recovery Review b667d961-d96c-4ce9-a11a-ffcb7301905b"
      }
    ],
    "supersedes": "D37",
    "kind": "ruling",
    "statement": "Outcome-based milestones (M0 through M6, with M0 recorded in the initiative) order usable deliveries across projects rather than structural project buckets. Demistify P0/P1/P2 schema alignment is delegated in parallel while Central's SQL schema remains untouched today.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D90-source",
        "excerpt": "Recovery Review b667d961-d96c-4ce9-a11a-ffcb7301905b"
      }
    }
  },
  {
    "id": "D91",
    "title": "Initiative Lead plus short-lived Milestone Leads operating model, gated by an independent Reviewer",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D91-source",
        "excerpt": "thse are great points i appraicte it.  so i ahve lead -> is reviwer acutally indepned and working?",
        "verbatim": true,
        "shown": "These are great points; so I have a Lead — is the Reviewer actually independent and working?"
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D91-source",
        "excerpt": "Recovery Review b667d961-d96c-4ce9-a11a-ffcb7301905b"
      }
    ],
    "kind": "ruling",
    "statement": "One Initiative Lead owns the typed initiative map, cross-milestone seam contracts, and receipt-verified acceptances from lead boards and chats. Short-lived Milestone Leads work directly with the owner on each milestone's interface, and an independent Reviewer gates both.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D91-source",
        "excerpt": "Recovery Review b667d961-d96c-4ce9-a11a-ffcb7301905b"
      }
    }
  },
  {
    "id": "D92",
    "title": "Workspace and person access-intersection model governs machine and session access",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D92-source",
        "excerpt": "ok i want workspaces and people the unti of organizaiton that allows access ot machiens nto the other way around",
        "verbatim": true,
        "shown": "I want workspaces and people as the unit of organization that grants access to machines, not the other way around."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D92-source",
        "excerpt": "yeah if a sesiosn belongs to a person, and a owrkspace but person is now nologne rpar to fth eworskapce they cannot talk to it",
        "verbatim": true,
        "shown": "If a session belongs to a person and a workspace, and the person is no longer part of the workspace, they cannot talk to it."
      }
    ],
    "kind": "ruling",
    "statement": "Workspaces and people are the organizational units that grant access to machines, not machines granting access upward. Access to a session is the intersection of person and workspace membership: removing a person from a workspace revokes access even to their own sessions in it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D92-source",
        "excerpt": "ok i want workspaces and people the unti of organizaiton that allows access ot machiens nto the other way around",
        "verbatim": true,
        "shown": "I want workspaces and people as the unit of organization that grants access to machines, not the other way around."
      }
    }
  },
  {
    "id": "D93",
    "title": "Standing debug test-model permission: Luna, Haiku, Grok 4.6 low, and Hydrogen only",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D93-source",
        "excerpt": "you can always run any luna, haiku, grok 4.6 low or agy gemini hydrogen.  use debu loging sif psosilbe or giv eme commadns to login.",
        "verbatim": true,
        "shown": "You can always run Codex Luna, Claude Haiku, Cursor Grok 4.6 low, or Antigravity Gemini Hydrogen; use debug logins where possible or give me commands to log in."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D93-source",
        "excerpt": "its fine, just use hydrogen for testing",
        "verbatim": true,
        "shown": "It is fine, just use Hydrogen for testing."
      }
    ],
    "kind": "ruling",
    "statement": "Debug test traffic may use Codex Luna, claude-haiku-5-5, Cursor Grok 4.6 low, and Antigravity Gemini Hydrogen without per-run asks, against debug setups only. Never use Neon for test traffic, and never pass --dangerously-skip-permissions.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D93-source",
        "excerpt": "you can always run any luna, haiku, grok 4.6 low or agy gemini hydrogen.  use debu loging sif psosilbe or giv eme commadns to login.",
        "verbatim": true,
        "shown": "You can always run Codex Luna, Claude Haiku, Cursor Grok 4.6 low, or Antigravity Gemini Hydrogen; use debug logins where possible or give me commands to log in."
      }
    }
  },
  {
    "id": "D94",
    "title": "Read ground-truth code before answering, require independent multi-model review, and delegate mechanical work",
    "sources": [
      {
        "href": "work-logs/worklog-2026-11-28.html#D94-source",
        "excerpt": "you didnt even fuckign read teh code before yo uanswed me?  use subagens enxt tiem or do fuckign reserach",
        "verbatim": true,
        "shown": "Read the code or use research subagents before answering state questions."
      },
      {
        "href": "work-logs/worklog-2026-11-28.html#D94-source",
        "excerpt": "he will hel you bes the chan he is the advisor.  you can delegate to impemeation to opus/neon.  verifiers sol, reviwer neon/sol.",
        "verbatim": true,
        "shown": "Use dedicated seats: implementation on Opus or Neon, verification on Sol, independent review on Neon or Sol."
      }
    ],
    "kind": "ruling",
    "statement": "Leads must inspect ground-truth code or evidence before answering state questions. Every batch and pull request passes independent multi-model review, and mechanical edits and builds are delegated off the Lead seat.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "work-logs/worklog-2026-11-28.html#D94-source",
        "excerpt": "you didnt even fuckign read teh code before yo uanswed me?  use subagens enxt tiem or do fuckign reserach",
        "verbatim": true,
        "shown": "Read the code or use research subagents before answering state questions."
      }
    }
  },
  {
    "id": "D95",
    "kind": "choice",
    "title": "sessions/DEL-16 · How Central replays a session secret after a Router crash before save (D77)",
    "question": "Central currently stores only a one-way secret_hash (migration 0011) with no sealing key. To support your D77 crash-recovery re-register without breaking D25 or weakening normal duplicate rejection, how should Central handle a post-crash retry?",
    "options": [
      {
        "id": "rotate-never-used-secret",
        "title": "A · Rotate a never-used secret on explicit CrashRecovery retry (no sealing key in Central)"
      },
      {
        "id": "aead-sealing-key-in-central",
        "title": "B · Add a host-supplied AEAD sealing key + secret_ciphertext column in Central to decrypt and replay the exact first secret"
      },
      {
        "id": "defer-d77-replay-for-now",
        "title": "C · Ship D57 initial register first (reject duplicate register) and defer D77 crash-recovery replay to a dedicated follow-up"
      }
    ],
    "recommended": {
      "option": "rotate-never-used-secret",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "rotate-never-used-secret",
      "decision": "Store one-way secret_hash only (no Central sealing key) with an explicit SecretBindingState (Unconfirmed | Confirmed) state-machine enum (no nullable last_authenticated_at timestamp): CrashRecovery with matching launch facts rotates secret_hash while Unconfirmed, and the first valid authenticate_live_session acts as the implicit Ack transitioning to Confirmed and locking the secret permanently. Keep central_session_id (UUIDv7) as the permanent PK with (machine_id, enrollment_id) as attachment columns for future Fly/OIDC VM hydration, and seal local Router session secrets behind a 2-method LocalSecretSealer trait.",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#D95-answer",
        "excerpt": "ok so make a hash. bu tlast authecated feels wierd",
        "verbatim": true,
        "shown": "Make a hash, but last_authenticated feels weird — use an explicit Unconfirmed | Confirmed state enum instead."
      }
    }
  },
  {
    "id": "D96",
    "kind": "choice",
    "title": "sessions/DEL-16 · Keep access_actor_identities until DEL-03 or drop it now in migration 0017 (D83)",
    "question": "Migration 0016 is already taken by login_used_client_link_jtis, and ~60 live callers/tests across fleet-workspace-access and fleet-mail still query access_actor_identities. Should migration 0017 keep access_actor_identities intact until DEL-03 migrates those callers, or fold DEL-03 into DEL-16 and drop it now?",
    "options": [
      {
        "id": "keep-until-del03",
        "title": "A · Rename actor_sessions to actor_machine_sessions in migration 0017 and keep access_actor_identities until DEL-03"
      },
      {
        "id": "drop-now-with-del03-callers",
        "title": "B · Fold DEL-03's ~60 caller rewrites into DEL-16 and DROP TABLE access_actor_identities in migration 0017"
      }
    ],
    "recommended": {
      "option": "keep-until-del03",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "keep-until-del03",
      "decision": "A · Rename actor_sessions to actor_machine_sessions in migration 0017 and keep access_actor_identities until DEL-03",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD96-answer",
        "excerpt": "make sure it wont be msised",
        "verbatim": true
      }
    }
  },
  {
    "id": "D97",
    "kind": "choice",
    "title": "sessions/DEL-16 · Breaking the circular dependency with workspace-collaboration (D86)",
    "question": "workspace-collaboration/DEL-01 depends on sessions/DEL-16, yet D86 requires sessions/DEL-16 to enforce bilateral workspace collaboration. How should DEL-16 cross that boundary?",
    "options": [
      {
        "id": "trait-with-fail-closed-standin",
        "title": "A · Define a BilateralCollaborationChecker trait in fleet-actor-identity with a fail-closed stand-in (returns false) until workspace-collaboration/DEL-01 lands"
      },
      {
        "id": "early-table-in-del16",
        "title": "B · Create the workspace_collaborations SQL table early inside sessions/DEL-16"
      }
    ],
    "recommended": {
      "option": "trait-with-fail-closed-standin",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-30",
      "chosen": "early-table-in-del16",
      "decision": "B · Create the workspace_collaborations SQL table early inside sessions/DEL-16",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD97",
        "excerpt": "B · Create the workspace_collaborations SQL table early inside sessions/DEL-16"
      }
    }
  },
  {
    "id": "D98",
    "kind": "choice",
    "title": "sessions/DEL-16 · Drop actor_ended_session_addresses tombstone table and settle D79 vs sessions/D84 (default_workspace_id on Welcome)",
    "question": "Single-active-run_id WebSocket ordering, D95 CrashRecovery, and actor_machine_sessions (state = 'ended') already cover ended-session reconciliation without a separate actor_ended_session_addresses table (D63). Separately, 27 Nov initiative/D79 says Central knows nothing of default workspaces (Router owns defaults), whereas 28 Nov sessions/D84 proposed storing nullable login_machines.default_workspace_id in Central and sending it on DataFrame::Welcome. Which exact schema and wire contract do you approve for sessions/DEL-16?",
    "options": [
      {
        "id": "drop-ended-addresses-and-honor-d79",
        "title": "A · Drop actor_ended_session_addresses (query actor_machine_sessions state = 'ended'), honor D79 (no default_workspace_id in Central or Welcome), and keep live workspace allowance checks + WorkspaceWithdrawn"
      },
      {
        "id": "keep-ended-addresses-and-honor-d79",
        "title": "B · Keep separate actor_ended_session_addresses tombstone table + EndedSessionsSince, keep live allowance checks + WorkspaceWithdrawn, and honor D79 (no default_workspace_id in Central or Welcome)"
      },
      {
        "id": "include-central-default-on-welcome",
        "title": "C · Drop actor_ended_session_addresses, keep live allowance checks + WorkspaceWithdrawn, AND keep sessions/D84 (store default_workspace_id in Central and send it on DataFrame::Welcome, superseding D79)"
      }
    ],
    "recommended": {
      "option": "drop-ended-addresses-and-honor-d79",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "drop-ended-addresses-and-honor-d79",
      "decision": "A · Drop actor_ended_session_addresses (query actor_machine_sessions state = 'ended'), honor D79 (no default_workspace_id in Central or Welcome), and keep live workspace allowance checks + WorkspaceWithdrawn",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD98-answer",
        "excerpt": "yes",
        "verbatim": true
      }
    }
  },
  {
    "id": "D99",
    "kind": "choice",
    "title": "wakes/DEL-02 · Who owns cache keep-warm provider defaults and cross-machine overrides?",
    "question": "On 28 Nov you asked whether provider cache keep-warm defaults should live in a Central migration with code defaults or be reported by each Router on connect, with overridable configuration across machines. Which ownership model should wakes/DEL-02 build?",
    "options": [
      {
        "id": "central-code-defaults-plus-sparse-overrides",
        "title": "A · Central compiled provider defaults + sparse Central SQL override table (org -> workspace -> machine -> session)"
      },
      {
        "id": "router-reports-defaults-on-connect",
        "title": "B · Router advertises fresh provider/harness default cadences on connect; Central stores only explicit overrides"
      },
      {
        "id": "sql-migration-seeded-defaults",
        "title": "C · Seed provider default rows via SQL migration into Central's keep-warm config table"
      }
    ],
    "recommended": {
      "option": "central-code-defaults-plus-sparse-overrides",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "central-code-defaults-plus-sparse-overrides",
      "decision": "A · Central compiled provider defaults + sparse Central SQL override table (org -> workspace -> machine -> session)",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD99-answer",
        "excerpt": "code defaults and central overrrides in database fo rocnfig, so ths iis off",
        "verbatim": true
      }
    }
  },
  {
    "id": "D100",
    "kind": "choice",
    "title": "M2 Acceptance · Scope boundary for schedules-and-runs/DEL-01 and approvals/DEL-03 V3 Case 5",
    "question": "Both deliverables passed all real Tokio + Cloudflare DO workerd engine tests today, leaving two narrow scope/proof calls: schedules-and-runs/DEL-01 has its run-log table & MCP port in DEL-02, and approvals/DEL-03 passed 10/11 V3 cases but lacks an automated per-guard removal witness across all 96 guard groups (Case 5). How should we close them?",
    "options": [
      {
        "id": "accept-schedules-del01-and-build-v3-case5",
        "title": "A · Accept schedules-and-runs/DEL-01 now (run-log + MCP stay in DEL-02) and build the V3 Case 5 guard-removal witness before accepting approvals/DEL-03"
      },
      {
        "id": "accept-both-now",
        "title": "B · Accept both now (run-log in DEL-02; treat existing 10/11 V3 positive+negative suite as sufficient for approvals/DEL-03)"
      },
      {
        "id": "hold-both-until-closed",
        "title": "C · Hold schedules-and-runs/DEL-01 until DEL-02's run-log lands AND hold approvals/DEL-03 until V3 Case 5 is built"
      }
    ],
    "recommended": {
      "option": "accept-schedules-del01-and-build-v3-case5",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "accept-schedules-del01-and-build-v3-case5",
      "decision": "A · Accept schedules-and-runs/DEL-01 now (run-log + MCP stay in DEL-02) and build the V3 Case 5 guard-removal witness before accepting approvals/DEL-03",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD100-answer",
        "excerpt": "moveing vericiaiton in the same milestone is allowed",
        "verbatim": true
      }
    }
  },
  {
    "id": "D101",
    "kind": "choice",
    "title": "Prod Multi-Workspace & UI Unblock · Priority for D9 ListOrganizationMachines + SetMachineWorkspaceAllowance",
    "question": "Today on live production, creating the Sunstack Workflows workspace left Sunbook blocked with 'workspace is not allowed' because there is no admin RPC/CLI yet to grant an enrolled Mac access to a new workspace, and the UI Lead is waiting on our agreed D9 ListOrganizationMachines RPC for DEL-UI-2. Should we ship both next alongside M2?",
    "options": [
      {
        "id": "ship-d9-and-allowance-next",
        "title": "A · Build D9 ListOrganizationMachines + SetMachineWorkspaceAllowance (Central RPC + CLI) next alongside M2"
      },
      {
        "id": "defer-until-after-m2-core",
        "title": "B · Hold both until M2 sessions/DEL-16 and wakes/DEL-02 land (Sunbook stays on Switchboard workspace only until then)"
      }
    ],
    "recommended": {
      "option": "ship-d9-and-allowance-next",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "ship-d9-and-allowance-next",
      "decision": "A · Build D9 ListOrganizationMachines + SetMachineWorkspaceAllowance (Central RPC + CLI) next alongside M2",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD101-answer",
        "excerpt": "why did i ahv etko decide this?  it sth erigh tthign to do?  why i care when thigns ar eodne?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D102",
    "kind": "choice",
    "title": "Prod Cleanup · Delete or keep legacy collaboration-central and old staging workers on askluna-production?",
    "question": "Production switchboard-central and switchboard-auth are now live across both enrolled Macs (Sunbook & Sunclaw). Deleting the old collaboration-central and legacy staging Cloudflare workers (and their Durable Object storage) is irreversible. Should we keep them untouched for a 48-hour cool-off window or delete them now?",
    "options": [
      {
        "id": "keep-48h-cooloff",
        "title": "A · Keep old collaboration-central and legacy staging workers untouched for a 48-hour cool-off window"
      },
      {
        "id": "delete-legacy-workers-now",
        "title": "B · Delete old collaboration-central and legacy staging workers now"
      }
    ],
    "recommended": {
      "option": "keep-48h-cooloff",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-30",
      "chosen": "keep-48h-cooloff",
      "decision": "A · Keep old collaboration-central and legacy staging workers untouched for a 48-hour cool-off window; deletion remains strictly held until a local Durable Object DB backup is preserved and separate explicit owner authorization is given",
      "source": {
        "href": "decisions-2026-11-30-m2-unblock.html#initiative%2FD102",
        "excerpt": "A · Keep old collaboration-central and legacy staging workers untouched for a 48-hour cool-off window (review f372fe64-079b-44e0-8adc-8fd190909f4b)"
      }
    }
  },
  {
    "id": "D103",
    "kind": "choice",
    "title": "What should Central do if a Mac sends End for a session Central never registered?",
    "question": "If a Mac tries to register a new agent session, the message gets lost on the network, and the Mac sends End to clean up, Central has no row for that session. Should Central ignore it as a clean no-op (keeping every column in the sessions table required/NOT NULL), or invent a tombstone to guard against a late-arriving Register from the dead connection?",
    "options": [
      {
        "id": "ended-never-registered-row-kind",
        "title": "A · Store a special 'ended, never registered' row in the sessions table (makes 5 core columns nullable)"
      },
      {
        "id": "drop-r2-unknown-address-end",
        "title": "B · Clean no-op: write nothing, keep every core column strictly NOT NULL, zero tombstones"
      },
      {
        "id": "restore-tombstone-table",
        "title": "C · Keep a separate tombstone table for unseen ended addresses"
      }
    ],
    "recommended": {
      "option": "drop-r2-unknown-address-end",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-30",
      "chosen": "drop-r2-unknown-address-end",
      "decision": "B · Clean no-op: write nothing when Central gets End for an unseen session, keep every core column strictly NOT NULL, zero tombstones (if causal ordering is ever needed later, handle it via an event log + Lamport clock)",
      "source": {
        "href": "decisions-2026-12-01-owner-review.html#initiative%2FD103-answer",
        "excerpt": "no no stombsotne sits not a good snwercio. allf othes fucnitosn can be nooops, and also if we really need this keep an event log and hten process them with lamport closk later. rngiht nwo tis not rquired. ... no need for wierd cons ye eveyr olumn shodu be not null i agree",
        "verbatim": true
      }
    }
  },
  {
    "id": "D104",
    "kind": "choice",
    "title": "When should the TUI be allowed to watch a live agent session on your Mac?",
    "question": "The TUI needs two things from the Router: (1) rich session data (messages + real tool commands, diffs, and output in a clean format), and (2) permission to stream a live session. We can build the data format and real tool events now while Central approvals are still being finished. Should the Router refuse to stream live sessions to the TUI until the full Central approvals system is finished (your 22 Nov no-shortcuts rule), or allow a temporary debug-only local stream sooner so you can see live turns in the TUI earlier?",
    "options": [
      {
        "id": "keep-d34-strict",
        "title": "A · No shortcuts: build the data format & sample transcripts now so the TUI agent builds the UI immediately, and turn on live streaming once Central sessions + approvals are done"
      },
      {
        "id": "debug-only-watch-after-del16",
        "title": "B · Debug-only local preview sooner: let a local debug Router stream live turns to the TUI as soon as Central session registration lands (before approvals finish), keeping production strictly gated"
      }
    ],
    "recommended": {
      "option": "keep-d34-strict",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-30",
      "chosen": "keep-d34-strict",
      "decision": "A · No shortcuts: build the data format & sample transcripts now so the TUI agent builds the UI immediately, and turn on live streaming once Central sessions + approvals are done",
      "source": {
        "href": "decisions-2026-12-01-owner-review.html#initiative%2FD104",
        "excerpt": "A · No shortcuts: build the data format & sample transcripts now so the TUI agent builds the UI immediately, and turn on live streaming once Central sessions + approvals are done"
      }
    }
  },
  {
    "id": "D105",
    "kind": "choice",
    "title": "How should we finish the independent review of the Sign-in & Admin UX pull request (PR #32)?",
    "question": "PR #32 fixes the broken Sign-in and Organization Admin web pages and its automated tests are 100% green, blocking the UI Lead's next branch and the live sign-in worker deploy. Our OpenAI Sol reviewer hit OpenAI's cyber-policy gate on the passkey/2FA auth code (asking for a hardware-key Codex re-login). Should we switch just this one web-auth PR to a fresh Claude Opus reviewer so it can merge and deploy right away, or wait until you re-authenticate Codex CLI with your hardware key?",
    "options": [
      {
        "id": "authorize-fresh-opus-reviewer-for-pr32",
        "title": "A · Use a fresh independent Claude Opus reviewer for PR #32 only (merges & deploys right away; Rust PRs stay on OpenAI Sol)"
      },
      {
        "id": "reauth-sol-with-hardware-key",
        "title": "B · Wait until you re-authenticate Codex CLI with your hardware key so OpenAI Sol reviews PR #32"
      }
    ],
    "recommended": {
      "option": "authorize-fresh-opus-reviewer-for-pr32",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-30",
      "chosen": "authorize-fresh-opus-reviewer-for-pr32",
      "decision": "A · Use a fresh independent Claude Opus reviewer for PR #32 only (merges & deploys right away; Rust PRs stay on OpenAI Sol)",
      "source": {
        "href": "decisions-2026-12-01-owner-review.html#initiative%2FD105",
        "excerpt": "A · Use a fresh independent Claude Opus reviewer for PR #32 only (merges & deploys right away; Rust PRs stay on OpenAI Sol)"
      }
    }
  },
  {
    "id": "D106",
    "kind": "ruling",
    "title": "Human workspace membership (workspace_members) and person ∩ workspace enforcement run in M2b parallel after M2, keeping M3/M4 pure TUI",
    "sources": [
      {
        "href": "decisions.html#D106-source",
        "excerpt": "mf3 is fine it ened sto b eslotted in",
        "verbatim": true,
        "shown": "M3 is fine, it needs to be slotted in."
      },
      {
        "href": "decisions.html#D106-source",
        "excerpt": "why did you ptu stuf fin in m3 aht  dostn bbelogn to tui mvp and tui full driving /",
        "verbatim": true,
        "shown": "Why did you put stuff in M3 that doesn't belong to TUI MVP and TUI full driving?"
      },
      {
        "href": "decisions.html#D106-source",
        "excerpt": "ok so ehrs the tdea we ahve m3 -> then we can do m4/m5 then itnegration m6 and check sof everything",
        "verbatim": true,
        "shown": "Here's the idea: we have M3 -> then we can do M4/M5 -> then integration M6 and checks of everything."
      }
    ],
    "statement": "Central owns human-to-workspace membership (workspace_members, Person WS add/remove/list RPCs, CLI, and Specta browser types) and enforces D92 person ∩ workspace access as core deliverable workspace-collaboration/DEL-04 in M2b (parallel after M2, independent of TUI). M3 stays pure TUI MVP and M6 integrates everything, retires legacy interfaces, packages launchd, and runs end-to-end checks. (Note: the initial post-M3 parallel M4/M5 ordering in this ruling was subsequently refined by initiative/D109, which sequences M4 ahead of the post-M4 harness milestones M5a -> M5b || M5c.)",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-01",
      "source": {
        "href": "decisions.html#D106-source",
        "excerpt": "ok so ehrs the tdea we ahve m3 -> then we can do m4/m5 then itnegration m6 and check sof everything",
        "verbatim": true,
        "shown": "Here's the idea: we have M3 -> then we can do M4/M5 -> then integration M6 and checks of everything."
      }
    }
  },
  {
    "id": "D107",
    "kind": "ruling",
    "title": "Claude stays on the ACP client through M3 and M4 and moves to its native SDK harness in M5b (planned in harness-contract/DEL-11)",
    "sources": [
      {
        "href": "decisions.html#D107-source",
        "excerpt": "if that needs to be replaced then we can keep Claude as ACP then later replace it in a later milestone, but it needs to be planned."
      }
    ],
    "statement": "Claude remains behind the Router's ACP client (via @agentclientprotocol/claude-agent-acp) for M3 and M4 so M3 ships all three ACP agents cleanly, while harness-contract/DEL-11 in M5b (refined by initiative/D109) explicitly plans the SDK replacement: fill the identical M3 session item with full tool detail, re-record Claude's published examples through the SDK harness, and retire the Claude ACP adapter route once the SDK route passes.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-01",
      "source": {
        "href": "decisions.html#D107-source",
        "excerpt": "if that needs to be replaced then we can keep Claude as ACP then later replace it in a later milestone, but it needs to be planned."
      }
    }
  },
  {
    "id": "D108",
    "kind": "ruling",
    "title": "Codex stays after M4 (M5c); M3 Stage 1 ships the three ACP agents (Claude, Cursor, Antigravity)",
    "sources": [
      {
        "href": "decisions.html#D108-source",
        "excerpt": "ok lets do m5 codex",
        "verbatim": true
      }
    ],
    "statement": "Codex remains in the post-M4 harness phase (harness-contract/DEL-07 acceptance in M5a followed by harness-contract/DEL-02 and sessions/DEL-19 in M5c, as refined by initiative/D109 — superseding earlier parallel-with-M4 phrasing) rather than being pulled into M3 Stage 1 or built as a throwaway stopgap. M3 Stage 1 focuses strictly on the three ACP agents (Claude via ACP, Cursor, Antigravity), while Codex continues using its native app-server and TUI until M5c plugs Codex behind the harness trait filling the exact same M3 session item.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-01",
      "source": {
        "href": "decisions.html#D108-source",
        "excerpt": "ok lets do m5 codex",
        "verbatim": true
      }
    }
  },
  {
    "id": "D109",
    "kind": "ruling",
    "title": "Parallel Claude SDK (M5b) and Codex App-Server (M5c) milestones after M4, plus two architecture-path project tracks (Harness & Sessions -> Daemon -> Gateway -> TUI)",
    "sources": [
      {
        "href": "decisions.html#D109-source",
        "excerpt": "the milestones make sense with initiative. I'll go check project after breakfast. yes let's do claude sdk and codex sdk as their own milestones, sorry for confusion, they are parallel works after M4, does that make sense?"
      },
      {
        "href": "decisions.html#D109-source",
        "excerpt": "tell the lead to update the docs, I'll check project and milestone. There should be a project for harness and sessions -> and a project from daemon -> gateway and TUI."
      }
    ],
    "statement": "Refines D106, D107, and D108. Per the owner's direction, Claude native SDK and Codex app-server each get their own parallel milestone after M4, and projects follow the two architecture tracks (Harness & Sessions -> Daemon -> Gateway -> TUI). To execute that direction cleanly without breaking existing cross-project citations or active M2 PRs, the Initiative Lead maps post-M4 harnesses into shared prerequisite M5a (Harness Trait & Controller Core: acceptance of harness-contract/DEL-07 including piece 2c, assumptions A4/A5, and the harness-contract/D86 layout gate, plus DEL-06 controller out of Host, DEL-10 store interface, DEL-12 Antigravity ACP sign-in/Neon, and sessions/DEL-14), with acceptance of harness-contract/DEL-07 unlocking parallel M5b (Claude Native SDK: harness-contract/DEL-11) and M5c (Codex App-Server: harness-contract/DEL-02, sessions/DEL-19, messages/DEL-07..08). Track A (Harness & Sessions) keeps existing Router project IDs (harness-contract, session-stream, mac-cutover/DEL-11, sessions); Track B registers daemon-gateway-tui (DEL-01 Stage 1 TUI cutover + local gateway + QUIC test-peer replay; DEL-02 Stage 2 agentstudio-daemon QUIC-to-/mcp/session bridge + live watch under M2 admission).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-01",
      "source": {
        "href": "decisions.html#D109-source",
        "excerpt": "yes let's do claude sdk and codex sdk as their own milestones, sorry for confusion, they are parallel works after M4, does that make sense?"
      }
    }
  },
  {
    "id": "D110",
    "kind": "ruling",
    "title": "Dedicated Mac credentials.sqlite owns machine_identity and universal session_credentials (zero secrets in session metadata or queue DBs)",
    "sources": [
      {
        "href": "decisions.html#D110-source",
        "excerpt": "ok lets do that",
        "verbatim": true
      }
    ],
    "statement": "Encrypted Central auth material on a Mac/VM lives exclusively in a dedicated chmod 0600 credentials.sqlite file wrapped by the local Keychain (or VM mounted/KMS) AES-256-GCM envelope key: both machine_identity (including enrollment_sealed) and universal session_credentials (keyed by central_session_id for all harnesses: Claude, Cursor, Antigravity, Codex) commit atomically in credentials.sqlite. Session metadata/ops (provider-operations.sqlite), delivery queues (machine_local.sqlite), and M3 session content hold zero auth secrets.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D110-source",
        "excerpt": "ok lets do that",
        "verbatim": true
      }
    }
  },
  {
    "id": "D111",
    "kind": "ruling",
    "title": "Sessions are portable and re-attachable across VM swaps and Mac re-enrollments",
    "sources": [
      {
        "href": "decisions.html#D111-source",
        "excerpt": "yes",
        "verbatim": true
      }
    ],
    "statement": "Refines sessions/D57. A session's Central identity (central_session_id, workspace, creator, roles, wakes, schedules, threads, and DMs) is separated from its mutable current host attachment (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation). Re-attaching a session to a new VM or re-enrolled Mac rotates secret_hash, bumps attachment_generation, and immediately fences the previous host without killing the session identity or its wakes/schedules.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D111-source",
        "excerpt": "yes",
        "verbatim": true
      }
    }
  },
  {
    "id": "D112",
    "kind": "ruling",
    "title": "Bot naming and isolation: Workspace Bot (1 home workspace), Switchboard Bot (org-level unscoped mode), and External Bot (post-Approvals DEL-03)",
    "sources": [
      {
        "href": "decisions.html#D112-source",
        "excerpt": "SHoukld this be called workspace bot?",
        "verbatim": true
      }
    ],
    "statement": "Refines workspace-collaboration/DEL-02 and DEL-03. The single-home-workspace bot subtype (built in #514, mig 0024) is named Workspace Bot (actor_workspace_bots, strictly 1 home workspace_id, bilateral W <-> W2 collaboration). The name Switchboard Bot is reserved for a future org-level Switchboard-hosted bot with no single home workspace communicating across explicitly allowed workspaces. Third-party External Bots and per-workspace capability grants remain deferred to workspace-collaboration/DEL-03 after Wakes, Create Sessions, and Approvals ship.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D112-source",
        "excerpt": "SHoukld this be called workspace bot?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D113",
    "kind": "ruling",
    "title": "M2 delivery priority: Wakes working first -> Cross-Mac Create Sessions -> Fresh Staging -> Prod Cutover (Central Approvals intact; fast as text; D76 authority)",
    "sources": [
      {
        "href": "decisions.html#D113-source",
        "excerpt": "i need wakes frsit. then i need create sesions",
        "verbatim": true
      }
    ],
    "statement": "No prod Central cutover or Homebrew v0.1.180 release before Goal #1 (Wakes working on real sessions across Claude, Cursor, and Antigravity ACP with Hop 1 per-session MCP proof and Central-authenticated start intake — zero local-socket bypass; Approvals remains 100% Central) and Goal #2 (Cross-Mac CreateSession over Central CallMac) pass fresh two-Mac staging (a02 Tokio + a03 Cloudflare). Pre-cutover cleanups also widen fast to harness-defined Option<String> text and set D76 running-session settings authority to Owner = any setting from any client, Parent/Delegate = model/effort/fast/non-full-access mode, with bypassPermissions strictly Owner-only.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D113-source",
        "excerpt": "i need wakes frsit. then i need create sesions",
        "verbatim": true
      }
    }
  },
  {
    "id": "D114",
    "kind": "ruling",
    "title": "Portable session moves (D111 Option B): Owner recovery + additive automatic live-session move strictly within same workspace and same user",
    "sources": [
      {
        "href": "decisions.html#D114-source",
        "excerpt": "a agent or sesison movign is what Yo usay right? it must belong to teh same workspace. same for user?",
        "verbatim": true
      }
    ],
    "statement": "Portable session reattachment supports BOTH Owner-authorized recovery (already in Lane 3 / PR #521 for dead-VM or wiped-Keychain recovery) AND an additive follow-up path allowing a healthy running machine to hand off a live session automatically to another machine without Owner clicks. Both paths enforce strict invariants: the session stays in the exact same workspace, stays with the exact same user/owner, and the destination machine must be allowed for that workspace.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D114-source",
        "excerpt": "a agent or sesison movign is what Yo usay right? it must belong to teh same workspace. same for user?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D115",
    "kind": "ruling",
    "title": "Switchboard PR CI keeps 100% of fuzz proofs on every PR (~15-18m) and pursues caching/execution speedups without dropping proofs",
    "sources": [
      {
        "href": "decisions.html#D115-source",
        "excerpt": "i talked to the u i lead maybe we can ukse cachign or other ways to spee dhtings up?",
        "verbatim": true
      }
    ],
    "statement": "Switchboard PR CI retains 100% of the 1,602 S2/Hegel fuzz cases on every pull request (zero proof reduction on PRs; no move to nightly-only). Further CI latency reductions must come from caching or faster execution mechanics while preserving full pre-merge fuzz proof coverage.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D115-source",
        "excerpt": "i talked to the u i lead maybe we can ukse cachign or other ways to spee dhtings up?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D116",
    "kind": "ruling",
    "title": "M2b multi-person roles and strict workspace membership (closes D28): Org Owner/Manager/Member, Workspace Manager/Member, auto-add creator",
    "sources": [
      {
        "href": "decisions.html#D116-source",
        "excerpt": "each workspace has manager or member; each org has owner (admin) manager or member?",
        "verbatim": true
      }
    ],
    "statement": "M2b (workspace-collaboration/DEL-04) uses a two-level role model with strict workspace_members enforcement: Organization roles are Owner (admin), Manager, and Member (Owners and Managers may create workspaces; Members only join workspaces); in the original ruling, Workspace roles were Manager and Member. Creating a workspace automatically adds the creator as its first Workspace Manager. Even the Organization Owner must explicitly join a workspace they did not create or join before viewing its threads or answering its approvals, leaving a clear audit trail (superseding D28 for M2b). D123 refines which workspace presets are active for M2b. The organization roles, creator enrollment, and strict workspace-membership requirements in D116 still govern.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-04",
      "source": {
        "href": "decisions.html#D116-source",
        "excerpt": "each workspace has manager or member; each org has owner (admin) manager or member?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D117",
    "kind": "ruling",
    "title": "Standing delivery model roster going forward: Opus 5.5 Milestone Leads & Implementers, Sol Verifiers & Reviewers, Operator/helper for releases (Fable Session/TUI Lead exempt)",
    "sources": [
      {
        "href": "decisions.html#D117-source",
        "excerpt": "tell all agents opus impementor sol verifier, sol reviwer. tell all leads i eman",
        "verbatim": true
      }
    ],
    "statement": "For all future milestone slices going forward, Milestone Leads and Implementers run on Claude Opus 5.5 (Claude lineage), and Verifiers and Reviewers run on OpenAI Sol (gpt-6.2-sol, OpenAI lineage), satisfying different-lineage Verifier and Reviewer provenance by construction. Only the Fable Session/TUI Lead (b6c5a046) is exempt and keeps its own model arrangement. Prescribed release/cutover runs use a lightweight Operator/helper rather than a Milestone Lead. Merged worktrees are cleaned up immediately after squash-merge via /sunstack-dev:practices-cleanup.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-05",
      "source": {
        "href": "decisions.html#D117-source",
        "excerpt": "tell all agents opus impementor sol verifier, sol reviwer. tell all leads i eman",
        "verbatim": true
      }
    }
  },
  {
    "id": "D118",
    "kind": "ruling",
    "title": "Non-router interactive session admission ships in two steps: MVP1 CLI override (v0.1.181) then MVP2 approval link + Switchboard Web UI",
    "sources": [
      {
        "href": "decisions.html#D118-source",
        "excerpt": "mvp1 no approval unblcokiign. mvp2 we nee dto approve a non router session joinigng a worksapce yes? with ui?",
        "verbatim": true
      }
    ],
    "statement": "Directly-opened interactive sessions (Antigravity, Claude Code CLI, Codex CLI, Cursor CLI) join an enrolled Mac's workspace in two stages: (1) MVP1 (v0.1.181, Mac-only, zero Central changes) adds `codex-router session admit --workspace <ws> [--session <id>] [--harness <h>]` over private host.sock, calling Central's existing RegisterFleetSessionRpc (creator: RouterOperator), persisting session_credentials in 0600 credentials.sqlite, writing a persistent 0600 Hop 1 bearer token in <router-root>/mcp-tokens/<session-id> reloaded across Host restarts, wiring agent-collaboration CLI Hop 1 bearer auto-pickup, returning honest sessionNotAdmitted errors instead of centralUnavailable, and updating the collaboration skills; (2) MVP2 adds an Owner Workspace-Join Approval flow that prints a clickable https://auth.getagentswitchboard.com/approvals/<id> link so the owner inspects and approves non-router sessions joining a workspace in Switchboard Web UI, after which MVP1's unapproved override is retired or gated.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-05",
      "source": {
        "href": "decisions.html#D118-source",
        "excerpt": "mvp1 no approval unblcokiign. mvp2 we nee dto approve a non router session joinigng a worksapce yes? with ui?",
        "verbatim": true
      }
    }
  },
  {
    "id": "D119",
    "kind": "ruling",
    "title": "Two approval families in Central: Live Agent Waiters (approval_lifecycle_requests) vs. One Shared Durable Central Action Envelope (migration 0028)",
    "sources": [
      {
        "href": "decisions.html#D119-source",
        "excerpt": "q1-opt-a-shared-envelope",
        "verbatim": true
      }
    ],
    "statement": "Keep live provider approvals and provider questions in approval_lifecycle_requests, tied to a live Mac waiter with its one-hour timer and DeliverEnding. Durable Central action requests use one Central-owned lifecycle, expiry, inbox, and deep-link envelope with typed kind details, authority, and commit effects. Migration 0028 introduces the shared envelope for workspace_join. D118 adds session_join on that envelope in its approved later build window. The shared model covers owner_decision and workspace_bot; their existing storage may be folded or bridged under a separately recorded rollout disposition.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D119-source",
        "excerpt": "q1-opt-a-shared-envelope",
        "verbatim": true
      }
    }
  },
  {
    "id": "D120",
    "kind": "ruling",
    "title": "Retire unused unproven_call approval path after M2 Release 1a + DEL-15 land; direct CLI callers join via D118",
    "sources": [
      {
        "href": "decisions.html#D120-source",
        "excerpt": "q2-opt-a-retire",
        "verbatim": true
      }
    ],
    "statement": "The unused unproven_call approval variant (0 production callers across codex-router) is retired after M2 Release 1a (#526) and Release 1b Parent Approvals (DEL-15, #525) land. Non-router interactive CLI sessions join a workspace through the D118 session-join approval flow rather than per-call unproven_call approvals.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D120-source",
        "excerpt": "q2-opt-a-retire",
        "verbatim": true
      }
    }
  },
  {
    "id": "D121",
    "kind": "ruling",
    "title": "D118 session-join approval authority: active Workspace Manager or workspace-joined Org Owner (signed-in, no fresh 2FA step-up)",
    "sources": [
      {
        "href": "decisions.html#D121-source",
        "excerpt": "q3-opt-a-mgr-no-2fa",
        "verbatim": true
      }
    ],
    "statement": "Once the Mac is enrolled in the organization and allowed in the target workspace, a signed-in active Workspace Manager with ApproveSessionJoin, or the signed-in Org Owner after becoming an active member of that workspace, may approve the D118 direct CLI session join. Approval requires no fresh 2FA under D16. Apply D17 and D116 to workspace access, including an audited self-join when the Org Owner has yet to join. Enrollment and machine allowance remain separate policy gates.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D121-source",
        "excerpt": "q3-opt-a-mgr-no-2fa",
        "verbatim": true
      }
    }
  },
  {
    "id": "D122",
    "kind": "ruling",
    "title": "D118 MVP2 sequencing: settle 0028 now; finish #526, #525, and Switchboard #59 before D118 build; retire RouterOperator in prod after MVP2 ships",
    "sources": [
      {
        "href": "decisions.html#D122-source",
        "excerpt": "q4-opt-a-after-m2",
        "verbatim": true
      }
    ],
    "statement": "Settle the shared approval model and role contract before migration 0028 is written. Finish M2 Release 1a (#526), Parent Approvals DEL-15 (#525), and the joined staging proof and merge of Switchboard #59 before beginning the D118 MVP2 build. The CLI prints the clickable Switchboard /approvals/<id> link and offers --wait. Retire the temporary MVP1 SessionCreator::RouterOperator {} admission override in production after MVP2 is available there.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D122-source",
        "excerpt": "q4-opt-a-after-m2",
        "verbatim": true
      }
    }
  },
  {
    "id": "D123",
    "kind": "ruling",
    "title": "Strict separation of WorkspacePermission, WorkspaceRole (workspace_manager / workspace_operator / reserved workspace_member), and Policy in Central",
    "sources": [
      {
        "href": "decisions.html#D123-source",
        "excerpt": "WorkspaceRole vs WorkspacePermission vs Policy separation (2026-12-06 08:02 EST)"
      }
    ],
    "statement": "Refines initiative/D116. Central handlers check concrete WorkspacePermission variants (such as UseMachines, UseWorkspaceBots, ManageWorkspace, and ApproveSessionJoin — exact grant matrix settled per feature scope) rather than raw role names. WorkspaceRole is a distinct Rust enum from OrganizationRole stored on workspace_members.role and resolved to permissions in one central resolver: workspace_manager (Manage + Machines + Bots) and workspace_operator (Machines + Bots) are active in M2b, while workspace_member (Board and Workspace Bots only, no Machines) is reserved in the typed enum and specification with activation deferred. Policy controls (AllowMachine, Track 2 timed leases, 2FA step-up) stay separate from roles and permissions.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D123-source",
        "excerpt": "WorkspaceRole vs WorkspacePermission vs Policy separation (2026-12-06 08:02 EST)"
      }
    }
  },
  {
    "id": "D124",
    "kind": "ruling",
    "title": "CLI whoami --json hard cutover (D-A1): machineId = Central enrolled Fleet ID, split local serviceId, add dmAddress",
    "sources": [
      {
        "href": "decisions.html#D124-source",
        "excerpt": "yes hard cutover",
        "verbatim": true
      }
    ],
    "statement": "agent-collaboration whoami --json uses Central's enrolled Fleet ID for machineId, with null when unavailable. It reports the local Router installation ID as serviceId and the caller's DM address as the canonical SessionRef { machineId, sessionId } or null. Track A's design owns the address lookup and records any new MCP surface under its own authority.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D124-source",
        "excerpt": "yes hard cutover",
        "verbatim": true
      }
    }
  },
  {
    "id": "D125",
    "kind": "ruling",
    "title": "Owner-approved milestone map diff: assign staging/DEL-08 and staging/DEL-09 to M1 Staging and authorize Track A (messages/DEL-09) in M2",
    "sources": [
      {
        "href": "decisions.html#D125-source",
        "excerpt": "yes i aprpove",
        "verbatim": true,
        "shown": "Yes, I approve."
      }
    ],
    "statement": "Assigns registered core deliverables staging/DEL-08 (one-command self-hosted pair, Switchboard PR #39 merged) and staging/DEL-09 (staging-only Turnstile-off option, Switchboard PR #41 merged) to M1 Staging, closing the 90/90 zero-orphan map-batch gate, and authorizes Track A's caller DM address self-discovery and CLI address ergonomics deliverable (messages/DEL-09) in M2.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D125-source",
        "excerpt": "yes i aprpove",
        "verbatim": true,
        "shown": "Yes, I approve."
      }
    }
  },
  {
    "id": "D126",
    "kind": "ruling",
    "title": "M2b workspace-collaboration/D8, D9, and D10 settled (Option A across all three) for migration 0028",
    "sources": [
      {
        "href": "decisions.html#D126-source",
        "excerpt": "yeah we need to have implclit permsiosn",
        "verbatim": true,
        "shown": "Yeah, we need to have implicit permission."
      }
    ],
    "statement": "Settles workspace-collaboration/D8, D9, and D10 on 2026-12-06 (Review 2302cece) as Option A across all three: (D8) attaching a machine to a workspace requires BOTH org AllowMachine (Org Owner/Org Manager) AND active Workspace Manager, while Org Owner/Org Manager keeps an unjoined emergency withdraw kill-switch; (D9) an unjoined Org Manager edits directory and lifecycle metadata only (name, description, archive/unarchive) plus Ask-to-Join, with zero private content, roster, or bot mutations without joining; (D10) RemoveSession on a live workspace session is allowed only for the session's durable creator (implicit user ownership) or an active joined Workspace Manager (no unjoined admin bypass; legacy Operator rows require an active Workspace Manager).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D126-source",
        "excerpt": "yeah we need to have implclit permsiosn",
        "verbatim": true,
        "shown": "Yeah, we need to have implicit permission."
      }
    }
  },
  {
    "id": "D127",
    "kind": "ruling",
    "title": "Owner-approved post-M2b milestone map cut (M3 storage/search/read -> M4 driving -> M5a/b/c || M5d hardening -> M5e many-to-many + DEL-17 -> M6 -> M7 iPhone) and 8 stub homes",
    "sources": [
      {
        "href": "decisions.html#D127-source",
        "excerpt": "yes i allow it.",
        "verbatim": true,
        "shown": "Yes, I allow it."
      }
    ],
    "statement": "Refines initiative/D109 while preserving initiative/D104 (no-shortcuts live serving gate). Moves SQLite session storage, batched live saves, and search (session-stream/DEL-13) plus daemon-gateway-tui/DEL-03, DEL-04, and DEL-07 into M3 (complete reading side across Claude ACP, Cursor, and Antigravity, reserving wire and log hooks for commands, canonical D124 SessionRef, and multi-app daemon framing), keeping 93/93 currently registered core deliverables mapped once with zero orphans. Defines the full post-M2b milestone ladder with checkable stub outcomes: M4 (TUI Full Driving & TUI Approvals over Central Person WS), M5a (Harness Trait & Controller Core) -> parallel M5b (Claude Native SDK) || M5c (Codex App-Server), parallel M5d (Transport Hardening & Fly Linux VM), M5e (Many-to-Many Topology & Letting Go of Old Sessions DEL-17), M6 (Integration, Legacy Retirement & Mac Packaging), and M7 (iPhone Client over Thin Links). Registers new project stub iphone-client in initiative.ts and assigns concrete single-owner project homes for the eight missing stubs pending Project Lead authoring: sessions/DEL-22 (Person ListSessions), daemon-gateway-tui/DEL-08 (Central daemon introduction), sessions/DEL-23 + mac-cutover/DEL-15 (Central short-lived person session-access ticket & verification), daemon-gateway-tui/DEL-09 (Many-to-Many topology), daemon-gateway-tui/DEL-10 (thin-link phone qualification), iphone-client/DEL-01 (native iPhone client), sessions/DEL-24 (Fly Linux key custody & enrollment), and daemon-gateway-tui/DEL-11 (TUI approvals/questions via Central Person WS).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-06",
      "source": {
        "href": "decisions.html#D127-source",
        "excerpt": "yes i allow it.",
        "verbatim": true,
        "shown": "Yes, I allow it."
      }
    }
  },
  {
    "id": "D128",
    "kind": "ruling",
    "title": "Owner-settled 2026-12-07 parked decisions: unified D119 session_admission + YOLO, consolidated milestones.ts diff with parallel M2c, M4 TUI D22-D25 + clipboard cut, clean-squash design push, Terra tmp/ + 28-worktree cleanup, and intermediate staging Router release",
    "sources": [
      {
        "href": "evidence/2026-12-07-owner-review-c7d70662.md",
        "excerpt": "sending screnshots images and files to agent via send or attachems are important fyi. any clip baord messages copy pasting and normal interacionts are very imporant tto have for tui usability. skills are abisltoeu important to ahve as well",
        "verbatim": true,
        "shown": "Sending screenshots, images, and files to agent via send or attachments are important; clipboard messages, copy-pasting, normal interactions, and skills are essential for TUI usability."
      }
    ],
    "statement": "Records Owner Review c7d70662-5590-4c3b-b2d0-3d721a5eca56 (2026-12-07 08:52 EST; verbatim export archived at evidence/2026-12-07-owner-review-c7d70662.md) of decisions-2026-12-07-parked-owner-decisions.html: (P1 / p1-a) Part 1 builds both session_admission and approval-gated YOLO (session_full_access) on D119 durable_action_approvals in Router + Switchboard UI, retiring unapproved host.sock auto-admit and gating on Mac owner intersecting active D92 workspace member (Part 2 TUI rendering of both cards pencilled into M4); (P2 / p2-a) approves consolidated milestones.ts additions adding parallel M2c (Switchboard Web Performance & Observability: Workers OTel traces PR #67, verify-auth all-pages perf loop, Vite split + Suspense + WS pre-boot), adding M2b -> M3 prerequisite edge, slotting merged messages/DEL-10 in M2, and reserving the 5 post-D127 pending homes (per-session Person approval listing in M3 — originally provisionally numbered approvals/DEL-16 in Review c7d70662 and renumbered to approvals/DEL-17 after M2b Part 1 D119 registered approvals/DEL-16, mac-cutover/DEL-16 in M4, and deferred gw/DEL-12..13 & ss/DEL-18) pending Project/Milestone Lead typed deliverable authoring; (P3 / p3-a) authorizes clean-squashing design/central-and-mac off origin/main (zero op:// refs) and pushing; (P4 / p4-a as amended by Owner comment 4078fe9e) sets M4 TUI daily-use scope to include D22 (new session / Part 2 Person auth), D23 (pickers), D24 (skills & slash commands), and D25 (screenshots, images, file attachments, and clipboard copy/paste & normal TUI usability), deferring D26 (compact) and D27 (full transcript export) with refusal notices; (P5 / p5-a + comment 65581f02) authorizes Terra inventory of tmp/ plus Agent Studio CLI removal of the 28 tracked-clean merge-proven codex-router worktrees; (P6 / p6-a) approves an intermediate a02/a03 staging pass and Router release once PR #532, PR #533, and permissionRejected/work-root diagnostics merge (still gated on passing staging and explicit Owner restart approval before replacing prod Router 0.1.181).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-07",
      "source": {
        "href": "evidence/2026-12-07-owner-review-c7d70662.md",
        "excerpt": "sending screnshots images and files to agent via send or attachems are important fyi. any clip baord messages copy pasting and normal interacionts are very imporant tto have for tui usability. skills are abisltoeu important to ahve as well",
        "verbatim": true,
        "shown": "Sending screenshots, images, and files to agent via send or attachments are important; clipboard messages, copy-pasting, normal interactions, and skills are essential for TUI usability."
      }
    }
  }
] as const;
