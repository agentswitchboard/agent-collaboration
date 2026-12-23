// Only the local Miniflare harness holds a stub. No public route forwards SQL.
export default {
  fetch() {
    return new Response(null, { status: 404 });
  },
};

export class DoSqliteCostProbe {
  constructor(ctx) {
    this.ctx = ctx;
  }

  async fetch(request) {
    const path = new URL(request.url).pathname;
    if (request.method !== "POST" || !["/exec", "/probe"].includes(path)) {
      return new Response(null, { status: 404 });
    }
    const { sql, args = [] } = await request.json();
    const storage = this.ctx.storage;
    if (path === "/exec") {
      const counts = storage.transactionSync(() => {
        const cursor = storage.sql.exec(sql, ...args);
        cursor.toArray();
        return { rowsRead: cursor.rowsRead, rowsWritten: cursor.rowsWritten };
      });
      return Response.json(counts);
    }

    const plan = storage.sql.exec("EXPLAIN QUERY PLAN " + sql, ...args).toArray();
    const start = performance.now();
    const cursor = storage.sql.exec(sql, ...args);
    const rows = cursor.toArray();
    return Response.json({
      plan: plan.map((row) => row.detail),
      rowCount: rows.length,
      rowsRead: cursor.rowsRead,
      rowsWritten: cursor.rowsWritten,
      elapsedMs: performance.now() - start,
    });
  }
}
