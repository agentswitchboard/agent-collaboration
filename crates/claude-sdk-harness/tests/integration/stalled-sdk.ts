// Loading this fixture consumes the initialize request and never replies.
// EOF releases the child when the client cancels the boot probe.
import { stdin } from "node:process";

stdin.resume();
await new Promise<void>((resolve) => stdin.once("end", resolve));
