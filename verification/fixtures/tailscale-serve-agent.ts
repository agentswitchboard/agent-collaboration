// A Tailscale CLI stand-in whose foreground Serve succeeds, for tests that start a Host with
// remote access: `status --json` names the node, `serve status --json` reports what this
// stand-in's foreground Serve published, and `serve --bg=false --https=<port> --set-path=/
// <backend>` publishes one private lease proxying to the backend until SIGINT retires it.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { z } from "zod";
import { wireJson } from "./acp-stdio.ts";

const NODE = "node.example.ts.net";
const state = z.string().parse(process.env.TAILNET_TEST_STATE);
const arguments_ = process.argv.slice(2);

if (arguments_.join("\0") === "status\0--json") {
  console.log(
    wireJson({
      BackendState: "Running",
      Self: { DNSName: `${NODE}.` },
      CertDomains: [NODE],
    }),
  );
} else if (arguments_.join("\0") === "serve\0status\0--json") {
  console.log(existsSync(state) ? readFileSync(state, "utf8") : "{}");
} else {
  const port = z
    .string()
    .regex(/^--https=\d+$/)
    .parse(arguments_[2])
    .slice("--https=".length);
  const backend = z
    .string()
    .regex(/^http:\/\/127\.0\.0\.1:\d+$/)
    .parse(arguments_[4]);
  const lease = {
    TCP: { [port]: { HTTPS: true } },
    Web: { [`${NODE}:${port}`]: { Handlers: { "/": { Proxy: backend } } } },
  };
  writeFileSync(state, wireJson({ Foreground: { "fixture-serve": lease } }));
  process.on("SIGINT", (): never => {
    writeFileSync(state, wireJson({}));
    process.exit(0);
  });
  console.log(`https://${NODE}:${port}/`);
  setInterval((): void => {}, 60_000);
}
