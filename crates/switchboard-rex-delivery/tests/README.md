# Rex delivery tests

The integration target drives registration, handover hints, quiet windows, retries and shutdown through the public ports using a ManualClock and deterministic fakes. Hegel varies arrival timing and suppression.

The ignored live scaffold requires REX_LIVE_INTEGRATION=1 and a separate REX_TEST_SERVER. It creates and removes its own cat session. It does not validate any installed harness layout or authorize interaction with an existing pane.

Unit cases cover URI and executable checks, terminal parsing, bounded storage and the private CLI transport with a stub executable.
