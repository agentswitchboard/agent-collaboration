import { z } from "zod";

export class Refusal extends Error {
  readonly code: string;
  readonly detail?: string;

  constructor(code: string, detail?: string) {
    super(detail ?? code);
    this.code = code;
    this.detail = detail;
  }
}

// Never copy a full invalid request or error object into a diagnostic.
export function sanitizeErrorMessage(error: unknown): string {
  const raw =
    error instanceof z.ZodError
      ? error.issues.map((issue) => issue.code + " at " + issue.path.join(".")).join(", ")
      : error instanceof SyntaxError
        ? "Invalid JSON frame"
        : error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : "Unknown SDK error";
  const message = raw
    .replaceAll("\0", "")
    .replace(/\s+/gu, " ")
    .replace(/\b(bearer|basic)\s+[^\s,;"]+/gi, "$1 [redacted]")
    .replace(
      /\b([\w-]*(?:authorization|api[-_ ]?key|token|password|secret))["']?\s*[:=]\s*["']?(?:bearer\s+|basic\s+)?[^\s,;"']+/gi,
      "$1=[redacted]",
    )
    .replace(/([a-z][a-z\d+.-]*:\/\/)[^\s/@]+@/gi, "$1[redacted]@")
    .replace(/\bsk-[\w-]+/gi, "[redacted]")
    .trim();
  return Array.from(message.slice(0, 1024)).slice(0, 512).join("") || "Unknown SDK error";
}

// Keep a failed readback or transport failure distinct from an explicit setter rejection.
export async function applySdkSetting<T>(setter: () => Promise<T>): Promise<T> {
  try {
    return await setter();
  } catch (error) {
    const detail = sanitizeErrorMessage(error);
    if (
      /\b(?:connection|socket|transport|timeout|timed out|disconnected|ECONN\w*|EPIPE)\b/i.test(
        detail,
      )
    )
      throw error;
    if (
      /\b(?:unsupported|invalid|unknown|disallowed|disabled|unrecognized) (?:permission mode|mode|model|effort|fast mode|flag settings?)\b/i.test(
        detail,
      ) ||
      /\b(?:bypassPermissions|bypass permissions|permission mode|mode|model|effort|fast mode|settings?)\b.*\b(?:disabled|refused|rejected|not allowed|not supported|unsupported|disallowed|prohibited)\b/i.test(
        detail,
      )
    )
      throw new Refusal("setting_refused", detail);
    throw error;
  }
}

export function classifyBridgeError(error: unknown): { code: string; message: string } {
  if (error instanceof Refusal)
    return { code: error.code, message: sanitizeErrorMessage(error.detail ?? error.code) };
  const message = sanitizeErrorMessage(error);
  if (error instanceof SyntaxError || error instanceof z.ZodError)
    return { code: "invalid_frame", message };
  if (/no conversation found|session not found|could not find session/i.test(message))
    return { code: "session_not_found", message };
  if (/\b401\b|(?:invalid|unauthorized) api key|not logged in/i.test(message))
    return { code: "authentication_required", message };
  return { code: "sdk_failure", message };
}
