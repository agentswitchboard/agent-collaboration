# Sign-in private JWKS entry proof

Base `4b772cff3a7ab969aceebfb41483899593e41eb9`. Node 24.7.0 and pnpm 10.33.0. The authorized slice is the sign-in Cloudflare entry, its product test and a draft pull request. The self-hosted Node listener is deferred by the Lead. The repository-scoped Router lookup returned zero threads, and the commission supplied no work-trail coordinates. This ignored file holds the requested handback evidence.

Commit `c193657e7ae65b23b365f61c1950e4afe40696f1`, tree `9e89de35829fa1524f77272cb5b00919e3d83217`. The staged and committed diff both contained exactly the six files below.

## Changes

| File | Lines added | Lines removed |
| --- | ---: | ---: |
| `packages/sign-in-core/src/better-auth/index.ts` | 1 | 0 |
| `packages/sign-in-core/src/better-auth/sign-in-jwks-response.ts` | 13 | 0 |
| `packages/sign-in-host-cloudflare/src/index.ts` | 15 | 2 |
| `packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts` | 95 | 0 |
| `packages/sign-in-test-support/src/test-fixtures/auth-proof-entrypoint.ts` | 1 | 0 |
| `packages/sign-in-test-support/src/test-fixtures/local-auth-harness.ts` | 2 | 0 |
| Total | 127 | 2 |

`SignInJwks` is the named export. Its route and method checks run before provider composition. It invokes only the installed provider's JWKS endpoint in response form, preserving the provider's body and cache header. The workerd test calls the production export through another Worker's service binding and verifies an organization stamp signed during the real sign-in provisioning route. The test also covers discovery, session and method refusals.

## Commands and results

| Command | Result | Exit |
| --- | --- | ---: |
| `pnpm install --frozen-lockfile` | 19 workspace projects, 738 packages. Initial bin-link warnings referred to build outputs that did not yet exist. | 0 |
| `pnpm build` | 18 workspace packages selected and built. | 0 |
| `pnpm exec oxfmt --check <six changed TypeScript files>` | Initial pre-format probe found one file to format. | 1 |
| `pnpm exec oxfmt packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts` | Formatted one file. | 0 |
| `pnpm exec vitest run --config vitest.config.ts --project e2e-host packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts` | Initial discovery control failed, 0 passed and 1 failed. The provider configuration omits the OIDC scope, so issuer-root OIDC discovery yielded 404. The test now uses the enabled OAuth authorization-server discovery route. | 1 |
| `pnpm exec vitest run --config vitest.config.ts --project e2e-host packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts --silent=passed-only` | Correct implementation before mutations, 1 passed and 0 failed. | 0 |
| `pnpm check` | 11 gates passed and 1 failed. The typechecker required `override` on the Worker `fetch` method. Wrangler also reported that its default log directory was outside the workspace's write grant. | 1 |
| `pnpm test:unit` | 324 files and 3,288 tests passed, 0 failed or skipped. | 0 |
| `pnpm test:integration` | 70 files and 333 tests passed, 0 failed or skipped. | 0 |
| `WRANGLER_LOG_PATH=<run-owned writable directory> pnpm check` | After adding `override`, all 12 gates passed. These include build, lint, type-aware lint, format and typecheck. This command uses a per-run log directory with no repository configuration change. | 0 |
| `pnpm exec vitest run --config vitest.config.ts --project e2e-host packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts packages/sign-in-test-support/src/organization-statement.host.e2e.test.ts packages/sign-in-test-support/src/agent-issuer.host.e2e.test.ts --testNamePattern 'serves only the issuer public keys\|organization stamp: the real native key\|bootstrap: refuses' --silent=passed-only` | 3 files, 4 selected tests passed, 0 failed and 16 unselected by name. | 0 |
| Same three-file Vitest command with `--silent` | Repeated on the final source after adding `override`. 3 files, 4 selected tests passed, 0 failed and 16 unselected by name. | 0 |
| `pnpm python:test:host` | Initial unprepared Python environment collected 0 tests and reported 22 import errors. | 2 |
| `uv sync --all-packages --frozen` | Applied the repository's CI Python workspace setup. Installed 32 packages. | 0 |
| `pnpm python:test:host` | 407 passed, 0 failed or skipped after setup. | 0 |
| `git diff --check` | No whitespace errors after restoration. | 0 |
| `git diff --cached --check` and `git diff HEAD^ HEAD --check` | No whitespace errors in staged or committed changes. | 0 each |
| `git commit -m 'feat(sign-in): expose JWKS through a private Worker entry'` | The configured signer failed twice before creating a commit. | 128 each |
| `git commit --no-gpg-sign -m 'feat(sign-in): expose JWKS through a private Worker entry'` | Sandboxed attempt could not create the linked worktree index lock. The exact approved retry recorded one unsigned commit using the repository's fallback. | 128, then 0 |
| `git push --set-upstream origin feat/keys-only-private-entry` | Created the remote branch and configured tracking. Local head and the upstream tracking ref matched. | 0 |
| `gh pr create --base main --head feat/keys-only-private-entry --draft --title 'Serve sign-in JWKS through a private Worker entry' --body-file tmp/2026-11-24-keys-entry-pr-body.md` | Opened draft PR #27. | 0 |
| `gh pr view 27` with explicit JSON fields | Verified open draft status, main base, exact commit and submitted text followed by an automatic GitHub App footer. Validation and Host E2E were in progress. The separate Proof check was skipped. | 0 |

