-- Workspace-capability ticket fences (sessions/DEL-23, R58). 0001..0031 remain
-- byte-identical; this applies to an empty store only.
--
-- workspace_auth_epoch is any change to the authority one member holds in one
-- workspace: it starts at 1 and advances on every membership write (add,
-- role change, removal, leave, reactivation). A ticket carries the epoch it
-- was issued under, so advancing it cuts that workspace on every cached
-- ticket. membership_generation keeps its separate meaning: which incarnation
-- of the membership, advanced only on removed -> active.
--
-- central_revocation_log (0031) gains its authority kinds without a schema
-- change: 'membership_changed', 'allowance_changed', 'person_floor_changed'
-- and 'organization_floor_changed', each appended by INSERT ... SELECT from
-- the owning row in the same transaction as that row's write, and decoded in
-- Rust (no CHECK). Subscribers read it by position through the UNIQUE seq
-- index 0031 already holds. Nothing follows the statement: workerd runs any
-- trailing text as a statement of its own.
ALTER TABLE workspace_members
    ADD COLUMN workspace_auth_epoch INTEGER NOT NULL DEFAULT 1;
