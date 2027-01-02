# Manual switch tests

The integration target drives the public transition function with generated event sequences. It checks authorization, duplicate requests, phase ordering, refusal before any move, and recovery before releasing held work. The sibling machine tests verify persisted-state round trips and restart decisions. Real file moves live in the ACP provider adapter integration suite.
