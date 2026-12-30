import { deflateSync } from "node:zlib";
import { BridgeRpcError, ClaudeSdkBridgeClient, newUuidV7 } from "./bridge-client.ts";
import type { BridgeLiveOptions, LiveCheckRow } from "./bridge-journeys.ts";

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (const byte of bytes) {
    c = (CRC32_TABLE[(c ^ byte) & 0xff] ?? 0) ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Uint8Array): Buffer {
  const typeBytes = Buffer.from(type, "ascii");
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBytes, data])), 0);
  return Buffer.concat([len, typeBytes, data, crcBuf]);
}

/** Deterministic valid 16x16 solid bright-red RGB PNG encoded as base64. */
export function buildSolidRedPngBase64(): string {
  const width = 16;
  const height = 16;
  const signature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // RGB
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = 1 + width * 3;
  const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y += 1) {
    const rowOffset = y * stride;
    raw[rowOffset] = 0; // filter type None
    for (let x = 0; x < width; x += 1) {
      const px = rowOffset + 1 + x * 3;
      raw[px] = 255; // R
      raw[px + 1] = 0; // G
      raw[px + 2] = 0; // B
    }
  }
  const png = Buffer.concat([
    signature,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
  return png.toString("base64");
}

/** Deterministic valid single-page PDF 1.4 containing `token` encoded as base64. */
export function buildSinglePagePdfBase64(token: string): string {
  const escaped = token.replaceAll("\\", "\\\\").replaceAll("(", "\\(").replaceAll(")", "\\)");
  const stream = `BT /F1 18 Tf 72 720 Td (${escaped}) Tj ET\n`;
  const objects = [
    "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
    "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n",
    `4 0 obj\n<< /Length ${Buffer.byteLength(stream, "utf8")} >>\nstream\n${stream}endstream\nendobj\n`,
    "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
  ];
  const header = "%PDF-1.4\n";
  let body = header;
  const offsets: number[] = [0];
  for (const obj of objects) {
    offsets.push(Buffer.byteLength(body, "utf8"));
    body += obj;
  }
  const xrefStart = Buffer.byteLength(body, "utf8");
  const xrefRows = [
    "0000000000 65535 f \n",
    ...offsets.slice(1).map((offset) => `${String(offset).padStart(10, "0")} 00000 n \n`),
  ];
  const pdf =
    body +
    `xref\n0 ${objects.length + 1}\n` +
    xrefRows.join("") +
    `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefStart}\n%%EOF\n`;
  return Buffer.from(pdf, "utf8").toString("base64");
}

export async function checkLiveImageAttachment(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
): Promise<LiveCheckRow> {
  const startIdx = bridge.notifications.length;
  try {
    await bridge.request("session/prompt", {
      sessionId,
      messageUuid: newUuidV7(),
      contentBlocks: [
        {
          type: "image",
          source: { type: "base64", media_type: "image/png", data: buildSolidRedPngBase64() },
        },
        {
          type: "text",
          text: "What single dominant color is the attached image? Reply with ONLY the color name.",
        },
      ],
    });
    const result = await bridge.waitForNotification(
      (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
      startIdx,
      60_000,
      "image attachment result",
    );
    const text = String(result.params["result"] ?? "");
    const ok = result.params["is_error"] !== true && /\bred\b/iu.test(text);
    return {
      id: "d85-live-image-attachment",
      status: ok ? "passed" : "failed",
      detail: `isError=${String(result.params["is_error"])} result=${text.slice(0, 120)}`,
    };
  } catch (error) {
    return {
      id: "d85-live-image-attachment",
      status: "failed",
      detail: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function checkLivePdfAndTextAttachment(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
): Promise<LiveCheckRow> {
  const pdfToken = "DEL11-PDF-TOKEN-742";
  const textToken = "DEL11-TEXT-TOKEN-918";
  const startIdx = bridge.notifications.length;
  try {
    await bridge.request("session/prompt", {
      sessionId,
      messageUuid: newUuidV7(),
      contentBlocks: [
        {
          type: "document",
          source: {
            type: "base64",
            media_type: "application/pdf",
            data: buildSinglePagePdfBase64(pdfToken),
          },
        },
        {
          type: "text",
          text: `Attached file (file:///tmp/note.txt):\n${textToken}`,
        },
        {
          type: "text",
          text: "Reply with ONLY the exact token from the attached PDF and the exact token from the attached text file, separated by a single space.",
        },
      ],
    });
    const result = await bridge.waitForNotification(
      (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
      startIdx,
      60_000,
      "pdf and text attachment result",
    );
    const text = String(result.params["result"] ?? "");
    const ok =
      result.params["is_error"] !== true && text.includes(pdfToken) && text.includes(textToken);
    return {
      id: "d85-live-pdf-and-text-attachment",
      status: ok ? "passed" : "failed",
      detail: `isError=${String(result.params["is_error"])} result=${text.slice(0, 140)}`,
    };
  } catch (error) {
    return {
      id: "d85-live-pdf-and-text-attachment",
      status: "failed",
      detail: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function checkOmittedModeAutoAndFork(
  options: BridgeLiveOptions,
  sessionId: string,
  workDir: string,
  wireLog: unknown[],
): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  const fresh = ClaudeSdkBridgeClient.start({
    bridgePath: options.bridgePath,
    sdkEntryPath: options.sdkEntryPath,
    claudeExecutable: options.claudeExecutable,
  });
  let forkedId: string | undefined;
  try {
    await fresh.request("initialize", {});
    try {
      const loaded = await fresh.request<{
        readonly sessionId: string;
        readonly permissionMode: string;
        readonly model: string;
      }>("session/open", {
        kind: "load",
        sessionId,
        cwd: workDir,
      });
      await fresh.request("session/close", { sessionId });
      rows.push({
        id: "owner-rule-load-without-mode-auto",
        status: loaded.permissionMode === "auto" ? "passed" : "failed",
        detail: `permissionMode=${loaded.permissionMode} model=${loaded.model}`,
      });
    } catch (error) {
      rows.push({
        id: "owner-rule-load-without-mode-auto",
        status: "failed",
        detail: error instanceof Error ? error.message : String(error),
      });
    }

    try {
      const forked = await fresh.request<{ readonly sessionId: string }>("session/fork", {
        parentSessionId: sessionId,
        cwd: workDir,
      });
      forkedId = forked.sessionId;
      const childLoaded = await fresh.request<{
        readonly sessionId: string;
        readonly permissionMode: string;
        readonly model: string;
      }>("session/open", {
        kind: "load",
        sessionId: forkedId,
        cwd: workDir,
      });
      await fresh.request("session/close", { sessionId: forkedId });
      const deleted = await fresh.request<{ readonly deleted: boolean }>("session/delete", {
        sessionId: forkedId,
        cwd: workDir,
      });
      forkedId = undefined;
      rows.push({
        id: "owner-rule-fork-without-mode-auto",
        status: childLoaded.permissionMode === "auto" && deleted.deleted ? "passed" : "failed",
        detail: `forkedId=${childLoaded.sessionId} permissionMode=${childLoaded.permissionMode} model=${childLoaded.model} deleted=${String(deleted.deleted)}`,
      });
    } catch (error) {
      rows.push({
        id: "owner-rule-fork-without-mode-auto",
        status: "failed",
        detail: error instanceof Error ? error.message : String(error),
      });
    }
  } finally {
    if (forkedId !== undefined) {
      try {
        await fresh.request("session/delete", { sessionId: forkedId, cwd: workDir });
      } catch {
        // best-effort cleanup of forked session
      }
    }
    wireLog.push(...fresh.notifications);
    await fresh.stop();
  }
  return rows;
}

export async function checkLiveBypassElevation(
  bridge: ClaudeSdkBridgeClient,
  workDir: string,
): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  const opened = await bridge.request<{
    readonly sessionId: string;
    readonly permissionMode: string;
  }>("session/open", {
    kind: "create",
    cwd: workDir,
    model: "haiku",
    permissionMode: "default",
  });
  try {
    try {
      await bridge.request("session/set_setting", {
        sessionId: opened.sessionId,
        kind: "mode",
        value: "bypassPermissions",
        allowDangerouslySkipPermissions: false,
      });
      rows.push({
        id: "b6-unapproved-live-bypass-refused",
        status: "failed",
        detail: "expected unauthorized_full_access refusal for unapproved elevation",
      });
    } catch (error) {
      const ok = error instanceof BridgeRpcError && error.code === "unauthorized_full_access";
      rows.push({
        id: "b6-unapproved-live-bypass-refused",
        status: ok ? "passed" : "failed",
        detail: error instanceof Error ? error.message : String(error),
      });
    }

    try {
      const elevated = await bridge.request<{
        readonly applied: boolean;
        readonly value?: string;
        readonly mode?: string;
      }>("session/set_setting", {
        sessionId: opened.sessionId,
        kind: "mode",
        value: "bypassPermissions",
        allowDangerouslySkipPermissions: true,
      });
      rows.push({
        id: "b6-approved-live-bypass-elevation",
        status:
          elevated.applied &&
          elevated.value === "bypassPermissions" &&
          elevated.mode === "bypassPermissions"
            ? "passed"
            : "failed",
        detail: JSON.stringify(elevated),
      });
    } catch (error) {
      rows.push({
        id: "b6-approved-live-bypass-elevation",
        status: "failed",
        detail: error instanceof Error ? error.message : String(error),
      });
    }
  } finally {
    await bridge.request("session/close", { sessionId: opened.sessionId });
  }
  return rows;
}
