import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { runCommands, runProcess, type CommandRunner } from "./process-command.ts";
import {
  describeMetadataDifferences,
  mergeQueryMetadata,
  offlineEnvironment,
  readQueryMetadata,
  replaceQueryMetadata,
} from "./query-metadata-files.ts";

export interface SqlitePreparationTarget {
  readonly packageName: string;
  readonly migrationSources: readonly string[];
  readonly databaseFilename: string;
  readonly features?: readonly string[];
  readonly fixtureMigration?: string;
}

const centralMigrationSource = "crates/fleet-storage-schema/migrations/central";

export const sqlitePreparationTargets: readonly SqlitePreparationTarget[] = [
  {
    packageName: "codex-router-state",
    migrationSources: ["crates/codex-router-state/migrations"],
    databaseFilename: "account-schema.sqlite",
  },
  {
    packageName: "switchboard-credentials-store",
    migrationSources: ["crates/switchboard-credentials-store/migrations"],
    databaseFilename: "credentials-schema.sqlite",
  },
  {
    packageName: "switchboard-account-store",
    migrationSources: ["crates/switchboard-account-store/migrations"],
    databaseFilename: "harness-accounts-schema.sqlite",
  },
  {
    packageName: "switchboard-session-store",
    migrationSources: ["crates/switchboard-session-store/migrations"],
    databaseFilename: "provider-operation-schema.sqlite",
  },
  {
    packageName: "switchboard-machine-core-store",
    migrationSources: ["crates/switchboard-machine-core-store/migrations"],
    databaseFilename: "machine-core-schema.sqlite",
  },
  {
    packageName: "ui-preference-store",
    migrationSources: ["crates/ui-preference-store/migrations"],
    databaseFilename: "ui-preferences-schema.sqlite",
  },
  {
    packageName: "fleet-workspace-service",
    migrationSources: ["crates/fleet-storage-schema/migrations/workspace"],
    databaseFilename: "fleet-workspace-schema.sqlite",
  },
  {
    packageName: "fleet-approvals",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-approvals-central-schema.sqlite",
  },
  {
    packageName: "fleet-engine",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-central-schema.sqlite",
  },
  {
    packageName: "fleet-wakes",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-wakes-central-schema.sqlite",
  },
  {
    packageName: "fleet-schedules",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-schedules-central-schema.sqlite",
  },
  {
    packageName: "fleet-mail",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-mail-central-schema.sqlite",
  },
  {
    packageName: "fleet-notices",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-notices-central-schema.sqlite",
  },
  {
    packageName: "fleet-request-log",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-request-log-central-schema.sqlite",
  },
  {
    packageName: "collaboration-central-core",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-central-engine-fixtures-schema.sqlite",
    features: ["test-support"],
    fixtureMigration:
      "crates/fleet-storage-schema/tests/fixtures/engine_migrations/0001_engine_probe.sql",
  },
  {
    packageName: "fleet-workspace-access",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-central-workspace-access.sqlite",
  },
  {
    packageName: "fleet-workspace-directory",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-central-workspace-directory.sqlite",
  },
  {
    packageName: "fleet-signin",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-central-signin.sqlite",
  },
  {
    packageName: "fleet-actor-identity",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-actor-identity-central-schema.sqlite",
  },
  {
    packageName: "fleet-machine-login",
    migrationSources: [centralMigrationSource],
    databaseFilename: "fleet-central-machine-login.sqlite",
  },
];

function appendFixtureMigration(
  repositoryRoot: string,
  directory: string,
  target: SqlitePreparationTarget,
): readonly string[] {
  if (target.fixtureMigration === undefined) return target.migrationSources;
  const lastVersion = target.migrationSources
    .flatMap((source) => readdirSync(join(repositoryRoot, source)))
    .reduce((latest, filename) => {
      const version = /^(\d+)_.*\.sql$/.exec(filename)?.[1];
      if (version === undefined) return latest;
      const current = BigInt(version);
      return current > latest ? current : latest;
    }, 0n);
  const fixtures = join(directory, "engine-fixture-migrations");
  mkdirSync(fixtures);
  copyFileSync(
    join(repositoryRoot, target.fixtureMigration),
    join(fixtures, `${lastVersion + 1n}_engine_probe.sql`),
  );
  return [...target.migrationSources, fixtures];
}

export interface PreparationOptions {
  readonly repositoryRoot: string;
  readonly checkMetadata: boolean;
  readonly runProcess?: CommandRunner;
}

