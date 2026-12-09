/**
 * The TLS provider invariants a projected dependency graph must hold
 * (pq-cryptography/DEL-03, Track 2 v7 §3):
 * - NATIVE-TLS: non-empty, every named root present, exactly one `rustls` at 0.23.46 with
 *   `aws_lc_rs`, `prefer-post-quantum`, `std` and `tls12`, and without `ring`;
 * - NATIVE-NO-RING: no `hyper-rustls/ring`, `tokio-rustls/ring`, `reqwest/__rustls-ring`,
 *   `rustls-webpki/ring`, `quinn/rustls-ring` or `rustls/ring`, no `fips` feature anywhere,
 *   no `aws-lc-fips-sys`;
 * - WORKER-NONE: non-empty and none of `rustls`, `ring`, `aws-lc-rs`, `aws-lc-sys`,
 *   `aws-lc-fips-sys`.
 *
 * - OTLP-ROOTS (R11, F4, Verifier O3): wherever `codex-router-cli` is in a native graph, its
 *   reqwest 0.12 enables both `rustls-tls-native-roots-no-provider` and
 *   `rustls-tls-webpki-roots-no-provider` and neither provider-bundling root feature.
 *
 * Role `native-tls` holds NATIVE-TLS, NATIVE-NO-RING and OTLP-ROOTS; `native-no-ring` holds
 * NATIVE-NO-RING, OTLP-ROOTS and, when `rustls` is in the graph at all, NATIVE-TLS;
 * `worker-none` holds WORKER-NONE.
 */
import type { GraphRole } from "./tls-graph-projection.ts";

export const requiredRustlsVersion = "0.23.46";
export const requiredRustlsFeatures: readonly string[] = [
  "aws_lc_rs",
  "prefer-post-quantum",
  "std",
  "tls12",
];
const ringFeatures: ReadonlyMap<string, string> = new Map([
  ["hyper-rustls", "ring"],
  ["tokio-rustls", "ring"],
  ["reqwest", "__rustls-ring"],
  ["rustls-webpki", "ring"],
  ["quinn", "rustls-ring"],
  ["rustls", "ring"],
]);
const workerForbiddenPackages: readonly string[] = [
  "rustls",
  "ring",
  "aws-lc-rs",
  "aws-lc-sys",
  "aws-lc-fips-sys",
];

/** One package line of `cargo tree --prefix none --format '{p}|{f}'`. */
export interface GraphPackage {
  readonly name: string;
  readonly version: string;
  readonly features: ReadonlySet<string>;
}

/** Parses `cargo tree --prefix none --format '{p}|{f}'` output, merging repeated packages. */
export function parseCargoTree(output: string): GraphPackage[] {
  const merged = new Map<string, { name: string; version: string; features: Set<string> }>();
  for (const rawLine of output.split("\n")) {
    const line = rawLine.trim();
    if (line === "") continue;
    const separator = line.lastIndexOf("|");
    if (separator === -1) throw new Error(`cargo tree line lacks the feature column: ${line}`);
    const packagePart = line
      .slice(0, separator)
      .replace(/\s+\(\*\)$/, "")
      .trim();
    const featurePart = line
      .slice(separator + 1)
      .replace(/\s+\(\*\)$/, "")
      .trim();
    const match = /^(\S+) v(\S+)/.exec(packagePart);
    if (match?.[1] === undefined || match[2] === undefined)
      throw new Error(`cargo tree line names no package: ${line}`);
    const key = `${match[1]}@${match[2]}`;
    const entry = merged.get(key) ?? { name: match[1], version: match[2], features: new Set() };
    for (const feature of featurePart.split(",")) if (feature !== "") entry.features.add(feature);
    merged.set(key, entry);
  }
  return [...merged.values()];
}

