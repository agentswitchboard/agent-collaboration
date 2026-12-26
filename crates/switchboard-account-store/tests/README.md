The integration target drives the public account store through real SQLite files. It checks file privacy, profile and observation round trips, immutable profile ownership and authentication method, write-once local principal binding, and malformed stored rows.

It also checks that each workspace keeps its own current projection across reopen and that accounts without a person owner remain stored, counted and excluded from profile and projection operations.

The released_store cases run the shipped SQLx migrations for 0.1.253, for 0.1.254, and for 0.1.255 with 0.1.256 (one schema), populate each database and reopen through AccountStore. They check account, credit policy and quota preservation, separate reporting of ownerless and damaged records, and per-workspace projection readback. A failed query must still fail the list.
