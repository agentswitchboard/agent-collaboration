# workspace-architecture-check tests

Run the package with its workspace CI features:

```sh
cargo nextest run --locked --profile ci -p workspace-architecture-check
```

`integration/main.rs` gathers 2 former external test roots.
Cases enforce normal/build crate layers, test-support dependency ownership, and
the module-cycle ratchet; the tool-dependent cycle scan retains its existing ignored status. Library unit tests remain colocated with their implementations.

The holder refusal cleanup cases drive the real holder and Central reducers
together to check both arrival orders of an older Raise and its exact Stop.

The Claude account boundary cases keep `claude-account-adapter` off the proxy,
Host, SDK harness, secret store and legacy crypto (on macOS and Linux trees),
scan the Host sources so only the adapter creates Claude configuration
directories (with in-memory mutations as positive controls), require custody in
the shipping CLI tree without test features, and check that no workspace member
unifies a custody test feature on a normal or build edge.

Each aggregate declares shared helper implementations once. Existing fixture
directories remain in place. Only nonempty test categories are declared in
Cargo.toml; CI selects no separate e2e category for this package.

A former binary `<root>` and test `<case>` becomes its category binary and
test `<root>::<case>`. Library test identities do not change. Nextest preserves
one process per case and the existing scheduling and deadline rules.

The Grok and Cursor account cases check normal and build dependencies, custody features on macOS and Linux, and the boundary between Host composition and provider subprocess and profile management.