export function prepareSqlxMetadata(options: PreparationOptions): number {
  const { repositoryRoot, checkMetadata } = options;
  const runner = options.runProcess ?? runProcess;
  const sqlx = join(repositoryRoot, "tmp/rust-tools/bin/sqlx");
  const metadataDirectory = join(repositoryRoot, ".sqlx");
  const temporaryRoot = join(repositoryRoot, "tmp");
  mkdirSync(temporaryRoot, { recursive: true });
  const original = readQueryMetadata(metadataDirectory);
  const combined = new Map<string, Buffer>();
  let completed = false;
  try {
    const directory = mkdtempSync(join(temporaryRoot, "sqlx-schema-"));
    try {
      for (const target of sqlitePreparationTargets) {
        const databaseUrl = `sqlite://${join(directory, target.databaseFilename)}`;
        const staging = join(directory, `${target.packageName}-metadata`);
        mkdirSync(staging);
        const packageDirectory = resolve(repositoryRoot, "crates", target.packageName);
        const schemaEnvironment = { ...process.env, DATABASE_URL: databaseUrl };
        const describing = {
          ...offlineEnvironment(),
          RUSTC_WRAPPER: resolve(import.meta.dirname, "sqlx-package-rustc-wrapper.ts"),
          SQLX_PREPARE_PACKAGE: target.packageName,
          SQLX_PREPARE_MANIFEST_DIR: packageDirectory,
          SQLX_PREPARE_DATABASE_URL: databaseUrl,
          SQLX_PREPARE_METADATA_DIR: staging,
        };
        const schemaCommands = [
          [sqlx, "database", "create"],
          ...appendFixtureMigration(repositoryRoot, directory, target).map((source, index) => [
            sqlx,
            "migrate",
            "run",
            ...(index === 0 ? [] : ["--ignore-missing"]),
            "--source",
            source,
          ]),
        ];
        const schemaStatus = runCommands(
          schemaCommands,
          { cwd: repositoryRoot, env: schemaEnvironment, inherit: true },
          runner,
        );
        if (schemaStatus !== 0) return schemaStatus;
        const packageSpec = `path+${pathToFileURL(packageDirectory).href}`;
        const compileStatus = runCommands(
          [
            ["cargo", "clean", "--package", packageSpec],
            [
              "cargo",
              "check",
              "--locked",
              "--package",
              packageSpec,
              "--all-targets",
              ...(target.features === undefined ? [] : ["--features", target.features.join(",")]),
            ],
          ],
          { cwd: repositoryRoot, env: describing, inherit: true },
          runner,
        );
        if (compileStatus !== 0) return compileStatus;
        const prepared = readQueryMetadata(staging);
        if (prepared.size === 0)
          throw new Error(`${target.packageName}: no checked queries were described`);
        mergeQueryMetadata(combined, prepared, target.packageName);
        replaceQueryMetadata(metadataDirectory, new Map([...original, ...combined]));
      }
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
    if (checkMetadata && describeMetadataDifferences(original, combined).length > 0) {
      console.error(
        "SQLite SQLx metadata is out of date; run node verification/tooling/prepare-sqlx.ts",
      );
      return 1;
    }
    replaceQueryMetadata(metadataDirectory, combined);
    completed = true;
    return 0;
  } catch (error) {
    console.error(
      `SQLx metadata preparation failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return 1;
  } finally {
    if (!completed) replaceQueryMetadata(metadataDirectory, original);
  }
}

export function main(arguments_: readonly string[] = process.argv.slice(2)): number {
  if (arguments_.length > 1 || (arguments_.length === 1 && arguments_[0] !== "--check")) {
    console.error("usage: prepare-sqlx.ts [--check]");
    return 2;
  }
  const repositoryRoot = resolve(import.meta.dirname, "../..");
  if (!existsSync(join(repositoryRoot, "tmp/rust-tools/bin/sqlx"))) {
    console.error("run scripts/tooling/bootstrap-tools.sh sqlx first");
    return 2;
  }
  const verification = runProcess(
    [join(repositoryRoot, "scripts/tooling/bootstrap-tools.sh"), "sqlx", "--check"],
    { cwd: repositoryRoot, inherit: true },
  );
  if (verification.status !== 0) return verification.status;
  return prepareSqlxMetadata({ repositoryRoot, checkMetadata: arguments_[0] === "--check" });
}

if (import.meta.main) process.exitCode = main();
