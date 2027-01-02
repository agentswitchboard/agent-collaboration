#!/usr/bin/env node
import { createHash } from "node:crypto";
import { appendFileSync, readFileSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { z } from "zod";

const installedExecutables = ["codex-router", "agent-collaboration", "agent-sessions"] as const;

const fixtureSchema = z.object({
  root: z.string(),
  log: z.string(),
  version: z.string(),
  sessionsVersion: z.string(),
  extraLibrary: z.string().optional(),
  commit: z.string(),
  asset: z.string(),
});

function main(): number {
  const planPath = z.string().parse(process.env.RELEASE_COMMAND_FIXTURE);
  const fixture = fixtureSchema.parse(JSON.parse(readFileSync(planPath, "utf8")));
  const tool = basename(z.string().parse(process.argv[1]));
  const args = process.argv.slice(2);
  appendFileSync(fixture.log, `${JSON.stringify({ tool, args })}\n`);
  if (tool === "git") {
    if (args[0] === "rev-parse")
      console.log(args[1] === "refs/tags/v0.1.101^{commit}" ? "a".repeat(40) : fixture.commit);
    if (args[0] === "diff" && args.includes("-z")) process.stdout.write("src/fix.rs\0");
    else if (args[0] === "diff") console.log("Formula/codex-router.rb");
  } else if (tool === "gh") {
    const assetName = `codex-router-v${fixture.version}-aarch64-apple-darwin.tar.gz`;
    if (args[0] === "api")
      console.log(
        JSON.stringify({
          assets: [
            {
              name: assetName,
              digest: `sha256:${createHash("sha256").update(fixture.asset).digest("hex")}`,
            },
          ],
        }),
      );
    else {
      const directory = z.string().parse(args[args.indexOf("--dir") + 1]);
      writeFileSync(join(directory, assetName), fixture.asset);
    }
  } else if (tool === "brew") {
    if (args[0] === "--repository") console.log(join(fixture.root, "tap"));
    else if (args[0] !== "style" && args[0] !== "audit")
      throw new Error(`forbidden brew command in local publish: brew ${args.join(" ")}`);
  } else if (tool === "tar") {
    const archiveIndex = args.indexOf("-xzf");
    const directoryIndex = args.indexOf("-C");
    if (archiveIndex === -1 || directoryIndex === -1)
      throw new Error(`unexpected tar invocation: tar ${args.join(" ")}`);
    const archivePath = z.string().parse(args[archiveIndex + 1]);
    statSync(archivePath);
    const stagingDirectory = z.string().parse(args[directoryIndex + 1]);
    const fixtureScript = new URL(import.meta.url).pathname;
    for (const executable of installedExecutables) {
      symlinkSync(fixtureScript, join(stagingDirectory, executable));
    }
  } else if (tool === "otool") {
    if (args[0] !== "-L") throw new Error(`unexpected otool invocation: otool ${args.join(" ")}`);
    const binary = z.string().parse(args[1]);
    const lines = [
      `${binary}:`,
      "\t/System/Library/Frameworks/Security.framework/Versions/A/Security (compatibility version 1.0.0, current version 61901.100.129)",
      "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)",
    ];
    if (fixture.extraLibrary !== undefined) {
      lines.push(`\t${fixture.extraLibrary} (compatibility version 3.0.0, current version 3.0.0)`);
    }
    console.log(lines.join("\n"));
  } else if (tool === "file") console.log("Mach-O 64-bit executable arm64");
  else if (tool === "codesign" && args[0] === "-dv")
    console.error(
      `Identifier=dev.shravansunder.${basename(z.string().parse(args.at(-1)))}\nTeamIdentifier=974QD84WVC`,
    );
  else if (installedExecutables.some((name) => name === tool))
    console.log(`${tool} ${tool === "agent-sessions" ? fixture.sessionsVersion : fixture.version}`);
  else if (tool !== "ruby" && tool !== "codesign")
    throw new Error(`unexpected release fixture command ${tool}`);
  return 0;
}

if (import.meta.main) process.exitCode = main();
