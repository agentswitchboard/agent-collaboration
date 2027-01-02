import { existsSync, lstatSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
import { userInfo } from "node:os";
import { join, resolve, sep } from "node:path";
import { z } from "zod";
import { readJson } from "../release/release-schemas.ts";
import {
  requireDurablePlace,
  requireOutsideRepositories,
  requireSeparatePlace,
} from "./preview-accounts.ts";
import { port } from "./preview-schemas.ts";

export const warmMetadata = z.strictObject({
  schemaVersion: z.literal(1),
  organizationId: z.uuidv7(),
  signInPort: port,
  serviceId: z.uuidv7(),
  ownerEmail: z.string().email(),
  stagedAtMs: z.int(),
  earliestActivateAtMs: z.int(),
});

const sentinel = "preview-central-root-v1";
const lock = "preview-central.lock";

function centralPlace(requested: string): string {
  const place = resolve(requested);
  let root: string;
  try {
    root = requireSeparatePlace(place);
  } catch (error) {
    requireDurablePlace(place);
    throw error;
  }
  requireOutsideRepositories(root);
  requireDurablePlace(root);
  if (root.length > 48) throw new Error("Central root exceeds 48 characters");
  return root;
}

export function newCentralRoot(requested: string): string {
  const root = centralPlace(requested);
  if (existsSync(root)) throw new Error("Central root already exists");
  mkdirSync(root, { mode: 0o700 });
  return root;
}

export function publishCentralRoot(root: string, metadata: z.infer<typeof warmMetadata>): void {
  const privateFile = { flag: "wx", mode: 0o600 };
  const content = JSON.stringify(warmMetadata.parse(metadata), null, 2);
  writeFileSync(join(root, "warm-central.json"), content, privateFile);
  writeFileSync(join(root, sentinel), root, privateFile);
}

export function openCentralRoot(requested: string): string {
  const root = centralPlace(requested);
  const check = (path: string, directory: boolean): void => {
    const entry = lstatSync(path);
    if (
      !(directory ? entry.isDirectory() : entry.isFile()) ||
      entry.uid !== userInfo().uid ||
      (entry.mode & 0o7777) !== (directory ? 0o700 : 0o600)
    )
      throw new Error("Central requires private, owner-controlled directories and files");
  };
  check(root, true);
  check(join(root, sentinel), false);
  if (readFileSync(join(root, sentinel), "utf8") !== root)
    throw new Error("wrong Central root sentinel");
  for (const folder of ["central", "central-keys", "sign-in", "sign-in/state"])
    check(join(root, folder), true);
  const files = ["warm-central.json", "central-keys/ticket-signing.json", "sign-in/secrets.json"];
  for (const file of files) check(join(root, file), false);
  return root;
}

export function warmCentralAt(root: string) {
  const storage = openCentralRoot(root);
  const { organizationId, signInPort, serviceId } = readJson(
    join(storage, "warm-central.json"),
    warmMetadata,
  );
  return { storage, organizationId, signInPort, serviceId };
}

export function lockCentral(root: string, directory: string): void {
  // The caller has already opened the root. The lock belongs to the run, across CLI exits.
  if (root === directory || root.startsWith(directory + sep) || directory.startsWith(root + sep))
    throw new Error("Central and preview state must be separate");
  writeFileSync(join(root, lock), directory, { flag: "wx", mode: 0o600 });
}

export function unlockCentral(root: string, directory: string): void {
  const file = join(root, lock);
  if (readFileSync(file, "utf8") !== directory) throw new Error("another preview owns Central");
  unlinkSync(file);
}
