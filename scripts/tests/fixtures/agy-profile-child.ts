#!/usr/bin/env node
import process from "node:process";

const authOverrides = Object.fromEntries(
  Object.entries(process.env).filter(([key]) =>
    /^(AGY|GEMINI|GOOGLE|ANTIGRAVITY|GCLOUD|CLOUDSDK)_/.test(key),
  ),
);
if (process.env.PROFILE_FIXTURE_WAIT === "1") {
  let cancellation: NodeJS.Signals | undefined;
  const reportInterrupt = (): void => {
    reportCancellation("SIGINT");
  };
  const reportTerminate = (): void => {
    reportCancellation("SIGTERM");
  };
  function reportCancellation(signal: NodeJS.Signals): void {
    cancellation = signal;
    process.stderr.write(`received ${signal}\n`);
  }
  process.on("SIGINT", reportInterrupt);
  process.on("SIGTERM", reportTerminate);
  process.stdin
    .setEncoding("utf8")
    .on("data", (input: string): void => {
      process.stdout.write(input);
    })
    .once("end", (): void => {
      process.off("SIGINT", reportInterrupt);
      process.off("SIGTERM", reportTerminate);
      if (cancellation !== undefined) process.kill(process.pid, cancellation);
    });
}

process.stdout.write(
  `${JSON.stringify({
    argv: process.argv.slice(2),
    authOverrides,
    home: process.env.HOME,
    userProfile: process.env.USERPROFILE,
    sshAgent: process.env.SSH_AUTH_SOCK,
  })}\n`,
);

if (process.env.PROFILE_FIXTURE_STDERR) process.stderr.write(process.env.PROFILE_FIXTURE_STDERR);
process.exitCode = Number(process.env.PROFILE_FIXTURE_EXIT ?? "0");
