// Draws a compact list and one side-panel card per deliverable box in the overview picture.
import fs from 'node:fs';
import { readDeliverableStates, updateDiagramStates } from './deliverable-flow.mjs';
const root = process.argv[2];
const names = { 'central-foundation': "Central's engine and machine login", 'central-board': "Central's board, work logs and mail", 'mac-foundation': "The Mac's session store and events", 'harness-contract': 'One contract for every harness', 'link-calls': 'The Mac and central call each other', 'people-without-relay': 'People reach central without the relay', staging: 'Staging', sessions: 'Sessions in central', 'session-stream': 'The session stream', messages: 'Messages across the link', 'board-tools': 'Board and work-log tools', wakes: 'Wakes across central', 'schedules-and-runs': 'Schedules and runs', notices: 'Isolated notices and cadence', 'mac-cutover': 'The Mac cutover', approvals: 'Approvals' };
const all = {};
for (const p of Object.keys(names)) Object.assign(all, JSON.parse(fs.readFileSync(`${root}/projects/2026-11-${p}/deliverables.generated.json`, 'utf8')).deliverables);
const esc = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const stateFor = readDeliverableStates(root);
const nid = (id) => id.replace(/[^A-Za-z0-9]/g, '_');
const label = (id) => { const [p, n] = id.split('/'); return `${n} · ${all[id].title.replace(/^[A-Z] · /, '').replace(/^K\d · /, '')}`; };
const holds = (id) => Object.entries(all).filter(([, d]) => (d.blockedBy || []).includes(id)).map(([k]) => k);
const only = process.argv[3];
for (const p of only ? [only] : Object.keys(names)) {
  const file = `${root}/projects/2026-11-${p}/overview.html`;
  let html = fs.readFileSync(file, 'utf8');
  const diagramBlock = /(<ex-mermaid\b[^>]*><script type="text\/plain">\n)([\s\S]*?)(<\/script><\/ex-mermaid>)/;
  const diagram = html.match(diagramBlock)?.[2];
  if (!diagram) throw new Error(`${file}: missing deliverable diagram`);
  const nodeIds = [...diagram.matchAll(/^  ([a-z_]+_DEL_\d+)[\[(]/gm)].map((m) => m[1]);
  const byNode = Object.fromEntries(Object.keys(all).map((id) => [nid(id), id]));
  const cards = [];
  const listRows = [];
  const stateByNode = new Map();
  const keyByTone = new Map();
  for (const node of nodeIds) {
    const id = byNode[node];
    if (!id) throw new Error(`${file}: no deliverable for node ${node}`);
    const d = all[id]; const own = id.startsWith(p + '/');
    const state = stateFor(id, d.state);
    stateByNode.set(node, state);
    keyByTone.set(state.tone, state.key);
    const title = own ? label(id) : names[id.split('/')[0]] + ' · ' + label(id);
    const plan = d.links?.plan;
    const deliverableHref = plan?.page
      ? `${esc(plan.page.replace(`../../projects/2026-11-${p}/`, '').replace('../../projects/', '../'))}${plan.fragment ? '#' + esc(plan.fragment) : ''}`
      : null;
    listRows.push(deliverableHref
      ? `      <li>${esc(title)} · ${esc(state.word)} · <a href="${deliverableHref}">Open deliverable</a></li>`
      : `      <li>${esc(title)} · ${esc(state.word)}</li>`);
    const issues = d.implementation?.issues || []; const closed = issues.filter((i) => i.state === 'closed').length;
    const checks = d.verification?.checks || []; const passed = checks.filter((c) => c.state === 'passed').length;
    const waits = (d.blockedBy || []).filter((b) => all[b]); const held = holds(id);
    const c = [];
    c.push(`    <ex-card id="${node}" title="${esc(title)}" tone="${state.tone}">`);
    const statusDetails = state.pausedReason && !/^paused\b/i.test(state.pausedReason)
      ? `paused (${state.pausedReason})` : state.pausedReason ?? state.word;
    c.push(`      <p><strong>Where it stands:</strong> ${esc(statusDetails)}.</p>`);
    if (own) {
      c.push(`      <p><strong>Waits on:</strong> ${waits.length ? waits.map((b) => `${esc(b.startsWith(p + '/') ? label(b) : names[b.split('/')[0]] + ' · ' + label(b))} (${esc(stateFor(b, all[b].state).word)})`).join('; ') : 'nothing'}.</p>`);
      if (held.length) c.push(`      <p><strong>Holds up:</strong> ${held.map((b) => esc(b.startsWith(p + '/') ? label(b) : names[b.split('/')[0]] + ' · ' + label(b))).join('; ')}.</p>`);
      if (issues.length) { c.push(`      <p><strong>Work:</strong> ${closed} of ${issues.length} done.</p>`); c.push('      <ul>'); for (const i of issues) c.push(`        <li>${i.state === 'closed' ? 'Done' : 'Open'}: ${esc(i.title)}</li>`); c.push('      </ul>'); }
      if (checks.length) c.push(`      <p><strong>Checks:</strong> ${passed} of ${checks.length} passed.</p>`);
      if (deliverableHref) c.push(`      <p><a href="${deliverableHref}"><strong>Open deliverable</strong></a></p>`);
    } else {
      c.push(`      <p>This one belongs to another project: <a href="../2026-11-${id.split('/')[0]}/overview.html"><strong>${esc(names[id.split('/')[0]])}</strong></a>.</p>`);
    }
    c.push('    </ex-card>');
    cards.push(c.join('\n'));
  }
  const key = [...keyByTone].map(([tone, word]) => `<ex-badge tone="${tone}">${esc(word)}</ex-badge>`).join(' ');
  const block = `    <!-- deliverable-details:start · drawn from deliverables.generated.json by deliverable-cards.mjs on 1 December 2026; regenerate, do not edit by hand -->\n    <p>${key}</p>\n    <details id="deliverable-details"><summary>The same details as a list</summary>\n    <ul>\n${listRows.join('\n')}\n    </ul>\n    <ex-grid cols="1">\n${cards.join('\n')}\n    </ex-grid>\n    </details>\n    <!-- deliverable-details:end -->\n`;
  const detailsBlock = /    <!-- deliverable-details:start[\s\S]*?<!-- deliverable-details:end -->\n/;
  if (!detailsBlock.test(html)) throw new Error(`${file}: missing deliverable details block`);
  html = html.replace(detailsBlock, () => block);
  html = html.replace(diagramBlock, (_match, open, source, close) => open + updateDiagramStates(source, stateByNode) + close);
  fs.writeFileSync(file, html);
  console.log(`${p}: ${nodeIds.length} nodes, ${cards.length} cards, ${listRows.length} list rows`);
}
