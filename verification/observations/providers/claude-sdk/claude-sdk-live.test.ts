import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { qualifyClaudeSdkPackage } from "../../runtime/runtime-qualification.ts";
import { buildSinglePagePdfBase64, buildSolidRedPngBase64 } from "./bridge-attachments-and-mode.ts";
import { newUuidV7, projectLiveNotificationsToM3Items } from "./bridge-client.ts";
import { renderMarkdownReport } from "./claude-sdk-live.ts";

test("claude-sdk-live.ts --help prints usage without failing", () => {
  const entry = fileURLToPath(new URL("./claude-sdk-live.ts", import.meta.url));
  const result = spawnSync(process.execPath, [entry, "--help"], { encoding: "utf8" });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /claude-sdk-live\.ts/u);
});

test("qualifyClaudeSdkPackage accepts >= 0.3.341 and rejects older versions", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "sdk-qualify-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, "sdk.mjs"), "export const query = () => {};\n");
  writeFileSync(
    join(dir, "package.json"),
    JSON.stringify({ name: "@anthropic-ai/claude-agent-sdk", version: "0.3.341" }),
  );
  const qualified = qualifyClaudeSdkPackage(dir);
  assert.equal(qualified.version, "0.3.341");
  assert.equal(qualified.sha256.length, 64);

  writeFileSync(
    join(dir, "package.json"),
    JSON.stringify({ name: "@anthropic-ai/claude-agent-sdk", version: "0.3.280" }),
  );
  assert.throws(() => qualifyClaudeSdkPackage(dir), /below minimum 0\.3\.341/u);
});

test("projectLiveNotificationsToM3Items emits user, shell tool, assistant message, and usage items", () => {
  const turnId = newUuidV7();
  const items = projectLiveNotificationsToM3Items({
    turnId,
    promptText: "Run echo hi",
    firstSeenAtMs: 1_700_000_000_000,
    notifications: [
      {
        method: "session/assistant",
        params: {
          message: {
            content: [
              {
                type: "tool_use",
                id: "toolu_01",
                name: "Bash",
                input: { command: "echo hi" },
              },
            ],
          },
        },
      },
      {
        method: "session/user",
        params: {
          message: {
            content: [{ type: "tool_result", tool_use_id: "toolu_01", content: "hi\n" }],
          },
        },
      },
      {
        method: "session/assistant",
        params: {
          message: {
            content: [{ type: "text", text: "hi" }],
          },
        },
      },
      {
        method: "session/result",
        params: {
          total_cost_usd: 0.0012,
          usage: { input_tokens: 42 },
        },
      },
    ],
  });
  assert.equal(items.length, 5);
  assert.equal(items[0]?.body.kind, "user");
  assert.equal(items[1]?.body.kind, "assistant");
  if (items[1]?.body.kind === "assistant" && items[1].body.body.kind === "toolCall") {
    assert.equal(items[1].body.body.call.kind, "execute");
    assert.equal(items[1].body.body.call.state.kind, "completed");
  } else {
    assert.fail("expected completed shell toolCall item");
  }
  assert.equal(items[2]?.body.kind, "assistant");
  assert.equal(items[3]?.body.kind, "session");
  assert.equal(items[4]?.body.kind, "session");

  const md = renderMarkdownReport({
    mode: "bridge-live",
    sdkVersion: "0.3.341",
    rows: [{ id: "bridge-initialize", status: "passed", detail: "ok" }],
  });
  assert.match(md, /Switchboard Claude Native SDK Verification Report/u);
});

test("attachment fixture builders emit valid PNG and PDF payloads", () => {
  const png = Buffer.from(buildSolidRedPngBase64(), "base64");
  assert.deepEqual(
    [...png.subarray(0, 8)],
    [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
    "PNG signature required",
  );
  assert.ok(png.includes(Buffer.from("IHDR", "ascii")));
  assert.ok(png.includes(Buffer.from("IDAT", "ascii")));
  assert.ok(png.includes(Buffer.from("IEND", "ascii")));

  const pdf = Buffer.from(buildSinglePagePdfBase64("DEL11-PDF-TOKEN-742"), "base64").toString(
    "utf8",
  );
  assert.ok(pdf.startsWith("%PDF-1.4\n"));
  assert.ok(pdf.includes("DEL11-PDF-TOKEN-742"));
  assert.ok(pdf.includes("%%EOF\n"));
});
