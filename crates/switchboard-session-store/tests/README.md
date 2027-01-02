# Session store tests

Unit tests sit beside the store implementation. They cover SQLite initialization
and reopening, and run with the crate's default features.

The integration target opens a copy of the historical provider operations
database and compares every original SQLx history row and every typed record
after the registration migration. The
fixture was created by the store at commit
`c172f363b4de0497966bb05ec034db7b861f42d2` using its normal `open`,
`record_session`, `admit_with_target`, `record_terminal`, and `close`
methods. All five migrations ran when the old store first opened the file.

The fixture contains one completed provider prompt and two saved sessions.
The session records cover all reopen settings present and all settings
absent. The integration test writes out its expected values independently
of the database. The fixture's SHA-256 is
`e1c1dc54cb0aad155845f3e234c16239414023d8a74f3d112d76091207534b42`.

The registration integration cases reopen the store across launch, registration
and settlement. They also race two writes for the same agent session ID and
check that an invalid stored registration fails closed.

`upgrade_0_1_256` fills all ten released migrations before opening the store
with the archive-generation migration. It checks the registration states and
visibility of each row, including a damaged registration.
It also fills the conversation-reset schema from `20261229000001`, upgrades
through `20270102000001`, and verifies registration visibility and transcript
IDs before and after saving a model and effort.

`antigravity_legacy_pin` checks that inventory skips an otherwise valid
Antigravity session without an account pin. Direct reads and writes reject it,
and a corrupt timestamp still fails the inventory read.

The registration cases also race Central and provider address writes to the
same neutral account pin, then verify durability and refusal of invalid UUIDs.

The saved-state cases upgrade populated provider and credential databases
together, check visibility for all seven registration shapes, and reopen
both stores after closing managed, legacy and interactive sessions.

`historical_reopen` verifies that the selection migration (20261230000001)
and the cost index (20261230000002) both apply to the existing file.
`damaged_rows` checks that wrong SQLite storage classes and invalid domain
values leave readable sessions visible. The uncertainty cost test checks
that completed history does not increase the work of finding unsettled operations.

The filled-store selection case upgrades two saved sessions from migration
`20261228000002`, checks their original values and verifies model and effort
persistence through both the shared guard and a fresh store. The provider
state cost test checks the actual SQLite plans and counts VM steps for
selection reads, updates, launches, settlements, dispatch and turn completion
with 100 and 5,000 unrelated records.

The empty-session cases upgrade populated stores from `20261230000001`,
`20261230000002`, and `20270101000001`,
check creation and registration, and reopen immediately after dispatch
without a terminal write. They verify that only a fresh, unprompted session
can remain eligible for recreation and that later writes cannot restore eligibility.
