import { isAbsolute } from "node:path";
import * as z from "zod/mini";
import type { SessionCreationPreparationResult } from "./model-metadata.ts";

const recordSchema = z.record(z.string(), z.unknown());
const environmentValueSchema = z.optional(z.string());
const environmentSchema = z.record(z.string(), environmentValueSchema);
const hostRouteSchema = z.object({
  kind: z.literal("proxy"),
  baseUrl: z.url().check(
    z.refine((value) => {
      try {
        return ["http:", "https:"].includes(new URL(value).protocol);
      } catch {
        return false;
      }
    }),
  ),
  localToken: z.string().check(z.minLength(1)),
});
const directRouteSchema = z.object({
  kind: z.literal("direct"),
  configDir: z.string().check(z.minLength(1), z.refine(isAbsolute)),
});
export type HostClaudeRoute = Readonly<
  z.infer<typeof hostRouteSchema> | z.infer<typeof directRouteSchema>
>;

export function captureHostRoute(environment: NodeJS.ProcessEnv): HostClaudeRoute {
  const baseUrl = environment.ANTHROPIC_BASE_URL;
  const localToken = environment.ANTHROPIC_AUTH_TOKEN;
  const parsed =
    baseUrl !== undefined || localToken !== undefined
      ? hostRouteSchema.safeParse({ kind: "proxy", baseUrl, localToken })
      : directRouteSchema.safeParse({ kind: "direct", configDir: environment.CLAUDE_CONFIG_DIR });
  if (!parsed.success) throw new Error("Qualified Claude Host route is unavailable");
  return Object.freeze(parsed.data);
}

const disabledRoutes = {
  ANTHROPIC_BASE_URL: "",
  ANTHROPIC_AUTH_TOKEN: "",
  ANTHROPIC_CUSTOM_HEADERS: "",
  CLAUDE_CODE_USE_BEDROCK: "0",
  CLAUDE_CODE_USE_VERTEX: "0",
  ANTHROPIC_BEDROCK_BASE_URL: "",
  ANTHROPIC_VERTEX_BASE_URL: "",
  ANTHROPIC_VERTEX_PROJECT_ID: "",
};

// Policy is resolved after the adapter has chosen the profile. In direct mode
// it must not redirect the child or replace its native credential.
export function applyClaudePolicy(
  environment: NodeJS.ProcessEnv,
  route: HostClaudeRoute,
  policy: Readonly<Record<string, string>>,
): void {
  for (const [key, value] of Object.entries(policy)) {
    if (
      route.kind === "direct" &&
      (Object.hasOwn(disabledRoutes, key) ||
        key === "AWS_REGION" ||
        key === "CLOUD_ML_REGION" ||
        key === "CLAUDE_CONFIG_DIR" ||
        key === "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST" ||
        key === "CLAUDE_CODE_OAUTH_TOKEN" ||
        key === "ANTHROPIC_API_KEY")
    )
      continue;
    environment[key] = value;
  }
}

function publicRecord(value: unknown): Record<string, unknown> | undefined {
  const parsed = recordSchema.safeParse(value);
  return parsed.success ? parsed.data : undefined;
}

const workRootLayerSchema = z.object({
  permissions: z.object({ additionalDirectories: z.array(z.string()) }),
});
type WorkRootLayer = z.infer<typeof workRootLayerSchema>;

function workRootLayer(metadata: Record<string, unknown>): WorkRootLayer | undefined | "malformed" {
  const router =
    metadata.codexRouter === undefined ? undefined : publicRecord(metadata.codexRouter);
  if (metadata.codexRouter !== undefined && router === undefined) return "malformed";
  if (router?.startMode !== undefined && router.startMode !== "auto") return "malformed";
  if (router?.workRootSettings === undefined) return undefined;
  const parsed = workRootLayerSchema.safeParse(router.workRootSettings);
  return parsed.success ? parsed.data : "malformed";
}

function withWorkRootLayer(
  settings: Record<string, unknown>,
  layer: WorkRootLayer | undefined,
): Record<string, unknown> | undefined {
  if (layer === undefined) return settings;
  const permissions = settings.permissions === undefined ? {} : publicRecord(settings.permissions);
  if (permissions === undefined) return undefined;
  const directories = permissions.additionalDirectories ?? [];
  if (!Array.isArray(directories)) return undefined;
  return {
    ...settings,
    permissions: {
      ...permissions,
      additionalDirectories: [...directories, ...layer.permissions.additionalDirectories],
    },
  };
}

// The servers of the person's settings that this session has under another name. Claude
// does not connect to a denied server.
function deniedServers(metadata: Record<string, unknown>): string[] | "malformed" {
  const router =
    metadata.codexRouter === undefined ? undefined : publicRecord(metadata.codexRouter);
  if (router?.deniedServers === undefined) return [];
  const parsed = z.array(z.string()).safeParse(router.deniedServers);
  return parsed.success ? parsed.data : "malformed";
}

function withoutServers(
  settings: Record<string, unknown>,
  names: readonly string[],
): Record<string, unknown> | undefined {
  if (names.length === 0) return settings;
  const denied = settings.deniedMcpServers ?? [];
  if (!Array.isArray(denied)) return undefined;
  return {
    ...settings,
    deniedMcpServers: [...denied, ...names.map((serverName) => ({ serverName }))],
  };
}

