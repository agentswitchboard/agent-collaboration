import assert from "node:assert/strict";

export function runFixture(signedIn: boolean): void {
  assert.deepEqual(process.argv.slice(2), ["login", "--status"]);
  console.log(signedIn ? "Signed in as scripted (Google OAuth)" : "not signed in");
}
