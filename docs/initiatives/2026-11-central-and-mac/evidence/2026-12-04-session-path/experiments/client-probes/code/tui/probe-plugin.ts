// Experiment-only TUI plugin (same loading shape as tmp/2026-12-04-exp-link-hidden/link-status.tsx).
// Watches the route through the supported plugin API (ctx.ui.router.current, tui/src/plugin/api.tsx:244-246)
// and reports each change to the local feed through ctx.client (api.tsx:177) as an rpc call.
import { createEffect, createRoot, on } from "solid-js";

const epochNow = (): number => performance.timeOrigin + performance.now();
export const probePlugin = {
  id: "exp.probe",
  setup(context: any): void {
    const g = globalThis as any;
    g.__probeCtx = context;
    createRoot(() => {
      createEffect(
        on(
          () => {
            const r = context.ui.router.current();
            return r.type === "session" ? r.sessionID : r.type;
          },
          (route: string) => {
            const observedAt = epochNow();
            g.__probeTrace?.({ kind: "plugin-route", route, observedAt });
            void context.client.rpc
              .call({ rpcID: "probe.focus", method: "report", input: { route, observedAt } })
              .catch(() => undefined);
          },
        ),
      );
    });
  },
};
