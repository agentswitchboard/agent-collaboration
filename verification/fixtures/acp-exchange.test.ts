import assert from "node:assert/strict";
import { closeSync, openSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { createFileFixtureDirectory } from "../test-support/fixture-directory.ts";
import { AcpExchange } from "./acp-exchange.ts";

test("publishing a new ACP receipt preserves the complete receipt already open for reading", (): void => {
  const root = createFileFixtureDirectory("acp-exchange");
  const receipt = join(root, "receipt.json");
  const agent = new AcpExchange();
  try {
    agent.receipt(receipt, { requests: ["initialize"] });
    const firstReceipt = openSync(receipt, "r");
    try {
      agent.receipt(receipt, { requests: ["initialize", "session/load"] });

      assert.equal(readFileSync(firstReceipt, "utf8"), '{"requests": ["initialize"]}');
      assert.equal(readFileSync(receipt, "utf8"), '{"requests": ["initialize", "session/load"]}');
    } finally {
      closeSync(firstReceipt);
    }
  } finally {
    agent.close();
    rmSync(root, { recursive: true, force: true });
  }
});
