import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  // Owner instruction 2026-12-05 ("hmm i dotn thin kwe shokdukl be wokring on moving session at all till mcuhn later"):
  // Keep Option A Central #521 already merged on main; defer Mac ReattachSession + Option B moves (DEL-21) to much later.
  // Preserved dormant spec bindings for future reactivation (`portable-session-move-program.html#architecture`):
  //   needs: ['U16'], rules: ['R51', 'R52', 'R53', 'R54', 'R55', 'R56'],
  //   designItems: ['M2', 'M3', 'M4', 'M5', 'M6'], verificationChecks: ['V17', 'V18', 'V19', 'V20']
  kind: 'later',
  id: 'DEL-21',
  title: 'Deferred to later (sessions/D87): Portable session move — Mac ReattachSession caller (D111) + Option B live-session move primitives (D114)',
});
