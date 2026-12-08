CREATE TABLE events(session TEXT, seq INTEGER, item_id TEXT, PRIMARY KEY(session, seq));;
INSERT INTO events VALUES ('s1',1,'i1');;
CREATE MATERIALIZED VIEW mv_max AS SELECT session, item_id, max(seq) AS latest_seq FROM events GROUP BY session, item_id;;
CREATE MATERIALIZED VIEW mv_join2 AS SELECT e.session, e.seq FROM events e JOIN (SELECT session, max(seq) AS ms FROM events GROUP BY session) m ON e.session=m.session AND e.seq=m.ms;;
INSERT INTO events VALUES ('s1',2,'i1');;
