import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { execFileSync } from "node:child_process";

const dir = process.argv[2];
if (!dir) throw new Error("Pass the output directory.");
const md = readFileSync(resolve(dir, "what-crosses-the-cut-in-bodies.md"), "utf8");
const counts = JSON.parse(readFileSync(resolve(dir, "measurement-counts.json"), "utf8"));
const section = (heading: string) => {
  const content = md.split("\n## " + heading + "\n")[1]?.split("\n## ")[0];
  if (!content) throw new Error("Missing section: " + heading);
  return content;
};
const rows = (content: string) => content.split("\n").filter(line => line.startsWith("| \x60"));
const out = rows(section("1. Out of the controller"));
const incoming = rows(section("2. Into the controller"));
const host = rows(section("3. What Host product calls"));
const mixed = rows(section("4. Mixed files by item"));
function check(observed: number, expected: number, label: string) {
  if (observed !== expected) throw new Error(label+": "+observed+" != "+expected);
}
check(rows(section("File classes")).length,280,"classed files");
check(out.length,counts.out,"outbound");
check(incoming.length,counts.incoming,"inbound");
check(host.length,counts.hostProduct,"Host product");
check(mixed.length,counts.mixed,"Mixed");
check(mixed.filter(line=>line.endsWith("| Would move |")).length,counts.wouldMove,"would move");
check(mixed.filter(line=>line.endsWith("| File/item coverage unavailable |")).length,counts.mixedUnindexed,"missing item evidence");
check(mixed.length-counts.wouldMove-counts.mixedUnindexed,counts.held,"holding reference");
check(out.filter(line=>line.endsWith("| absent | yes |")).length,counts.outBodyAbsent,"new outbound body refs");
check(incoming.filter(line=>line.endsWith("| absent | yes |")).length,counts.inBodyAbsent,"new inbound body refs");
const status = execFileSync("git", ["--no-optional-locks","status","--porcelain=v1","--untracked-files=all"], {encoding:"utf8"});
if (status.trim()) throw new Error("Worktree has an unexpected tracked or unignored change.");
console.log(JSON.stringify({status:"clean",sourceClasses:280,...counts},null,2));
