CREATE TABLE events(session TEXT, seq INTEGER, item_id TEXT, PRIMARY KEY(session, seq));;
CREATE MATERIALIZED VIEW mv_items AS SELECT session, item_id, max(seq) AS latest_seq, count(*) AS n FROM events GROUP BY session, item_id;;
BEGIN;; INSERT INTO events VALUES ('s1',1,'i1');; COMMIT;;
SELECT * FROM mv_items;;
BEGIN;; INSERT INTO events VALUES ('s1',2,'i1');; INSERT INTO events VALUES ('s1',3,'i2');; COMMIT;;
SELECT * FROM mv_items;; SELECT count(*) FROM events;;
