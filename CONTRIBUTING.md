# Contributing to Switchboard Agent Collaboration

Read [AGENTS.md](AGENTS.md) and [REVIEW.md](REVIEW.md) before editing. Keep
each change focused on the crate or package that owns the behavior. Preserve
public wire formats, MCP tools and CLI contracts unless the change explicitly
calls for a contract update.

## Check your change

Use synthetic identities and temporary directories in tests. Keep tokens,
credentials, private machine names and local paths out of Git and public
reports. Report suspected security issues privately to the maintainers.

Run the checks that [REVIEW.md](REVIEW.md) assigns to the paths you changed.
For Rust, run `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets -- -D warnings` from the repository
root. Run the affected suites with `cargo nextest run -p <package>`.

For verification tooling, run these commands from the repository root.

```sh
pnpm --dir verification install --frozen-lockfile
pnpm --dir verification run check
pnpm --dir verification run lint
pnpm --dir verification run format:check
pnpm --dir verification test
```

In your pull request, explain what changed and why. List the commands you ran,
exit codes, test counts, and anything you could not verify.

## Licensing and pull requests

Workspace crates declare their licenses in `Cargo.toml`. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for upstream attributions
and exceptions, including the MIT-licensed forked crates. Preserve upstream
copyright, license and modification notices. For copied or generated source,
record the source revision and how you copied or generated it.

Read the [Contributor License Agreement](CLA.md) before submitting a pull
request. Keep the Contributor License Agreement section of the
[pull request template](.github/PULL_REQUEST_TEMPLATE.md) intact.
