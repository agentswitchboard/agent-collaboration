import assert from "node:assert/strict";
import { test } from "node:test";
import { findAgentSkillsDrift } from "./check-agent-skills-drift.ts";

const publishedSkill = "agent-skills/agent-collaboration/SKILL.md";
const publishedGuide = "docs/agent-guidance/agent-collaboration.md";
const verificationSkill = ".agents/skills/verify-codex-router/references/session-admission.md";
const refusalSource =
  "crates/switchboard-coordination-ports/src/message_tools/message_tool_text.rs";
const integrationFixture = "crates/agent-collaboration/tests/integration/skill_cli_contract.rs";

const forbiddenExamples = [
  ["dead approval origin", "https://app.getagentswitchboard.com/approvals/id", "enrolled Sign-in"],
  ["retired board command", "agent-collaboration board list", "current Central board"],
  ["stale version", "Use v0.1.181.", "stale v0.1.181"],
  ["bare pre-admission prohibition", "Never run codex-router session admit.", "request admission"],
  [
    "quoted pre-admission prohibition",
    "never run `codex-router session admit`",
    "request admission",
  ],
  [
    "stale explicit session hint",
    "Run `codex-router session admit --workspace <workspace-id> --session <session-id>`.",
    "default-workspace admission",
  ],
  ["deleted reference", "[details](references/message-board.md)", "deleted message-board"],
  [
    "person-sign-in command offered for chat admission",
    "Run `codex-router central workspaces` before admitting this chat.",
    "session default-workspace show",
  ],
] as const;

for (const [name, example, message] of forbiddenExamples) {
  test(`reports ${name} at its physical source line`, () => {
    const findings = findAgentSkillsDrift(publishedSkill, `# Guide\r\n\r\n${example}\r\n`);
    assert.deepEqual(
      findings.map((finding) => finding.line),
      [3],
    );
    assert.ok(findings[0]?.message.includes(message));
  });
}

test("published guidance permits board search and rejects retired board forms", () => {
  assert.deepEqual(
    findAgentSkillsDrift(publishedGuide, "Run `agent-collaboration board search`."),
    [],
  );
  assert.equal(findAgentSkillsDrift(publishedGuide, "agent-collaboration board list").length, 1);
  assert.equal(findAgentSkillsDrift(publishedGuide, "agent-collaboration board").length, 1);
});

test("the board command declaration is exempt from the retired board rule", () => {
  const boardCommands = "crates/agent-collaboration/src/board/board_commands.rs";
  assert.deepEqual(findAgentSkillsDrift(boardCommands, 'name = "agent-collaboration board"'), []);
  assert.deepEqual(findAgentSkillsDrift(boardCommands, "agent-collaboration board search"), []);
  assert.deepEqual(findAgentSkillsDrift(boardCommands, "agent-collaboration board list"), []);
});

test("current admission guidance passes, including a scoped explicit prohibition", () => {
  const guidance = [
    "Ask the owner to approve https://sign-in.example/approvals/id.",
    "Run `codex-router session admit --wait --json` in the directly opened chat.",
    "Run `codex-router session default-workspace show --json` if workspace selection is ambiguous.",
    "Never run `codex-router central workspaces` or `codex-router central login` for chat admission.",
    "Use `agent-collaboration thread list` to find a current Central board thread.",
    "The retired `board` command was superseded by the Central board groups.",
    "Use [the workspace guide](references/workspace.md) with Router v0.1.239.",
  ].join("\n");
  assert.deepEqual(findAgentSkillsDrift(publishedSkill, guidance), []);
  assert.deepEqual(
    findAgentSkillsDrift(
      publishedSkill,
      "Never run `codex-router central workspaces`. Do run `codex-router central workspaces`.",
    ).map((finding) => finding.line),
    [1],
  );
});

test("rule scope preserves historical notes, synthetic tests, and CLI usage", () => {
  assert.deepEqual(
    findAgentSkillsDrift(
      "crates/codex-router-host/src/provider_work_roots_shell_reading_test.rs",
      "//! v0.1.181",
    ),
    [],
  );
  assert.deepEqual(
    findAgentSkillsDrift(integrationFixture, '"agent-collaboration board --help"'),
    [],
  );
  assert.deepEqual(
    findAgentSkillsDrift(
      "crates/codex-router-cli/src/cli_context.rs",
      "codex-router central workspaces",
    ),
    [],
  );
  assert.deepEqual(
    findAgentSkillsDrift("crates/unrelated/src/lib.rs", "codex-router central workspaces"),
    [],
  );
  assert.deepEqual(
    findAgentSkillsDrift(
      "verification/tooling/check-agent-skills-drift.test.ts",
      "app.getagentswitchboard.com",
    ),
    [],
  );
  assert.equal(
    findAgentSkillsDrift(refusalSource, '"run codex-router central workspaces"').length,
    1,
  );
  assert.equal(findAgentSkillsDrift(refusalSource, '"agent-collaboration board"').length, 1);
  assert.equal(findAgentSkillsDrift(integrationFixture, '"app.getagentswitchboard.com"').length, 1);
  assert.equal(findAgentSkillsDrift(verificationSkill, "v0.1.181").length, 1);
});

test("checks top-level subcommands in shell fences and inline Markdown with precise locations", () => {
  const guidance = [
    "Bare prose about codex-router imaginary is outside command examples.",
    "Run `agent-collaboration send-message --json`.",
    "``codex-router launch``",
    "```bash",
    "codex-router session admit --json && agent-collaboration dm --json",
    "# agent-collaboration ignored-comment",
    'printf "%s" "codex-router ignored-string"',
    "```",
    "~~~sh",
    "codex-router \\",
    "  invented-command --json",
    "~~~",
    "```text",
    "`codex-router ignored-fence`",
    "```",
    "Run `agent-collaboration whoami && codex-router invented-inline`.",
    "Or `",
    "codex-router on-next-line`.",
  ].join("\n");
  assert.deepEqual(findAgentSkillsDrift(publishedGuide, guidance), [
    { line: 2, message: "unknown top-level CLI subcommand `agent-collaboration send-message`" },
    { line: 3, message: "unknown top-level CLI subcommand `codex-router launch`" },
    { line: 5, message: "unknown top-level CLI subcommand `agent-collaboration dm`" },
    { line: 10, message: "unknown top-level CLI subcommand `codex-router invented-command`" },
    { line: 16, message: "unknown top-level CLI subcommand `codex-router invented-inline`" },
    { line: 18, message: "unknown top-level CLI subcommand `codex-router on-next-line`" },
  ]);
});

test("recognizes both command tables and skips explicit placeholders, flags, and repo skill syntax", () => {
  const guidance = [
    "`codex-router session default-workspace show --json`",
    "`agent-collaboration helpfully-named-command`",
    "`agent-collaboration <group> <subcommand> --help`",
    "`codex-router <subcommand>`",
    "`agent-collaboration --help`",
    "```sh",
    "codex-router enrollment status",
    "agent-collaboration thread list",
    "```",
  ].join("\n");
  assert.deepEqual(findAgentSkillsDrift(publishedSkill, guidance), [
    {
      line: 2,
      message: "unknown top-level CLI subcommand `agent-collaboration helpfully-named-command`",
    },
  ]);
  assert.deepEqual(findAgentSkillsDrift(verificationSkill, guidance), []);
});