## Wrong-build controls

All variants used the same focused host command above and the same assertion thresholds. For the two production variants and final restore, `pnpm --filter @agent-collaboration/sign-in-host-cloudflare build` each completed successfully with exit 0 before the test. The default-binding variant changed only the test caller's binding selection, so it used the existing correct Worker build.

| Variant | Test observation | Tests | Exit |
| --- | --- | --- | ---: |
| Targeted the default export by removing the caller's named export selector | Private GET OAuth discovery returned 200, expected 404, at `sign-in-jwks-entry.host.e2e.test.ts:85`. | 0 passed, 1 failed | 1 |
| Kept the named binding and delegated all requests from it to the default public router | Private GET OAuth discovery returned 200, expected 404, at `sign-in-jwks-entry.host.e2e.test.ts:85`. | 0 passed, 1 failed | 1 |
| Kept the path gate and removed the method gate in the named entry | Private POST to the keys path returned 200, expected 405, at `sign-in-jwks-entry.host.e2e.test.ts:89`. | 0 passed, 1 failed | 1 |
| Restored both test and production source byte for byte, then rebuilt | Correct binding and dispatch passed the unchanged host test. | 1 passed, 0 failed | 0 |

The later type-only `override` correction emitted exactly the same Worker JavaScript as the restored build. SHA-256 of `packages/sign-in-host-cloudflare/dist/index.js` was `a2df6a785626a35bc51786f8173e36915bd4204112925f510371e464b8d66836` before and after. The final host run exercised the rebuilt Worker after the correction.

## Verification limits

The real Central storage Worker to hosted sign-in service binding awaits staging. The controlled Central peer in the host test only records the emitted stamp. The self-hosted Node listener is outside this change. The pair is not stood up, and its cutover waits until both socket ends are built and exercised together.

Local workerd proof covered the four selected cases. The full host suite and CI completion were outside the observed local run. Draft PR #27 remains open. No deployment occurred.

## Review correction

Reviewed head `c193657e7ae65b23b365f61c1950e4afe40696f1`. Its binding test omitted Machine Login and issued an owner token before the first private GET, so it exercised a warm key set and could never reach the Router OAuth initializer. On a configured deployment the full provider ran that initializer even when the keys were present.

The private response now constructs a Better Auth instance with the native JWT plugin alone. It uses the same database adapter, issuer, secret, ID source, JWT options and native `getJwks` endpoint. The public handler keeps its full provider. The updated parity case starts with zero signing keys, calls the private binding first, then verifies that the persisted key is published by the public route and verifies a real organization stamp.

The new warm-store binding case uses Machine Login and first fills the key store through public JWKS. A D1 `BEFORE INSERT` trigger records attempts on the OAuth client table, including inserts with `ON CONFLICT DO NOTHING`. The trigger is installed after setup. The read must return the same key set and leave the attempt table empty.

| Command / target | Observed result | Exit |
| --- | --- | ---: |
| `pnpm test:e2e:host packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts --testNamePattern 'without attempting an OAuth client insert' --silent` on the original production composition with the new test | One failed, one unselected. Status and key parity passed, then the recorder contained `[{ attempt: 1 }]` where the test expected `[]`. The original assertion was at line 74. | 1 |
| `pnpm test:e2e:host packages/sign-in-test-support/src/sign-in-jwks-entry.host.e2e.test.ts packages/sign-in-test-support/src/machine-factor-continuation.host.e2e.test.ts --silent` on the correction | Two files, three passed, zero failed or skipped. This includes the warm insert recorder, cold first-key creation and public Machine Login continuation. | 0 |
| `pnpm test:unit` | 324 files, 3,288 passed, zero failed or skipped. | 0 |
| `pnpm test:integration` | 70 files, 333 passed, zero failed or skipped. | 0 |
| `pnpm python:test:host` | 407 passed, zero failed or skipped. | 0 |
| `WRANGLER_LOG_PATH=<run-owned writable directory> pnpm check` | 12 gates passed, zero failed. This includes build, format, lint, typed lint and typecheck. | 0 |
| `git diff --check`, `git diff --cached --check`, and `git diff HEAD^ HEAD --check` | No whitespace errors. | 0 each |
| `git add` for the two correction files | The sandbox blocked the linked worktree index lock. The approved exact retry staged both files. | 128, then 0 |
| `git commit --no-gpg-sign` and `git push origin feat/keys-only-private-entry` | One new commit using the established unsigned fallback. Fast-forward push. | 0 each |
| `gh pr edit 27 --body-file tmp/2026-11-24-keys-entry-pr-body.md` and subsequent `gh pr view 27` | Verified the updated bootstrap sentence, intact CLA and open draft at the exact correction head. Validation and Host E2E were in progress. The separate Proof check was skipped. | 0 each |

Correction commit `26cfce16614757a8867c2c18e491b374ecaaa08f`. Its parent is the reviewed head. The worktree was clean and the tracked branch matched. The correction adds 19 and removes 8 lines in the core response adapter, and adds 46 and removes 5 lines in the host test. Staging and self-hosted cutover remain deferred as described above.
