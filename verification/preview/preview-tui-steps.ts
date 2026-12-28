import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { requestIdentity } from "../clients/request-identity.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import {
  clearComposer,
  echo,
  openReviewRequests,
  selectAgentIfAvailable,
  selectAgent,
  selectHaiku,
  selectMode,
  selectModelIfAvailable,
  sendPrompt,
  setFolder,
  waitFor,
  type Driver,
  type Screen,
} from "./preview-tui-driver.ts";
import { writeTextPng } from "./preview-tui-pictures.ts";

export async function startSession(screen: Screen, folder: string): Promise<void> {
  await screen.command("New session");
  await runtimeClock.delay(250);
  await clearComposer(screen);
  await setFolder(screen, folder);
}

async function chooseAntigravity(screen: Screen): Promise<void> {
  await selectAgent(screen, "Antigravity");
  await selectModelIfAvailable(screen, "Hydrogen");
}

function settled(text: string): boolean {
  return /\bReady\b/u.test(text) && !text.includes("Interrupt turn");
}

export async function providerChat(
  driver: Driver,
  folder: string,
  provider: "Antigravity" | "Codex",
) {
  const { screen } = driver;
  await startSession(screen, folder);
  if (provider === "Antigravity") await chooseAntigravity(screen);
  else {
    const picked = await selectAgentIfAvailable(screen, "Codex");
    if (!picked)
      return {
        status: "notRun" as const,
        observed: "the app cannot do this yet (Codex: start it in Codex for now)",
      };
    await selectModelIfAvailable(screen, "Luna");
  }
  return verifyProviderChat(driver, provider);
}

function requireInAppCodex(screen: Screen): void {
  if (screen.flat().includes("Open this chat in Codex."))
    throw new Error("Codex chat requires an external app");
}

async function verifyProviderChat(driver: Driver, provider: "Antigravity" | "Codex") {
  const { screen } = driver;
  const nonce = (provider === "Codex" ? "codex" : "agy") + requestIdentity().slice(-12);
  await echo(screen, nonce);
  await waitFor(screen, provider + " turn settlement", settled, 45_000);
  if (provider === "Codex") requireInAppCodex(screen);
  const footer = screen.raw().split("Ask anything").at(-1)?.split("\n").slice(-8).join(" ") ?? "";
  if (
    !footer.includes(provider) ||
    (provider === "Antigravity" && /\b(?:Claude|Haiku|Sonnet|Opus|Codex|Luna)\b/iu.test(footer))
  )
    throw new Error("Unexpected " + provider + " footer: " + footer);
  await driver.capture(provider === "Codex" ? "app-4-codex" : "app-3-antigravity");
  return { observed: provider + " prompt and reply both visible" };
}

export async function readPictures(
  driver: Driver,
  folder: string,
  evidence: string,
  antigravity: boolean,
) {
  const { screen } = driver;
  await startSession(screen, folder);
  if (antigravity) await chooseAntigravity(screen);
  else {
    await selectMode(screen, "Auto");
    await selectHaiku(screen);
  }
  const directory = join(evidence, "app-pictures");
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const small = writeTextPng(join(directory, "small.png"), "SMALLPIC7");
  const large = writeTextPng(join(directory, "large-3mb.png"), "BIGPIC3072", {
    targetMinBytes: 3_000_000,
  });
  if (small.bytes >= 100_000 || large.bytes < 3_000_000 || large.bytes > 3_600_000)
    throw new Error("Generated pictures outside upload size bounds");
  for (const [file, word, capture] of [
    [small, "SMALLPIC7", "app-6-small"],
    [large, "BIGPIC3072", "app-6-3mb"],
  ] as const) {
    const chips = screen.flat().split("[Image 1]").length;
    screen.paste(file.path);
    await waitFor(
      screen,
      "new [Image 1] attachment",
      (text) => {
        if (
          /too large|exceeds? .*limit|image limit|unsupported image|cannot attach|refused|failed to (?:attach|load)/iu.test(
            text,
          )
        )
          throw new Error("Image refused: " + text);
        return text.split("[Image 1]").length > chips;
      },
      10_000,
    );
    await sendPrompt(
      screen,
      " Read the exact uppercase code word inside this attached image and reply with ONLY that code word.",
    );
    await waitFor(
      screen,
      "image code " + word,
      (text) => settled(text) && text.includes(word),
      60_000,
    );
    await driver.capture(capture);
  }
  return { observed: "small PNG (<100 KB) and ~3 MB PNG both uploaded and read back accurately" };
}

