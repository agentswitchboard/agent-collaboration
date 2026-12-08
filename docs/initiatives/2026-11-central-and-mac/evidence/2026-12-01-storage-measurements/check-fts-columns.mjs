// One contentless FTS5 table with a column per kind: column filters, bm25 weights, and delete.
// Run: node check-fts-columns.mjs   (uses node:sqlite; prints its SQLite version)
import { DatabaseSync } from 'node:sqlite';

const db = new DatabaseSync(':memory:');
console.log('sqlite', db.prepare('select sqlite_version() v').get().v);
db.exec("CREATE VIRTUAL TABLE search USING fts5(user_text, reply_text, tool_text, content='', contentless_delete=1)");
const insert = db.prepare('INSERT INTO search(rowid, user_text, reply_text, tool_text) VALUES (?, ?, ?, ?)');
insert.run(1, 'fix the gateway timeout', null, null);
insert.run(2, null, 'I raised the gateway timeout to 30s', null);
insert.run(3, null, null, 'error: gateway timeout after 10s');

const find = (match, weights) =>
  db.prepare(`SELECT rowid FROM search WHERE search MATCH ? ORDER BY bm25(search, ${weights})`).all(match).map((row) => row.rowid).join(',');

console.log('every kind:          ', find('gateway timeout', '1,1,1'));
console.log('your messages only:  ', find('user_text: gateway timeout', '1,1,1'));
console.log('tool text weighted 0.3:', find('gateway timeout', '3,2,0.3'));
db.exec('DELETE FROM search WHERE rowid = 3');
console.log('after deleting item 3:', find('gateway', '1,1,1'));
