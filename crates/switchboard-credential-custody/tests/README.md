The integration target exercises the public custody API. It covers canonical
account names, the held commercial port, key provisioning, typed AAD and token
storage. On Unix it creates private directories, reopens sealed records, checks
concurrent publication and rejects unsafe filesystem entries. With test-support
it also drives the signed handoff and checks the production Keychain guard.

Sibling unit tests cover tamper and replay handling, the independent v2 handoff
and device-code vectors, the three fixed-nonce credential vectors and the
Keychain boundary. The held vault test re-executes its signed test binary with synthetic provider variables.
The macOS test creates an isolated Keychain in the test runner's temporary
directory with interaction disabled. It never opens the login Keychain.
Run both feature configurations under nextest for process isolation.
