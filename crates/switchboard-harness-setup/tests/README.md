# Tests of the setup

`integration` starts the Claude and Codex that are installed on this Mac, each in an empty home
of its own that holds the plain set. One stand-in on 127.0.0.1 answers for the model and for
the Router's tool servers, so nothing leaves the Mac and nobody is signed in. Each test is
ignored unless it is asked for, because it needs its program:

    cargo nextest run -p switchboard-harness-setup --test integration --run-ignored only

The default integration run exercises standalone setup, conflicts, repeat application and undo in isolated homes.
