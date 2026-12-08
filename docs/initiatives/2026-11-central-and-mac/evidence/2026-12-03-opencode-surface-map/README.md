# Sources for the OpenCode surface map (3 December 2026)

The page is `projects/2026-11-daemon-gateway-tui/opencode-surface-map.html`. It is generated; edit the verdict files and run the generator, not the page.

| File | What it is | Read from |
|---|---|---|
| `routes-callsites.json` | All 173 OpenCode routes with every caller in the TUI source and what triggers it | OpenCode `521ceac`, by a read-only helper; 8 call sites re-opened by the Lead, all correct |
| `tui-commands.json` | All 444 user actions in the TUI source (66 belong to `opencode mini`) | Same pin, by a read-only helper; 2 anchors re-opened |
| `router-surface-main.md` | Router operations, item types, events, Specta use and per-agent facts | Router `main` `7259892`, by a read-only helper; 6 anchors re-opened |
| `tui-run/trace.jsonl` | Every request the TUI made in one run on the fixture | The Lead's run of the built app and fixture gateway |
| `tui-run/palette.txt`, `slash.txt` | Raw screen captures of the command palette and slash list | Same run: 42 palette entries, 41 slash names |
| `hiding-commands-branding-startup-NOTES.md` | How each unwanted command and OpenCode label can be removed, the likely cause of the startup second, when the composer sends model and agent switches, what a reducer throw does, and what the session list asks for | OpenCode `521ceac`, by a read-only helper; 4 anchors re-opened by the Lead. The override-by-id lever is read from source and not run |
| `screen-experiment/` | A scripted shim driving the real compiled screen through ten scenarios: notes, the scenario files, the experiment code and the key captures and traces | Run by an Opus helper; the Lead opened the captures for a turn with tools at both verbosity settings and the ordinal code |
| `specta-experiment/` | Notes, the patch and the generated TypeScript from adding the Specta export to the item and watch crates in a scratch copy of Router main | Run by an Opus helper; the Lead opened the generated file and recorded results |
| `generator-findings/gen.py` | Generator of the findings page | Written by the Lead |
| `generator/route_verdicts.py`, `event_verdicts.py`, `screen_commands.py` | The proposed verdicts, one row per route, event and on-screen command | Written by the Lead |
| `generator/router_section.html`, `gen.py` | The Router sections and the page generator | Written by the Lead |

`gen.py` reads its inputs from a scratch folder layout (`../map/*.json` beside the generator's folder); adjust the two paths at its top to rerun it here.

An earlier Router report read from the design branch's older code was discarded: it said Antigravity, Specta and the typed item did not exist. They do, on main.