function publicEnvironment(value: unknown): Record<string, string | undefined> | undefined {
  if (value === undefined) return {};
  const parsed = environmentSchema.safeParse(value);
  return parsed.success ? parsed.data : undefined;
}

// These options can move private settings or MCP headers from stdin to argv.
function overridesPrivateDelivery(options: Record<string, unknown>): boolean {
  if ("settingsDelivery" in options || "mcpServersDelivery" in options) return true;
  const extraArgs = options.extraArgs === undefined ? {} : publicRecord(options.extraArgs);
  if (
    extraArgs === undefined ||
    Object.keys(extraArgs).some((key) => /^-*(settings|sdk-url|mcp-config)(=|$)/.test(key))
  )
    return true;
  if (options.executableArgs === undefined) return false;
  const args = z.array(z.string()).safeParse(options.executableArgs);
  return (
    !args.success || args.data.some((arg) => /^--(settings|sdk-url|mcp-config)(=|$)/.test(arg))
  );
}

interface RoutePreparationInputs {
  readonly params: unknown;
  readonly route: HostClaudeRoute;
  readonly modelConfig: string | undefined;
  readonly writeSettings: (contents: string) => string;
}

export function prepareClaudeRoute({
  params,
  route,
  modelConfig,
  writeSettings,
}: RoutePreparationInputs): SessionCreationPreparationResult {
  const request = publicRecord(params);
  const metadata = request?._meta == null ? {} : publicRecord(request._meta);
  const claude = metadata?.claudeCode === undefined ? {} : publicRecord(metadata.claudeCode);
  if (request === undefined || metadata === undefined || claude === undefined)
    return { kind: "unsupported", reason: "MalformedMetadata" };
  const options = claude.options === undefined ? {} : publicRecord(claude.options);
  if (options === undefined || options.sandbox !== undefined || overridesPrivateDelivery(options))
    return { kind: "unsupported", reason: "UnsupportedSdkOptions" };

  // Validate the captured policy input even when caller settings replace the fallback.
  let configuredModels: Record<string, unknown> = {};
  if (modelConfig) {
    try {
      const decoded: unknown = JSON.parse(modelConfig);
      const parsed = publicRecord(decoded);
      if (parsed === undefined) return { kind: "unsupported", reason: "UnsupportedSdkOptions" };
      configuredModels = parsed;
    } catch {
      return { kind: "unsupported", reason: "UnsupportedSdkOptions" };
    }
  }
  // Preserve the Router's nullish caller-settings precedence and truthy projection.
  const fallback: Record<string, unknown> = {
    ...(configuredModels.modelOverrides ? { modelOverrides: configuredModels.modelOverrides } : {}),
    ...(configuredModels.availableModels
      ? { availableModels: configuredModels.availableModels }
      : {}),
  };
  const layer = workRootLayer(metadata);
  const denied = deniedServers(metadata);
  if (layer === "malformed" || denied === "malformed")
    return { kind: "unsupported", reason: "MalformedMetadata" };
  const callerSettings = options.settings == null ? fallback : publicRecord(options.settings);
  const layered =
    callerSettings === undefined ? undefined : withWorkRootLayer(callerSettings, layer);
  const settings = layered === undefined ? undefined : withoutServers(layered, denied);
  const environment = publicEnvironment(options.env);
  const settingsEnvironment = settings === undefined ? undefined : publicEnvironment(settings.env);
  if (settings === undefined || environment === undefined || settingsEnvironment === undefined)
    return { kind: "unsupported", reason: "UnsupportedSdkOptions" };

  const routeEnvironment =
    route.kind === "direct"
      ? {
          ...disabledRoutes,
          CLAUDE_CONFIG_DIR: route.configDir,
        }
      : {
          ...disabledRoutes,
          ANTHROPIC_BASE_URL: route.baseUrl,
          ANTHROPIC_AUTH_TOKEN: route.localToken,
          CLOUD_ML_REGION: "",
          AWS_REGION: "",
          ANTHROPIC_API_KEY: "",
          CLAUDE_CODE_OAUTH_TOKEN: "",
        };
  // A TTL in the settings file would override the user's own Claude settings.
  const promptCacheTtl =
    environment.CLAUDE_CODE_PROMPT_CACHE_TTL ??
    environmentValueSchema.parse(process.env.CLAUDE_CODE_PROMPT_CACHE_TTL) ??
    "1h";
  let serializedSettings: string;
  try {
    serializedSettings = JSON.stringify({
      idleCompaction: false,
      ...settings,
      apiKeyHelper: "",
      env: { ...settingsEnvironment, ...routeEnvironment },
    });
  } catch {
    return { kind: "unsupported", reason: "UnsupportedSdkOptions" };
  }
  const settingsPath = writeSettings(serializedSettings);
  // The Router's own channel is consumed here; the vendor adapter never sees it.
  const { codexRouter: _consumed, ...vendorMetadata } = metadata;
  return {
    kind: "prepared",
    params: {
      ...request,
      _meta: {
        ...vendorMetadata,
        claudeCode: {
          ...claude,
          options: {
            ...options,
            askWhenAutoModeCannotCheck: false,
            env: {
              ...environment,
              ...routeEnvironment,
              CLAUDE_CODE_PROMPT_CACHE_TTL: promptCacheTtl,
            },
            settings: settingsPath,
          },
        },
      },
    },
  };
}
