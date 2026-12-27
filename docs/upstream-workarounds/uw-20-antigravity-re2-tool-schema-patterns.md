# UW-20 · Antigravity compiles MCP tool schema patterns with RE2

**In place.** On 2026-11-29, `agy` (Antigravity CLI) 1.5.20, driven over ACP by an isolated debug Host with the Router's MCP servers on the stdio bridge, failed every turn once it had loaded them:

```text
⚠ agent executor error: building toolbox: tool "mcp_router-coordination_message_inbox" advertises an invalid parameter schema: "schema://tool-parameters.json#" is not valid against metaschema: … at '/$defs/SessionId/pattern': '^[^\\u0000]+$' is not valid regex: error parsing regexp: invalid escape sequence: `\u`
```

JSON Schema `pattern`s are ECMA-262 regular expressions. Antigravity compiles them with Go's RE2, which has no `\uHHHH` escape and no lookaround. One rejected pattern stops it building any tool, so no turn can run. The Router's schemas use both forms: `\u0000`-style escapes in text types, and a trailing `$(?![\s\S])` end-of-input guard on identifiers.

Our fix keeps the Router's schemas as they are. Antigravity's behavior declares the RE2 dialect, so its stdio bridge command carries `--re2-schema-patterns`, and that bridge rewrites the patterns in each `tools/list` reply before Antigravity sees them:

- `\uHHHH` becomes `\xHH`, or `\x{HHHH}` above `FF`;
- a trailing `$(?![\s\S])` becomes `$`, which already means end of input in both dialects without the `m` flag;
- a pattern that would still need lookaround or a `\u` escape is removed. The Router validates every tool call itself, so this only drops a client-side hint.

Over HTTP, `tools/list` answers the rewritten form when the address has `?schemaPatterns=re2` or the request's `User-Agent` starts with `antigravity-client/`, which Antigravity 1.6.4 sends on every request. So an Antigravity chat its owner opened needs nothing in its settings. The server keeps nothing between requests, so the `clientInfo` of `initialize` can't be used.

Every other agent gets the schemas as served. [HTTP choice](../../crates/collaboration-mcp/src/mcp_server.rs) · [Rewrite](../../crates/collaboration-client/src/re2_schema_patterns.rs) · [Bridge](../../crates/collaboration-client/src/mcp_stdio_bridge.rs) · [Antigravity behavior](../../crates/acp-provider-adapters/src/antigravity_behavior.rs).

To reproduce, compile the original patterns with Go's `regexp`:

```go
regexp.Compile(`^[^\u0000]+$`)                      // invalid escape sequence: `\u`
regexp.Compile(`^[a-z][a-z0-9-]{0,63}$(?![\s\S])`)  // invalid or unsupported Perl syntax: `(?!`
regexp.Compile(`^[^\x00]+$`)                        // ok
```

Or run an isolated `agy acp` session with the Router's MCP servers and a bridge started without `--re2-schema-patterns`: the second turn reports the toolbox error above. `re2_schema_patterns_test.rs` proves each Router pattern's rewrite and, as a property, that original and rewrite match the same text. The Host journey `antigravity_sessions_carry_the_router_mcp_servers_over_the_stdio_bridge` checks that every pattern the live Host lists comes back without `\u` or lookaround.

On Antigravity upgrades, start a bridge without the flag and run one turn with the Router's MCP servers loaded. Remove this workaround (the flag, the address parameter, the `User-Agent` check, the rewrite and `AntigravityAcpBehavior::mcp_tool_schema_patterns`) when Antigravity accepts ECMA-262 patterns, or when the Router's own schemas move to forms both dialects accept, which is an owner decision on a shared contract.
