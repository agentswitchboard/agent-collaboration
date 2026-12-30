# switchboard-local-peer-auth

Who is at the other end of a local connection, asked from macOS.

- `verify_connected_peer` and `verify_executable_on_disk` check a signature. They are a lock.
- `program_holding` and `ancestry` name the program that holds the other end of a loopback TCP
  connection and the programs that started it. They only describe: a name proves nothing.

On other systems each of them answers `UnsupportedPlatform`. The tests stand beside the code and
use real processes of this Mac.
