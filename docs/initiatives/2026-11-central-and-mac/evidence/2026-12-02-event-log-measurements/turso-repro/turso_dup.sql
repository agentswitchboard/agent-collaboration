INSERT INTO t VALUES ('x', 1, 'turso-dup');; SELECT * FROM t;; INSERT INTO t VALUES ('x', 1, 'dup') ON CONFLICT(a, b) DO UPDATE SET c='upserted';; SELECT * FROM t;;
