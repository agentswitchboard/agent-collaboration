# Approvals

**What a person can do:** let sessions work, get asked when a session needs permission, answer, and have exactly that happen.

```sh
node verification/observations/features/run.ts approvals --target "$TARGET" --evidence "$EVIDENCE"
```

Each program is started in the mode that asks. It is told to create one file with a name that exists nowhere else. The check answers only a request that names this file. It allows the first one and declines the second, each for that one time.

| Check | It passes when |
| --- | --- |
| its request reaches this chat and can be allowed | the request is in the caller's list, and its answer is saved |
| then the command runs | the file exists |
| its request reaches this chat and can be declined | as above |
| then the command does not run | the file does not exist |
| each session can be closed | the close is accepted |

**It does not show:** an answer on the website, a request that is passed on to a person, a caller that is asleep, or a program's own question. For the website, use the approvals check of the Switchboard repository's `verify-auth` skill.
