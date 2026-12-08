# Lead's check of "two devices on one session, the machine's side", 4 Dec 2026 23:20 ET

Injected clock, both libraries. Run by me with the Sol's own wrapper and binary:
- Guarded tests: 10 passed, 0 failed. With each guard removed in turn (action, admission, epoch): 8 passed, 2 failed, exit 101, three times. Same as the Sol's.
- Timing slice, quinn, two seeds per case (runbin/transport-multidevice quinn timing 2, 28 rows): with a separate allowance per device the laptop's 1,300 samples were 30 / 30 / 30 ms (typical, worst 1 in 100, worst) in every one of the six phone situations on both phone links, 24 of 24 rows. With one live allowance shared by both devices: 60 / 200 / 220 and 60 / 180 / 220 ms on the phone link, 80 / 200 / 220 and 80 / 140 / 200 on the deep link. Every row equals the Sol's saved row for the same seed. Summary in lead-rerun/.

Not rerun by me: quiche; the memory comparison (48.9 KB against 3.79 MB); the action order and policy fixtures; per-device focus counts; the vanished device and the lease sweep; the shared-egress control.
What I accept: with an allowance and a focus per device, one device's trouble does not reach the other on the machine's side; sharing either couples them. The numbers assume the two devices reach the machine over separate paths.
