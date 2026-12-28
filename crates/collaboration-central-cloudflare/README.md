# Central Worker shell

Run these commands from the repository root. The Worker is a root Cargo
workspace member. It uses workers-rs and worker-build 0.8.7; local runtime
proof uses Miniflare 5.20261012.0-beta and workerd 1.20261012.1.

Use the Node and pnpm versions pinned in `verification/package.json`. Install
tooling dependencies with `pnpm --dir verification install --frozen-lockfile` before
running the bundle checks below.

Install Binaryen version_123 for Linux x86_64 or macOS arm64. Run in a shell with error checking enabled.

```sh
set -e
platform=x86_64-linux
digest=e959f2170af4c20c552e9de3a0253704d6a9d2766e8fdb88e4d6ac4bae9388fe
if [ "$(uname -sm)" = "Darwin arm64" ]; then
  platform=arm64-macos
  digest=74428be348c1a09863e7b642a1fa948cabf8ec9561052233d8288e941951725b
fi
tools="$PWD/tmp/central-worker-tools"
mkdir -p "$tools"
archive="$tools/binaryen.tar.gz"
curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/version_123/binaryen-version_123-$platform.tar.gz" -o "$archive"
echo "$digest  $archive" | shasum -a 256 -c -
tar -xzf "$archive" -C "$tools" --strip-components=1
export PATH="$tools/bin:$PATH"
wasm-opt --version | grep -E '^wasm-opt version 123( |$)'
```

Check each deployment bundle before stripping symbols and again after optimization.
The first scan sees the Wasm name section. The second checks the shipped bytes.

```sh
worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt -- --locked --no-default-features
node verification/tooling/check-central-worker-bundle.ts production --bundle-directory crates/collaboration-central-cloudflare/build --role central
wasm-opt -Oz --strip-debug --strip-producers --enable-exception-handling -o crates/collaboration-central-cloudflare/build/index_bg.wasm crates/collaboration-central-cloudflare/build/index_bg.wasm
node verification/tooling/check-central-worker-bundle.ts production --bundle-directory crates/collaboration-central-cloudflare/build --role central
```

The root `worker-release` profile preserves the former standalone Worker's
`lto = true`, `opt-level = "s"` and `codegen-units = 1`. Native release builds
continue to use Cargo's separate `release` profile.

The checked bundle is `build/index.js` plus `build/index_bg.wasm`. These
commands do not deploy it. The existing deployment flow uploads that prebuilt
artifact: `wrangler.config.ts` retains `noBundle`, and the public cf-format
`cloudflare.config.ts` disables workers.dev and preview URLs. Account, routing
and real sign-in values belong to the private ops configuration. The public
template contains placeholders and binds `CENTRAL` to each organization's central
and `WORKSPACE_STORE` to one store per workspace named by its workspace id. A
workspace store holds tables and runs the statement batches central sends it; it
has no rules of its own. Deploying the new `WORKSPACE_STORE` class needs a
deployment-side Durable Object migration entry; that belongs to the deployment
deliverable (E), and nothing in this repository deploys it yet. The template no
longer exports the old `ProjectCopyObject` and `FleetObject` classes: deploying
it drops those objects and their stored data, a separate one-way deploy step.
The public binding-presence check runs from the root with
`node --test crates/collaboration-central-cloudflare/tests/public-template.test.mjs`.

Both `cloudflare.config.ts` and `cloudflare-link.config.ts` enable persisted
Workers Logs at `headSamplingRate: 1`. With `invocationLogs: false`, Workers Logs
retains console messages and errors without automatically recording HTTP request
headers. Cloudflare's invocation log redaction leaves `Sec-WebSocket-Protocol`
visible, and that header can carry a person-link bearer token.
`redactQueryString: true` covers only query strings. Keep headers and private
text out of log messages, private text out of URL paths, and account IDs,
domains and secrets out of the templates. Both templates omit traces to limit cost.

The Worker adapts the shared asynchronous core to Durable Object storage and
transport. The public Worker routes WebSocket upgrades and hosts CentralObject, WorkspaceStoreObject and KekLedgerObject. Only test-support builds expose storage and workspace case routes.

