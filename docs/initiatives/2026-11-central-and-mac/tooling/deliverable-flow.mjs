import fs from 'node:fs';

const activeState = { tone: 'note', slot: 'slot3', key: 'being built' };
const states = {
  accepted: { tone: 'done', slot: 'slot6', key: 'accepted' },
  'implementation-in-progress': activeState,
  'awaiting-verification': { ...activeState, nodeWord: 'built, to be verified', word: 'built, waiting to be verified' },
  'awaiting-acceptance': { ...activeState, nodeWord: 'verified, to be accepted', word: 'verified, waiting to be accepted' },
  paused: { tone: 'decision', slot: 'slot4', key: 'paused' },
  planned: { tone: 'planned', slot: 'slot1', key: 'can start' },
  'dependency-blocked': { tone: 'risk', slot: 'slot5', key: 'waits on another deliverable' },
  'design-blocked': { tone: 'question', slot: 'slot2', key: 'waits on a decision' },
};

export function readDeliverableStates(root) {
  const { paused } = JSON.parse(fs.readFileSync(`${root}/tooling/paused.json`, 'utf8'));
  return (id, storedState) => {
    const pausedReason = paused[id];
    const state = pausedReason ? 'paused' : storedState;
    const view = states[state] ?? { tone: 'planned', slot: 'slot5', key: state };
    return { ...view, nodeWord: view.nodeWord ?? view.key, word: view.word ?? view.key, pausedReason };
  };
}

export function updateDiagramStates(source, stateByNode) {
  const labeled = source.replace(/^(  ([a-z_]+_DEL_\d+)[\[(][^\n]*<br\/>)[^"\n]+("\]\)?$)/gm,
    (line, prefix, id, suffix) => {
      const state = stateByNode.get(id);
      return state ? `${prefix}${state.nodeWord}${suffix}` : line;
    });
  const nodesBySlot = new Map();
  for (const [id, { slot }] of stateByNode) {
    if (!nodesBySlot.has(slot)) nodesBySlot.set(slot, []);
    nodesBySlot.get(slot).push(id);
  }
  const classLines = [...nodesBySlot].map(([slot, ids]) => `  class ${ids.join(',')} ${slot}\n`);
  return labeled.replace(/^  class [A-Za-z0-9_,]+ slot[1-6]\n/gm, '') + classLines.join('');
}

if (import.meta.main) drawDeliverableFlows(process.argv[2], process.argv[3]);

function drawDeliverableFlows(root, outputDirectory) {
  const names = { 'central-foundation': 'Central foundation', 'central-board': 'Central board', 'mac-foundation': 'Mac foundation', 'harness-contract': 'Harness contract', 'link-calls': 'Link calls', 'people-without-relay': 'People without relay', staging: 'Staging', sessions: 'Sessions', 'session-stream': 'Session stream', messages: 'Messages', 'board-tools': 'Board tools', wakes: 'Wakes', 'schedules-and-runs': 'Schedules and runs', notices: 'Notices', 'mac-cutover': 'Mac cutover', approvals: 'Approvals' };
  const all = {};
  for (const p of Object.keys(names)) Object.assign(all, JSON.parse(fs.readFileSync(`${root}/projects/2026-11-${p}/deliverables.generated.json`, 'utf8')).deliverables);
  const stateFor = readDeliverableStates(root);
  const wrap = (t, n = 26) => { const w = t.replace(/"/g, '').replace(/[<>]/g, '').split(/\s+/); const lines = ['']; for (const x of w) { if ((lines.at(-1) + ' ' + x).trim().length > n && lines.at(-1)) lines.push(x); else lines[lines.length - 1] = (lines.at(-1) + ' ' + x).trim(); } return lines.slice(0, 3).join('<br/>') + (lines.length > 3 ? '…' : ''); };
  const short = (t) => t.replace(/^[A-Z] · /, '').replace(/^K\d · /, '').replace(/^(Codex|On hold[^:]*|Withdrawn[^:]*): ?/, '').split(/[;:]/)[0];
  for (const p of Object.keys(names)) {
    const mine = Object.entries(all).filter(([id, d]) => id.startsWith(p + '/') && d.kind !== 'later' && d.state !== 'withdrawn' && !/^(Withdrawn|On hold|Folded)/.test(d.title || ''));
    const out = ['flowchart LR']; const classes = {}; const ext = new Set(); const nid = (id) => id.replace(/[^A-Za-z0-9]/g, '_');
    for (const [id, d] of mine) { const state = stateFor(id, d.state); out.push(`  ${nid(id)}["${id.split('/')[1]} · ${wrap(short(d.title))}<br/>${state.nodeWord}"]`); (classes[state.slot] ||= []).push(nid(id)); }
    for (const [id, d] of mine) for (const b of d.blockedBy || []) { const bd = all[b]; if (!bd) continue; if (!b.startsWith(p + '/')) { if (bd.state === 'accepted') continue; if (!ext.has(b)) { ext.add(b); const state = stateFor(b, bd.state); out.push(`  ${nid(b)}(["${names[b.split('/')[0]]} · ${b.split('/')[1]}<br/>${state.nodeWord}"])`); (classes[state.slot] ||= []).push(nid(b)); } } else if (bd.kind === 'later') continue; out.push(`  ${nid(b)} --> ${nid(id)}`); }
    for (const [c, ids] of Object.entries(classes)) out.push(`  class ${ids.join(',')} ${c}`);
    fs.writeFileSync(`${outputDirectory}/flow-${p}.txt`, out.join('\n') + '\n');
    console.log(`== ${p}: ${mine.length} deliverables, ${ext.size} outside`);
  }
}
