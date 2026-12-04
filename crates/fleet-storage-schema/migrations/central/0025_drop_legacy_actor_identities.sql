-- DEL-03 and D96: all actors now resolve through their canonical subtype.
-- The changeover provisions an empty store. It does not migrate old actors.
DROP TABLE access_actor_identities;