## Private organization sign-in link

The `link` feature builds a separate Worker for the five private sign-in routes and
the organization roster and the private MCP portal route (`POST /internal/mcp-portal`, which the Dispatch & Vault
Worker reaches through its `CENTRAL_MCP` binding). It marks each forwarded request
with its own `x-central-entry` (`private-signin` or `private-mcp-portal`), and the
object refuses a portal call without `private-mcp-portal` with an empty 403.
Its `CENTRAL` binding addresses the public Worker's `CentralObject` namespace;
it owns no separate Durable Object namespace. The deployment template is
`cloudflare-link.config.ts`, with public URLs and preview URLs disabled.

Build and inspect its production artifacts from the repository root:

```sh
worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt --out-dir build-link -- --locked --no-default-features --features link
node verification/tooling/check-central-worker-bundle.ts production --bundle-directory crates/collaboration-central-cloudflare/build-link --role link
wasm-opt -Oz --strip-debug --strip-producers --enable-exception-handling -o crates/collaboration-central-cloudflare/build-link/index_bg.wasm crates/collaboration-central-cloudflare/build-link/index_bg.wasm
node verification/tooling/check-central-worker-bundle.ts production --bundle-directory crates/collaboration-central-cloudflare/build-link --role link
```

Trust settings belong to the public Worker and its central object: `CENTRAL_SIGN_IN_ISSUER`,
`CENTRAL_SIGN_IN_AUDIENCE`, `CENTRAL_ADMIN_AUDIENCE`, `CENTRAL_MACHINE_AUDIENCE`,
`CENTRAL_WEB_LINK_AUDIENCE` and `CENTRAL_CLI_LINK_AUDIENCE` for the person bearers of
`/ws/web` and `/ws/cli`, `CENTRAL_ALLOWED_WEB_ORIGIN` (1 to 4 unique comma-separated
canonical origins, without whitespace, such as `https://auth.example.invalid,https://app.example.invalid`;
`/ws/web` admits exactly one listed `Origin`, with no fallback to `CENTRAL_PUBLIC_ORIGIN`),
`CENTRAL_PUBLIC_ORIGIN`, and `CENTRAL_SIGN_IN_SERVICE_ID` for
person admin calls. Once any is set all are required; the five audiences must be
pairwise distinct. The retired `CENTRAL_PERSON_LINK_AUDIENCE` is refused as invalid
configuration, so every link answers 503. Empty entries, wildcards, paths, trailing
slashes, duplicates and more than four origins also fail closed with 503 before any
Durable Object call. This list never changes `CENTRAL_SIGN_IN_ISSUER` or its JWKS source.

The public Worker is the front door of `GET /v1/organizations/{organization}/ws/web`,
`/ws/cli` and `/link` (`/person-link` is gone and answers 404). Before it addresses any
Durable Object it refuses, with an empty body: a query string (400); a non-upgrade
(405, or 426 on `/link`); missing or unusable trust (503); a wrong `Origin` (403: `/ws/web`
requires exactly one listed web origin, `/ws/cli` and `/link` refuse any); and a bearer
that is absent, carried the wrong way (`Sec-WebSocket-Protocol: switchboard.v1,
bearer.<jwt>` on the person routes, `Authorization: Bearer` on `/link`), forged, expired,
for another audience or for another organization (401). It verifies against an
isolate-wide issuer key cache. A passing request is rebuilt from an allowlist of headers
with `x-central-entry: public-ws`; the private sign-in entry marks its requests
`x-central-entry: private-signin`, and the central object refuses a route whose entry is
wrong. The object repeats every check, records the bearer's `jti` as used, and answers
`101` naming only `switchboard.v1`.
The storage Worker requires the `SIGN_IN_KEYS` service binding to Sign-in's
`SignInJwks` entrypoint. Deploy that entrypoint before switching Central.
The runtime verifies organization stamps and person proofs with its injected clock,
then applies static guarded batches under the organization turn. The active routes
cover provisioning, statement digest, revision delivery, change records and unknown
workspace lookup. Workspace creation, existing-workspace view mapping and machine
login decisions await their separate approved contracts.