function nativeTlsViolations(graph: readonly GraphPackage[], roots: readonly string[]): string[] {
  const violations: string[] = [];
  for (const root of roots)
    if (!graph.some((pkg) => pkg.name === root)) violations.push(`root ${root} is absent`);
  const rustls = graph.filter((pkg) => pkg.name === "rustls");
  const versions = [...new Set(rustls.map((pkg) => pkg.version))];
  if (versions.length !== 1)
    violations.push(
      `expected exactly one rustls, found ${versions.length} (${versions.join(", ")})`,
    );
  for (const pkg of rustls) {
    if (pkg.version !== requiredRustlsVersion)
      violations.push(`rustls ${pkg.version} is not ${requiredRustlsVersion}`);
    for (const feature of requiredRustlsFeatures)
      if (!pkg.features.has(feature))
        violations.push(`rustls ${pkg.version} lacks feature ${feature}`);
  }
  return violations;
}

/** The reqwest line `opentelemetry-otlp` 0.31's blocking exporter client is built on. */
export const otlpReqwestLine = "0.12.";
export const otlpRootFeatures: readonly string[] = [
  "rustls-tls-native-roots-no-provider",
  "rustls-tls-webpki-roots-no-provider",
];
/** Root features that bundle their own provider instead of using the installed one. */
const providerBundlingRootFeatures: readonly string[] = [
  "rustls-tls-native-roots",
  "rustls-tls-webpki-roots",
];

/**
 * R11 / F4 OTLP root policy: wherever `codex-router-cli` is in the graph, its exporters' reqwest
 * trusts both the platform roots and Mozilla's roots, and leaves the provider to the owner.
 */
function otlpRootPolicyViolations(graph: readonly GraphPackage[]): string[] {
  if (!graph.some((pkg) => pkg.name === "codex-router-cli")) return [];
  const exporterClients = graph.filter(
    (pkg) => pkg.name === "reqwest" && pkg.version.startsWith(otlpReqwestLine),
  );
  if (exporterClients.length === 0)
    return [`codex-router-cli graph has no reqwest ${otlpReqwestLine}x for its OTLP exporters`];
  const violations: string[] = [];
  for (const pkg of exporterClients) {
    for (const feature of otlpRootFeatures)
      if (!pkg.features.has(feature))
        violations.push(`reqwest ${pkg.version} lacks OTLP root feature ${feature}`);
    for (const feature of providerBundlingRootFeatures)
      if (pkg.features.has(feature))
        violations.push(`reqwest ${pkg.version} enables provider-bundling ${feature}`);
  }
  return violations;
}

function noRingViolations(graph: readonly GraphPackage[]): string[] {
  const violations: string[] = [];
  for (const pkg of graph) {
    const ring = ringFeatures.get(pkg.name);
    if (ring !== undefined && pkg.features.has(ring))
      violations.push(`${pkg.name} ${pkg.version} enables ${ring}`);
    for (const feature of pkg.features)
      if (feature === "fips" || feature.endsWith("/fips"))
        violations.push(`${pkg.name} ${pkg.version} enables ${feature}`);
    if (pkg.name === "aws-lc-fips-sys")
      violations.push(`aws-lc-fips-sys ${pkg.version} is present`);
  }
  return violations;
}

function workerNoneViolations(graph: readonly GraphPackage[]): string[] {
  return graph
    .filter((pkg) => workerForbiddenPackages.includes(pkg.name))
    .map((pkg) => `${pkg.name} ${pkg.version} is in the Worker graph`);
}

/** Every way `graph` breaks `role`; empty when it holds. */
export function graphViolations(
  graph: readonly GraphPackage[],
  role: GraphRole,
  roots: readonly string[],
): string[] {
  if (graph.length === 0) return ["the dependency graph is empty"];
  switch (role) {
    case "native-tls":
      return [
        ...nativeTlsViolations(graph, roots),
        ...noRingViolations(graph),
        ...otlpRootPolicyViolations(graph),
      ];
    case "native-no-ring": {
      const tls = graph.some((pkg) => pkg.name === "rustls")
        ? nativeTlsViolations(graph, roots)
        : roots
            .filter((root) => !graph.some((pkg) => pkg.name === root))
            .map((root) => `root ${root} is absent`);
      return [...tls, ...noRingViolations(graph), ...otlpRootPolicyViolations(graph)];
    }
    case "worker-none":
      return workerNoneViolations(graph);
  }
}
