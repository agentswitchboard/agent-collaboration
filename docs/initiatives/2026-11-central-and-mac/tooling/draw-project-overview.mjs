// Draws overview.html from project.generated.json. Run after `demistify project check --write`.
// Nothing here is typed by hand: milestones, deliverables, states and dependsOn all come from the generated data.
import fs from 'node:fs';
import path from 'node:path';
const root = process.argv[2]; const now = process.argv[3];
const j = JSON.parse(fs.readFileSync(path.join(root, 'project.generated.json'), 'utf8'));
const esc = s => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const lab = s => String(s).replace(/"/g, "'").replace(/[\[\]{}]/g, '');
const wrap = (s, w = 15) => { const o = []; let l = ''; for (const x of lab(s).split(' ')) { if ((l + ' ' + x).trim().length > w) { o.push(l.trim()); l = x; } else l += ' ' + x; } o.push(l.trim()); return o.join('<br/>'); };
const nid = s => s.replace(/[^A-Za-z0-9]/g, '_');
const ms = Object.keys(j.designs);
const dels = Object.values(j.deliverables);
const of = m => dels.filter(d => d.id.startsWith(m + '/'));
const slot = st => st === 'accepted' ? 'slot1' : (/progress|planned|verification|implemented/.test(st) ? 'slot2' : 'slot3');
const page = m => j.designs[m].firstPage;
const title = m => j.designs[m].title.split(':')[0];
let h = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Project overview</title>
<link rel="stylesheet" href="https://demistify.getagentstudio.dev/v1/theme.css">
<script type="module" src="https://demistify.getagentstudio.dev/v1/runtime.js"></script>
</head>
<body>
<ex-document id="content">
<p><a href="index.html">The project</a></p>
<h1>Project overview</h1>
<p>Drawn from the typed records (<code>project.generated.json</code>) on ${now}. The first section, the two focuses, is the Lead's list of what you chose on 24 November; its items point at your typed deliverables and take their state from them. Everything below it is drawn straight from the typed records: the areas, deliverables, their states and what each depends on come from <code>design.ts</code>, <code>design-delivery.ts</code> and the deliverable files. In the first picture, click a milestone to jump to it. Under each milestone, every deliverable links to its design.</p>
<ex-mermaid id="key" label="Colours"><script type="text/plain">
flowchart LR
  k1["Accepted"]
  k2["Planned or being built"]
  k3["Blocked"]
  class k1 slot1
  class k2 slot2
  class k3 slot3
</script></ex-mermaid>
<h2 id="milestones">The milestones, and which waits on which</h2>
<p>An arrow from A to B means a deliverable in B depends on a deliverable in A. No arrow means no dependency.</p>
<ex-mermaid id="milestones-pic" data-width="canvas" label="Milestones and the dependencies between them, from dependsOn; click a milestone to jump to it"><script type="text/plain">
flowchart TB
${ms.map(m => { const ds = of(m); const acc = ds.filter(d => d.state === 'accepted').length; return `  ${nid(m)}["${wrap(title(m), 16)}<br/>${acc} of ${ds.length} accepted"]`; }).join('\n')}
${[...new Set(dels.flatMap(d => d.dependsOn.filter(x => x.split('/')[0] !== d.id.split('/')[0]).map(x => `  ${nid(x.split('/')[0])} --> ${nid(d.id.split('/')[0])}`)))].join('\n')}
${ms.map(m => { const ds = of(m); const acc = ds.filter(d => d.state === 'accepted').length; return `  class ${nid(m)} ${acc === ds.length ? 'slot1' : (acc ? 'slot2' : 'slot3')}`; }).join('\n')}
</script></ex-mermaid>
`;
for (const m of ms) {
  const ds = of(m); const ext = [...new Set(ds.flatMap(d => d.dependsOn.filter(x => !x.startsWith(m + '/'))))];
  h += `
<h2 id="${nid(m)}">${esc(title(m))}</h2>
<p><ex-progress label="Deliverables accepted" value="${ds.filter(d => d.state === 'accepted').length}" max="${ds.length}"></ex-progress></p>
<p><a href="${esc(page(m))}">Open this milestone's design</a> · ${ds.filter(d => d.state === 'accepted').length} of ${ds.length} deliverables accepted${ext.length ? ` · needs from other milestones: ${ext.map(esc).join(', ')}` : ''}</p>
<ex-mermaid id="${nid(m)}-pic" data-width="canvas" label="${esc(title(m))}: deliverables and what each depends on"><script type="text/plain">
flowchart ${ds.length > 4 ? 'TB' : 'LR'}
${ds.map(d => `  ${nid(d.id)}["${d.id.split('/')[1]} · ${wrap(d.title)}<br/>(${d.state})"]`).join('\n')}
${ext.map(x => `  ${nid(x)}(["needs ${x}"])`).join('\n')}
${ds.flatMap(d => d.dependsOn.map(x => `  ${nid(x)} --> ${nid(d.id)}`)).join('\n')}
${ds.map(d => `  class ${nid(d.id)} ${slot(d.state)}`).join('\n')}
</script></ex-mermaid>
<div class="ex-table-scroll" data-width="canvas">
<table>
<thead><tr><th>Deliverable</th><th>State</th><th>Tasks done</th><th>Checks passed</th><th>Design</th></tr></thead>
<tbody>
${ds.map(d => { const tk = (d.implementation && d.implementation.tasks) || []; const ck = (d.verification && d.verification.checks) || []; const tone = d.state === "accepted" ? "done" : (/blocked/.test(d.state) ? "risk" : "note"); return `<tr><td>${d.id.split("/")[1]} · ${esc(d.title)}</td><td><ex-badge tone="${tone}">${esc(d.state.replace(/-/g, " "))}</ex-badge></td><td><ex-progress label="Tasks" value="${tk.filter(x => x.state === "completed").length}" max="${Math.max(tk.length, 1)}"></ex-progress></td><td><ex-progress label="Checks" value="${ck.filter(x => x.state === "passed").length}" max="${Math.max(ck.length, 1)}"></ex-progress></td><td><a href="${page(m)}#${d.id.split("/")[1]}">open</a></td></tr>`; }).join("\n")}
</tbody>
</table>
</div>
`;
}
h += `</ex-document>\n</body>\n</html>\n`;

// ---- the two focuses the owner chose (tooling/focuses.json); states of typed deliverables come from the generated data
const F = JSON.parse(fs.readFileSync(path.join(root, 'tooling', 'focuses.json'), 'utf8')).focuses;
const fslot = s => s === 'done' ? 'slot1' : (s === 'partly' ? 'slot2' : 'slot3');
const fword = s => s === 'done' ? 'done' : (s === 'partly' ? 'partly done' : 'not started');
const ftone = s => s === 'done' ? 'done' : (s === 'partly' ? 'note' : 'risk');
const typedLink = id => { if (!id) return '<strong>not in your typed files</strong>'; const m = id.split('/')[0]; const d = j.deliverables[id]; return `<a href="${page(m)}#${id.split('/')[1]}">${esc(id)}</a> (${esc(d.state.replace(/-/g, ' '))})`; };
const fpic = (fo, linkBase) => `<ex-mermaid id="${fo.id}-pic" data-width="canvas" label="${esc(fo.title)}: its items, with an arrow only where one cannot start before another"><script type="text/plain">
flowchart ${fo.items.length > 6 ? 'TB' : 'LR'}
${fo.items.map((it, i) => `  ${it.id}["${fo.id.slice(1)}.${i + 1} · ${wrap(it.title)}"]`).join('\n')}
${fo.items.flatMap(it => it.needs.map(n => `  ${n} --> ${it.id}`)).join('\n')}
${fo.items.map(it => `  class ${it.id} ${fslot(it.state)}`).join('\n')}
</script></ex-mermaid>`;
let fsec = `<h2 id="focuses">The two things being worked on now</h2>
<p>You chose these on 24 November 2026. Each has something you can check. The two run side by side; neither waits on the other. Click a focus for the detail of every item.</p>
<p><strong>For your review:</strong> <a href="one-way-doors.html">one-way doors, each with a default and a time</a> · <a href="work-logs.html">work logs for the pull requests of 24 November</a> · <a href="session-life.html">the life of a session</a>, with three decisions · <a href="big-rocks.html">the big rocks</a>.</p>
<p><strong>How far the typed files can be trusted today:</strong> <a href="audit.html">what you said, and where it is recorded</a>. Five of twelve decisions about the system are missing from them, and this week's work is recorded against no deliverable.</p>
`;
for (const fo of F) {
  const done = fo.items.filter(i => i.state === 'done').length;
  fsec += `<h3 id="${fo.id}"><a href="${fo.page}">${esc(fo.title)}</a></h3>
<p><strong>What you check:</strong> ${esc(fo.check)}</p>
<p><ex-progress label="Items done" value="${done}" max="${fo.items.length}"></ex-progress></p>
${fpic(fo)}
<div class="ex-table-scroll" data-width="canvas">
<table>
<thead><tr><th></th><th>Item</th><th>Stands</th><th>In your typed files</th><th>Detail</th></tr></thead>
<tbody>
${fo.items.map((it, i) => `<tr id="${it.id}"><td>${fo.id.slice(1)}.${i + 1}</td><td>${esc(it.title)}</td><td><ex-badge tone="${ftone(it.state)}">${fword(it.state)}</ex-badge></td><td>${typedLink(it.typed)}</td><td><a href="${fo.page}#${it.id}">open</a></td></tr>`).join('\n')}
</tbody>
</table>
</div>
`;
  // the focus detail page
  let d = h.slice(0, h.indexOf('<ex-document id="content">')).replace('<title>Project overview</title>', '<title>' + esc(fo.title) + '</title>') + `<ex-document id="content">
<p><a href="overview.html">Project overview</a> · <a href="index.html">The project</a></p>
<h1>${esc(fo.title)}</h1>
<p>Chosen by you on 24 November 2026. Written by the Lead on ${now}. Each item says what it is, the decision of yours it comes from, where it stands, what will be done, and how you check it. Where an item is not in your typed files it says so; nothing has been added to them for this page.</p>
<ex-callout title="What you check" tone="tldr"><p>${esc(fo.check)}</p></ex-callout>
<h2 id="order">The items and their order</h2>
<p>An arrow means the next item cannot start before the one it comes from. No arrow means they can be worked at the same time.</p>
${fpic(fo)}
<ex-mermaid id="key" label="Colours"><script type="text/plain">
flowchart LR
  k1["Done"]
  k2["Partly done"]
  k3["Not started"]
  class k1 slot1
  class k2 slot2
  class k3 slot3
</script></ex-mermaid>
`;
  fo.items.forEach((it, i) => {
    d += `<h2 id="${it.id}">${fo.id.slice(1)}.${i + 1} · ${esc(it.title)}</h2>
<p><ex-badge tone="${ftone(it.state)}">${fword(it.state)}</ex-badge></p>
<p>${esc(it.what)}</p>
<div class="ex-table-scroll">
<table>
<tbody>
<tr><th scope="row">Your decision</th><td>${esc(it.decision)} <a href="${it.decisionHref}">open</a></td></tr>
<tr><th scope="row">In your typed files</th><td>${typedLink(it.typed)}</td></tr>
<tr><th scope="row">Where it stands</th><td>${esc(it.stands)}</td></tr>
<tr><th scope="row">Needs first</th><td>${it.needs.length ? it.needs.map(n => { const k = fo.items.findIndex(x => x.id === n); return `<a href="#${n}">${fo.id.slice(1)}.${k + 1} ${esc(fo.items[k].title)}</a>`; }).join(', ') : 'nothing'}</td></tr>
<tr><th scope="row">What will be done</th><td><ul>${it.todo.map(x => '<li>' + esc(x) + '</li>').join('')}</ul></td></tr>
<tr><th scope="row">How you check it</th><td>${esc(it.youCheck)}</td></tr>
</tbody>
</table>
</div>
`;
  });
  d += `<h2 id="questions">Waiting on your word</h2>
<ul>
${fo.questions.map(q => '<li>' + esc(q) + '</li>').join('\n')}
</ul>
</ex-document>
</body>
</html>
`;
  fs.writeFileSync(path.join(root, fo.page), d);
}
h = h.replace('<ex-mermaid id="key" label="Colours">', fsec + '\n<h2 id="areas">Your typed project: the nine areas and every deliverable</h2>\n<ex-mermaid id="key" label="Colours">');

fs.writeFileSync(path.join(root, 'overview.html'), h);
console.log(ms.length, 'milestones', dels.length, 'deliverables');
