import { z } from "zod";
import type { CodexPairing } from "../schema-audit/codex-pairing-transcription.ts";
import type { RustBindingItem } from "./codex-rust-binding.ts";

export const selectedServerRequests = [
  "item/commandExecution/requestApproval",
  "item/fileChange/requestApproval",
  "item/permissions/requestApproval",
  "item/tool/requestUserInput",
  "mcpServer/elicitation/request",
];

const header = z.object({
  type: z.literal("object"),
  properties: z.record(z.string().regex(/^_?[a-z][a-zA-Z0-9]*$/), z.unknown()),
  required: z.array(z.string()).default([]),
});
const message = z.object({
  properties: z.object({
    method: z.object({ enum: z.tuple([z.string()]) }),
    params: z.object({ $ref: z.string() }),
  }),
});

// Each callback keeps its original native values for the provider-specific option table.
// Check the common object fields here. The translator validates mode-specific payloads.
export function serverRequests(
  definitions: Readonly<Record<string, unknown>>,
  pairing: CodexPairing,
): RustBindingItem[] {
  const envelopes = z.object({ oneOf: z.array(message) }).parse(definitions.ServerRequest);
  return selectedServerRequests.map((method): RustBindingItem => {
    const matches = pairing.serverRequests.filter((entry) => entry.method === method);
    const [pair] = matches;
    const wire = envelopes.oneOf.filter((entry) => entry.properties.method.enum[0] === method);
    if (
      matches.length !== 1 ||
      pair?.bundle.kind !== "exported" ||
      wire.length !== 1 ||
      wire[0]?.properties.params.$ref !== pair.bundle.paramsDefinition
    )
      throw new Error(`${method}: inconsistent server request pairing`);
    const exports: string[] = [];
    const source = [pair.paramsType, pair.responseType].map((rustType, index): string => {
      const name = z
        .string()
        .regex(/^v2::[A-Z][a-zA-Z0-9]+$/)
        .parse(rustType)
        .slice(4);
      if (
        pair.bundle.kind !== "exported" ||
        (index === 0 ? pair.bundle.paramsDefinition : pair.bundle.responseDefinition) !==
          `#/definitions/${name}`
      )
        throw new Error(`${method}: invalid server request definition`);
      const schema = header.parse(definitions[name]);
      exports.push(name);
      const fields = Object.entries(schema.properties).map(([field, value]): string => {
        const required = schema.required.includes(field);
        const text = z.object({ type: z.literal("string") }).safeParse(value).success;
        const ty = text ? "String" : "super::OpaqueJson";
        const ident = field.replace(/[A-Z]/g, (c) => "_" + c.toLowerCase());
        return `#[serde(rename="${field}"${required ? "" : ', default, skip_serializing_if="Option::is_none"'})] pub ${ident}: ${required ? ty : "Option<" + ty + ">"},`;
      });
      return `#[derive(Clone,Debug,Serialize,Deserialize)]\npub struct ${name}{\n${fields.join("\n")}\n}`;
    });
    const name = exports[0];
    if (!name) throw new Error("missing callback name");
    source.push(`impl ${name} {pub const METHOD:&'static str="${method}";}`);
    return { name, exports, source: source.join("\n"), references: [], needsSerde: true };
  });
}
