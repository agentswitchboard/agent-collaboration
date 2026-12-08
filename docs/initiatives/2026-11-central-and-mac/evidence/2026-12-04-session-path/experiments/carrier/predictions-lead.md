# Lead's predictions for the carrier comparison (written 4 Dec 2026, 18:59 ET, before the helper started)

Arms: R = one short reliable stream per preview; D = the same preview as a datagram; R-ordered = the same previews on one ordered stream; D-hist = the 128-byte repeat beside a continuous stream.

- Phone-grade link, foreground only: R and D have the same typical lateness, about 180 ms from source to covering apply. At the worst 1 in 100, D about 210 ms and R within 50 ms of it, because a preview lost on its own stream is covered by the next preview 20 ms later. R-ordered about 320 typical and 800 at the worst 1 in 100, like STREAM today.
- Clean 50 ms link: all arms within 20 ms of each other.
- Deep queue with no loss and a tenfold fall in speed: no difference between R and D beyond 20 ms. Lateness during the fall is set by how much each arm already handed to QUIC, not by the carrier.
- Five-second outage: R and D both back within 0.6 s of the link's return. R-ordered takes 1 to 3 s.
- Bytes on the wire: R sends 20% to 40% more than D for the previews.
- R reaches its cap of 32 open preview streams during the outage and not otherwise.
- Six sessions: the ranking does not change.
- Overall: datagrams do not earn a second carrier over short reliable streams on these links. The gain measured all week came from leaving the one ordered stream, not from being unreliable. This is the result I would bet on, and it is the one that would let live text work unchanged where UDP is blocked.

## Added 19:19 ET, before any measured run of the new cell
The helper found in smoke runs that the session cannot fill the deep link's queue with its own traffic (peak 1.7 KB alone, 18 to 20 KB with six sessions), so I added a cell, deep-X, with an unpaced bulk flow on a separate connection through the same queue from 5 s to 20 s. Prediction: R and D do not differ in it by more than 20 ms at the worst 1 in 100, because there is no loss and both wait in the same queue. Live text in both is more than 250 ms behind for most of the time the bulk flow runs while the rate is at its floor, since nothing in our code can drain a queue someone else filled.
