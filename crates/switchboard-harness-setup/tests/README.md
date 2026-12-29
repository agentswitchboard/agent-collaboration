# Tests of the setup

`integration` starts the programs that are installed on this Mac — Claude, Codex and
Antigravity — each in an empty home of its own, with the files that the setup wrote there. One
stand-in on 127.0.0.1 answers for the model and for the Router's tool servers, so nothing leaves
the Mac and nobody is signed in. Each test is ignored unless it is asked for, because it needs
its program:

    cargo nextest run -p switchboard-harness-setup --test integration --run-ignored only

The rules for the files themselves are tested beside the code in `src`.
`integration` starts the Claude and Codex that are installed on this Mac, each in an empty home
of its own that holds the plain set. One stand-in on 127.0.0.1 answers for the model and for
the Router's tool servers, so nothing leaves the Mac and nobody is signed in. Each test is
ignored unless it is asked for, because it needs its program:

    cargo nextest run -p switchboard-harness-setup --test integration --run-ignored only
