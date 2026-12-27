import type { McpEndpoints } from "./types.ts";

export interface ServedToolSchema {
  readonly endpoint: keyof McpEndpoints;
  readonly name: string;
  readonly inputSchema: Record<string, unknown>;
}

export type ServedToolCatalog = ReadonlyMap<string, ServedToolSchema>;

function asObject(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function resolveSchemaNode(
  node: Record<string, unknown>,
  defs: Record<string, unknown>,
): Record<string, unknown> {
  if (typeof node.$ref === "string" && node.$ref.startsWith("#/$defs/")) {
    const key = node.$ref.slice("#/$defs/".length);
    const target = asObject(defs[key]);
    if (target !== undefined) return resolveSchemaNode(target, defs);
  }
  return node;
}

function valueMatchesSchemaType(
  value: unknown,
  rawNode: Record<string, unknown>,
  defs: Record<string, unknown>,
): boolean {
  const node = resolveSchemaNode(rawNode, defs);
  if (Array.isArray(node.anyOf)) {
    return node.anyOf.some((branch) => {
      const branchObj = asObject(branch);
      return branchObj !== undefined && valueMatchesSchemaType(value, branchObj, defs);
    });
  }
  if (Array.isArray(node.oneOf)) {
    return node.oneOf.some((branch) => {
      const branchObj = asObject(branch);
      return branchObj !== undefined && valueMatchesSchemaType(value, branchObj, defs);
    });
  }
  const type = node.type;
  const types = typeof type === "string" ? [type] : Array.isArray(type) ? type : undefined;
  if (types === undefined) return true;
  if (value === null) return types.includes("null");
  if (typeof value === "string") return types.includes("string");
  if (typeof value === "boolean") return types.includes("boolean");
  if (typeof value === "number") {
    return types.includes("number") || (Number.isInteger(value) && types.includes("integer"));
  }
  if (Array.isArray(value)) return types.includes("array");
  if (typeof value === "object") return types.includes("object");
  return false;
}

function validateObjectAgainstSchema(
  toolName: string,
  path: string,
  value: Record<string, unknown>,
  rawSchema: Record<string, unknown>,
  defs: Record<string, unknown>,
): void {
  const schema = resolveSchemaNode(rawSchema, defs);
  const properties = asObject(schema.properties);
  const required = Array.isArray(schema.required)
    ? schema.required.filter((entry): entry is string => typeof entry === "string")
    : [];

  for (const reqKey of required) {
    if (!(reqKey in value)) {
      throw new Error(`driver fault: ${toolName} missing required argument ${path}${reqKey}`);
    }
  }
  if (schema.additionalProperties === false && properties !== undefined) {
    for (const key of Object.keys(value)) {
      if (!(key in properties)) {
        throw new Error(`driver fault: ${toolName} supplied unknown argument ${path}${key}`);
      }
    }
  }
  if (properties === undefined) return;
  for (const [key, propValue] of Object.entries(value)) {
    const propSchema = asObject(properties[key]);
    if (propSchema === undefined) continue;
    if (!valueMatchesSchemaType(propValue, propSchema, defs)) {
      throw new Error(
        `driver fault: ${toolName} argument ${path}${key} does not match served schema type`,
      );
    }
    const nestedObj = asObject(propValue);
    const resolvedProp = resolveSchemaNode(propSchema, defs);
    if (nestedObj !== undefined && asObject(resolvedProp.properties) !== undefined) {
      validateObjectAgainstSchema(toolName, `${path}${key}.`, nestedObj, resolvedProp, defs);
    }
  }
}

export function validateToolArgumentsAgainstCatalog(
  catalog: ServedToolCatalog,
  toolName: string,
  args: Record<string, unknown>,
): void {
  const tool = catalog.get(toolName);
  if (tool === undefined) {
    throw new Error(`driver fault: tool ${toolName} is not advertised by host tools/list`);
  }
  const defs = asObject(tool.inputSchema.$defs) ?? {};
  validateObjectAgainstSchema(toolName, "", args, tool.inputSchema, defs);
}

export async function fetchServedToolCatalog(endpoints: McpEndpoints): Promise<ServedToolCatalog> {
  const catalog = new Map<string, ServedToolSchema>();
  const entries = Object.entries(endpoints) as [keyof McpEndpoints, string][];
  for (const [endpoint, url] of entries) {
    const response = await fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
        "MCP-Protocol-Version": "2025-11-25",
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} }),
    });
    if (response.status !== 200) {
      throw new Error(`driver fault: tools/list on ${endpoint} returned HTTP ${response.status}`);
    }
    const body = (await response.json()) as {
      result?: { tools?: { name?: unknown; inputSchema?: unknown }[] };
    };
    for (const tool of body.result?.tools ?? []) {
      const schema = asObject(tool.inputSchema);
      if (typeof tool.name === "string" && schema !== undefined) {
        catalog.set(tool.name, { endpoint, name: tool.name, inputSchema: schema });
      }
    }
  }
  return catalog;
}