const firstAnswer = "v2.4-alpha";
const secondAnswer = "two-fields-ok";
const bothAnswers = (text: string) => text.includes(firstAnswer) && text.includes(secondAnswer);

async function focusAnswer(screen: Screen): Promise<void> {
  if (screen.flat().includes("Enter confirm")) {
    const onOther = () =>
      screen
        .raw()
        .split("\n")
        .some((line) => />\s*.*Other…/u.test(line));
    for (let move = 0; move < 8 && !onOther(); move++) {
      screen.send("Down");
      await runtimeClock.delay(80);
    }
    if (!onOther()) {
      const onFreeText = () =>
        screen
          .raw()
          .split("\n")
          .some((line) => />\s*.*(?:Type my answer|free-text)/iu.test(line));
      for (let move = 0; move < 8 && !onFreeText(); move++) {
        screen.send("Up");
        await runtimeClock.delay(80);
      }
      if (!onOther() && !onFreeText() && screen.flat().includes("↑ ↓ choose"))
        throw new Error("Question did not offer Other… or a free-text choice");
    }
    screen.send("Enter");
    await waitFor(screen, "free text following choices", (text) =>
      text.includes("Type your answer"),
    );
  } else if (screen.flat().includes("choice ID")) {
    screen.send("Tab");
    await screen.type("1");
    screen.send("Enter");
    await waitFor(screen, "text field", (text) => !text.includes("choice ID"));
  }
  if (!screen.flat().includes("Type your answer")) screen.send("Tab");
}

export async function fillQuestions(screen: Screen): Promise<void> {
  await focusAnswer(screen);
  await screen.type(firstAnswer);
  await runtimeClock.delay(150);
  const firstPage = /Question 1(?: of |\/)2/u;
  if (firstPage.test(screen.flat()) || screen.flat().includes("Tab next")) {
    if (screen.flat().includes("Tab next")) {
      screen.send("Tab");
      await runtimeClock.delay(150);
      if (firstPage.test(screen.flat())) screen.send("Enter");
    } else screen.send("Enter");
    await waitFor(screen, "second question", (text) => /Question 2(?: of |\/)2/u.test(text));
  }
  await focusAnswer(screen);
  await screen.type(secondAnswer);
  await runtimeClock.delay(500);
  const review = screen.flat().includes("Enter review");
  screen.send("Enter");
  await waitFor(
    screen,
    "review or submission",
    (text) => text.includes("Review answers") || !text.includes("Question"),
    5_000,
  );
  if (review || screen.flat().includes("Review answers")) {
    await waitFor(
      screen,
      "review of both answers",
      (text) => text.includes("Review answers") && text.includes("Enter send") && bothAnswers(text),
    );
    await runtimeClock.delay(500);
    screen.send("Enter");
  }
}

export async function answerQuestions(driver: Driver, folder: string) {
  const { screen } = driver;
  await startSession(screen, folder);
  await selectMode(screen, "Manual");
  await sendPrompt(
    screen,
    "Use the AskUserQuestion tool right now to ask me TWO short questions at once (each with a free-text answer): Question 1: 'What is the release tag?' and Question 2: 'What is the owner note?'. Do not run Bash and do not guess—call AskUserQuestion with two questions. After I answer, echo both answers verbatim in your final reply.",
  );
  await waitFor(
    screen,
    "question request",
    (text) => /Review requests|Question 1(?: of |\/)2|needs you/iu.test(text),
    45_000,
  );
  await openReviewRequests(
    screen,
    (text) =>
      text.includes("Question") &&
      /Tab edit|Tab next|Enter send|Enter confirm|Enter review/u.test(text),
  );
  await fillQuestions(screen);
  await waitFor(
    screen,
    "both answers echoed after submission",
    (text) =>
      settled(text) &&
      !/Review requests|Review answers|Tab edit|Enter send|Enter review/u.test(text) &&
      bothAnswers(text),
    35_000,
  );
  await driver.capture("app-8-question");
  return { observed: "Claude echoed both free-text answers" };
}
