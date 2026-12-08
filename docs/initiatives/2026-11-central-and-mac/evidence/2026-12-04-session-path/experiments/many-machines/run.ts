import assert from "node:assert/strict";
import { appendFileSync,existsSync,mkdirSync,mkdtempSync,readFileSync,writeFileSync } from "node:fs";
import { loadavg } from "node:os";
import { join } from "node:path";

const root=import.meta.dirname,cell=process.argv[2]??"qualified";
const base=join(root,"native","runs");mkdirSync(base,{recursive:true});
const run=mkdtempSync(join(base,cell+"-")),loadStart=loadavg();
const tmux="/opt/homebrew/bin/tmux",socket="./tmux.sock",binary=join(root,"native","bin-two");
const pause=(ms:number)=>Bun.sleep(ms);
const quote=(x:string)=>"'"+x.replaceAll("'","'\\''")+"'";
function tm(...args:string[]){const r=Bun.spawnSync([tmux,"-S",socket,...args],{cwd:run});if(r.exitCode)throw Error(r.stderr.toString());return r.stdout.toString()}
function pane(){return tm("capture-pane","-p","-t","probe:0.0")}
function keys(...k:string[]){tm("send-keys","-t","probe:0.0",...k)}
function type(s:string){tm("send-keys","-l","-t","probe:0.0",s)}
function save(name:string,frame=pane()){writeFileSync(join(run,name+".txt"),frame);return frame}
function events():any[]{const f=join(run,"trace.jsonl");return existsSync(f)?readFileSync(f,"utf8").trim().split("\n").filter(l=>l.endsWith("}")).map(JSON.parse):[]}
let serial=0;
function issue(kind:string,fields:Record<string,unknown>={}){appendFileSync(join(run,"commands.jsonl"),JSON.stringify({kind,...fields})+"\n");return ++serial}
async function wait<T>(f:()=>T|undefined,label:string,timeout=7000):Promise<T>{
 const end=Date.now()+timeout;
 while(Date.now()<end){const v=f();if(v!==undefined)return v;await pause(8)}
 throw Error("timeout "+label);
}
async function paneWhen(test:(value:string)=>boolean,label:string,timeout=7000){
 return wait(()=>{const p=pane();return test(p)?p:undefined},label,timeout);
}
async function observe(){
 const n=issue("observe");return wait(()=>events().find(e=>e.kind==="observe"&&e.serial===n)?.value,"data observation");
}
async function untilState(test:(state:any)=>boolean,label:string){
 const end=Date.now()+8000;
 while(Date.now()<end){const state=await observe();if(test(state))return state;await pause(15)}
 throw Error("state timeout "+label);
}
function name(machine:string){return machine[0]!.toUpperCase()+machine.slice(1)}
function clickText(text:string){
 const search=text.toLowerCase(),lines=pane().split("\n");
 const y=lines.findIndex(line=>line.toLowerCase().includes(search));
 assert(y>=0,"visible button "+text);
 const x=lines[y]!.toLowerCase().indexOf(search)+1;
 tm("send-keys","-l","-t","probe:0.0",`\x1b[<0;${x+1};${y+1}M\x1b[<0;${x+1};${y+1}m`);
}
async function launch(){
 mkdirSync(join(run,"home"));mkdirSync(join(run,"tmp"));
 const argv=[binary,"--out",run,"--cell",cell].map(quote).join(" ");
 tm("-f","/dev/null","new-session","-d","-s","probe","-x","140","-y","42","exec /usr/bin/env -i HOME="+quote(join(run,"home"))+
 " TMPDIR="+quote(join(run,"tmp"))+" PATH=/usr/bin:/bin TERM=tmux-256color LANG=en_US.UTF-8 "+argv+" 2>>"+quote(join(run,"stderr")));
 tm("set-option","-t","probe","remain-on-exit","on");
 await paneWhen(p=>p.includes("ANSWER-ATLAS")&&p.includes("Atlas CURRENT"),"Atlas ready");
 save("00-Atlas");
}
async function kill(){
 const pid=Number(readFileSync(join(run,"pid"),"utf8"));assert.equal(Number(tm("display-message","-p","-t","probe","#{pane_pid}")),pid);
 process.kill(pid,"SIGKILL");
 const exit=await wait(()=>tm("display-message","-p","-t","probe","#{pane_dead}").trim()==="1"?tm("display-message","-p","-t","probe","#{pane_dead_signal}").trim():undefined,"fixture killed");
 assert.equal(exit,"kill");return exit;
}
async function list(label:string){
 const before=events().filter(e=>e.kind==="list").length;
 issue("dispatch",{id:"session.list"});
 const response=await wait(()=>events().filter(e=>e.kind==="list").slice(before).find(e=>!e.search),"list response");
 const frame=await paneWhen(p=>p.includes("Sessions")&&response.machines.every((m:string)=>p.includes("Fixture "+name(m))),"native session list");
 save(label,frame);
 const lines=frame.split("\n"),position=lines.findIndex(line=>line.includes("Sessions"));
 const visibleOrder=lines.slice(position+1).flatMap(line=>{
  const found=line.match(/Fixture (Atlas|Birch|Cedar)/g)??[];
  return found.map(marker=>marker.slice(8).toLowerCase());
 });
 traceList(label,response,visibleOrder);
 return {response,visibleOrder,frame};
}
function traceList(label:string,response:any,order:string[]){
 appendFileSync(join(run,"list-observations.jsonl"),JSON.stringify({label,response,visibleOrder:order})+"\n");
}
async function choose(machine:string,expectMachine=machine,offline=false){
 await list("list-before-"+machine+"-"+serial);
 const before=events().filter(e=>e.kind==="list").length;
 type(name(machine));
 const result=await wait(()=>events().filter(e=>e.kind==="list").slice(before).find(e=>e.search===machine&&e.machines.includes(machine)),"filtered session list");
 await paneWhen(p=>p.includes("Fixture "+name(machine))&&p.includes("Sessions"),"filtered target visible");
 save("list-filter-"+machine+"-"+serial);
 keys("Enter");
 const marker="ANSWER-"+expectMachine.toUpperCase();
 const frame=await paneWhen(p=>p.includes(marker)&&p.includes(name(expectMachine)+(offline?" OFFLINE":" CURRENT"))&&
  !p.includes("current directory ctrl+a")&&!p.includes("all projects ctrl+a"),"selected session "+expectMachine);
 save("opened-"+machine+"-"+serial,frame);
 const state=await untilState(s=>s.machine===expectMachine,"selected route owner");
 return {result,state,frame};
}
async function catalog(machine:string){
 const expected=cell==="shared-location"?"atlas":machine;
 const state=await untilState(s=>s.catalogs.find((c:any)=>c.machine===machine)?.models?.includes(name(expected)+" Model")&&
   s.catalogs.find((c:any)=>c.machine===machine)?.agents?.includes(name(expected)+" Agent"),"location catalogs");
 issue("dispatch",{id:"model.list"});
 const modelPane=await paneWhen(p=>p.includes(name(expected)+" Model")&&p.includes("Select model"),"native model picker");
 save("model-"+machine,modelPane);keys("Escape");await pause(60);
 issue("dispatch",{id:"agent.list"});
 const agentPane=await paneWhen(p=>p.includes(expected+"-agent")&&p.includes("Select agent"),"native agent picker");
 save("agent-"+machine,agentPane);keys("Escape");await pause(60);
 return {model:name(expected)+" Model",agent:name(expected)+" Agent",location:state.location,catalog:state.catalogs.find((x:any)=>x.machine===machine)};
}
async function prompt(machine:string,text:string){
 const before=events().filter(e=>e.kind==="effect").length;
 type(text);await paneWhen(p=>p.includes(text),"typed prompt "+text);
 keys("Enter");
 const effect=await wait(()=>events().filter(e=>e.kind==="effect").slice(before).find(e=>e.operation==="prompt"&&e.body.text===text),"prompt effect");
 assert.equal(effect.machine,machine);
 const state=await untilState(s=>s.rows.filter((row:any)=>row.text===text).length===1,"exact prompt row");
 save("prompt-"+machine+"-"+serial);
 return {effect,state};
}
async function interrupt(machine:string){
 await paneWhen(p=>p.includes("esc interrupt"),"running spinner");
 keys("Escape");await paneWhen(p=>p.includes("again to interrupt"),"native arm");keys("Escape");
 const effect=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="interrupt"&&e.machine===machine),"interrupt effect");
 const state=await untilState(s=>s.active==="idle","native idle");
 save("interrupt-"+machine);
 return {effect,state};
}
async function permission(machine:string){
 issue("permission",{machine});
 await paneWhen(p=>p.includes("Allow once")&&p.includes(machine+"-fixture-command"),"permission for "+machine);
 save("permission-before-"+machine);
 clickText("Allow once");
 const effect=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="permission"&&e.machine===machine),"permission effect");
 const state=await untilState(s=>s.permissions.length===0,"permission removed");
 save("permission-after-"+machine);
 return {effect,state};
}
async function scopedProjectFilter(){
 await list("list-all-before-filter");
 const mark=events().filter(e=>e.kind==="list").length;
 keys("C-a");
 const scoped=await wait(()=>events().filter(e=>e.kind==="list").slice(mark).find(e=>e.projectID==="prj_birch"),"project-scoped picker");
 assert.deepEqual(scoped.machines,["birch"]);save("list-birch-project-only");
 keys("C-a");
 await wait(()=>events().filter(e=>e.kind==="list").slice(mark).find(e=>!e.projectID&&e.machines.length===3),"all projects restored");
 keys("Escape");await pause(80);
 return scoped;
}
async function qualified(){
 const listing=await list("01-all-machines");
 assert.deepEqual(listing.response.machines,["atlas","birch","cedar"]);
 keys("Escape");await pause(60);
 const outcomes:any[]=[];
 for(const machine of ["atlas","birch","cedar"]){
  const opened=await choose(machine);
  const cat=await catalog(machine);
  if(machine==="birch")await scopedProjectFilter();
  const p=await prompt(machine,"PROMPT-"+machine.toUpperCase());
  const i=await interrupt(machine);
  const per=await permission(machine);
  outcomes.push({machine,opened:opened.state.route,catalog:cat,prompt:p.effect,interrupt:i.effect,permission:per.effect,family:per.state.family});
 }
 issue("saved-permissions");await wait(()=>events().find(e=>e.kind==="saved-permissions-ready"),"project saved permission lists");
 const final=await observe();
 for(const m of ["atlas","birch","cedar"]){
  const a=final.authority.find((row:any)=>row.machine===m);
  assert.deepEqual(a.actions.map((x:any)=>x.operation),["prompt","interrupt","permission"]);
  assert.equal(a.sessions[0].rows.filter((row:any)=>row.text===("PROMPT-"+m.toUpperCase())).length,1);
  assert(!a.sessions[0].rows.some((row:any)=>row.text?.startsWith("PROMPT-")&&row.text!==("PROMPT-"+m.toUpperCase())));
  assert.deepEqual(final.catalogs.find((c:any)=>c.machine===m).savedPermission,[m+"-saved"]);
 }
 // Send an actual generated request with a mismatched permission alias; must fail without effect.
 issue("permission",{machine:"atlas"});issue("wrong-permission");
 await wait(()=>events().find(e=>e.kind==="bad-permission-refused"),"wrong permission alias refused");
 const after=await observe();
 assert.equal(after.authority.find((m:any)=>m.machine==="atlas").actions.length,3);
 return {listing:listing.response,visibleOrder:listing.visibleOrder,outcomes,final,wrongPermissionRefused:true};
}
async function collision(){
 const listing=await list("01-raw-collision");
 keys("Escape");await pause(60);
 assert.equal(listing.response.ids[0]===listing.response.ids[1],true);
 const chosen=await choose("birch","atlas");
 const p=await prompt("atlas","PROMPT-INTENDED-BIRCH");
 assert.equal(p.effect.machine,"atlas");
 return {list:listing.response,visibleOrder:listing.visibleOrder,selected:"birch",actual:chosen.state.machine,crossEffect:p.effect};
}
async function clock(){
 const listing=await list("01-clock-skew");
 assert.equal(listing.response.machines[0],"birch");
 keys("Escape");
 return {expected:["atlas","birch","cedar"],actual:listing.response.machines,visibleOrder:listing.visibleOrder,ids:listing.response.ids};
}
async function sharedDirectory(){
 await choose("birch");
 const cat=await catalog("birch");
 assert.equal(cat.model,"Atlas Model");
 return {session:"birch",catalog:cat,crossCatalog:true};
}
async function offline(){
 await choose("birch");
 issue("offline",{machine:"birch"});
 await paneWhen(p=>p.includes("Birch OFFLINE")&&p.includes("ANSWER-BIRCH"),"cached B offline notice");
 save("01-offline-held");
 const listing=await list("02-list-offline");
 assert(listing.frame.includes("Fixture Birch [OFFLINE]"));keys("Escape");await pause(60);
 type("OFFLINE-DRAFT");await paneWhen(p=>p.includes("OFFLINE-DRAFT"),"offline draft");keys("Enter");
 await wait(()=>events().find(e=>e.kind==="offline-refused"&&e.machine==="birch"),"offline prompt refused");
 const restored=await untilState(s=>s.draft==="OFFLINE-DRAFT","offline draft restored");
 assert.equal(restored.authority.find((m:any)=>m.machine==="birch").actions.length,0);
 save("03-offline-refused");
 await choose("atlas");const a=await prompt("atlas","PROMPT-ATLAS-WHILE-B-OFFLINE");
 await choose("cedar");const c=await prompt("cedar","PROMPT-CEDAR-WHILE-B-OFFLINE");
 await choose("birch","birch",true);
 issue("online",{machine:"birch"});
 if(cell==="offline-refreshing"){
  await paneWhen(p=>p.includes("Birch REFRESHING")&&!p.includes("BIRCH-RECOVERED"),"B refreshing before replay");
  save("03b-refreshing");
  keys("Enter");
  await wait(()=>events().filter(e=>e.kind==="offline-refused"&&e.machine==="birch").length>=2?true:undefined,"refusal while refreshing");
  await untilState(s=>s.draft==="OFFLINE-DRAFT","refreshing draft restored");
 }
 await paneWhen(p=>p.includes("BIRCH-RECOVERED")&&p.includes("Birch CURRENT"),"B revalidated current");
 const after=await untilState(s=>s.rows.some((r:any)=>r.text==="BIRCH-RECOVERED")&&s.active==="running","B rows and active status");
 const current=save("04-B-current");
 assert(!current.includes("Fixture Birch [OFFLINE]")&&!current.includes("Fixture Birch [REFRESHING]"),"stale reachability decoration in tab/header");
 assert.equal(after.draft,"OFFLINE-DRAFT");
 const currentList=await list("05-list-current");
 assert(!currentList.frame.includes("Fixture Birch [OFFLINE]")&&!currentList.frame.includes("Fixture Birch [REFRESHING]"),"reopened picker retained stale reachability decoration");
 keys("Escape");
 return {offlineList:listing.response,offlineDraft:restored.draft,otherEffects:[a.effect,c.effect],recovered:after};
}
async function offlineUnguarded(){
 await choose("birch");
 issue("offline",{machine:"birch"});
 await paneWhen(p=>p.includes("Birch OFFLINE")&&p.includes("ANSWER-BIRCH"),"offline label");
 const p=await prompt("birch","PROMPT-B-UNGATED");
 assert.equal(p.state.authority.find((m:any)=>m.machine==="birch").reachable,false);
 assert.equal(p.state.authority.find((m:any)=>m.machine==="birch").actions.length,1);
 save("01-offline-false-acceptance");
 return {visiblePrompt:true,reachable:false,effect:p.effect};
}
async function rowClock(){
 await choose("birch");
 const before=await observe();
 await prompt("birch","PROMPT-REVERT-B");
 issue("revert",{text:"PROMPT-REVERT-B"});
 const stage=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="revert-stage"),"revert stage routed");
 const commit=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="revert-commit"),"revert commit routed");
 await wait(()=>events().find(e=>e.kind==="revert-returned"),"generated API returned");
 await pause(80);
 const after=await observe();save("03-after-revert");
 const authority=after.authority.find((m:any)=>m.machine==="birch").sessions.find((s:any)=>s.alias===after.route.sessionID);
 const expected=authority.rows.length;
 const actual=after.rows.length;
 assert.equal(expected,before.rows.length);
 if(cell==="row-clock")assert.notEqual(actual,expected);else assert.equal(actual,expected);
 return {expectedBefore:before.rows.map((r:any)=>r.id),expected,actual,stage,commit,retained:after.rows.map((r:any)=>r.text)};
}
async function late(){
 type("PROMPT-LATE-ATLAS");await paneWhen(p=>p.includes("PROMPT-LATE-ATLAS"),"typed A");keys("Enter");
 const dispatched=await wait(()=>events().find(e=>e.kind==="action-dispatch"&&e.suffix==="/prompt"),"A request bound");
 issue("switch",{machine:"birch"});
 await paneWhen(p=>p.includes("ANSWER-BIRCH"),"B focused before effect");
 const effect=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="prompt"&&e.body.text==="PROMPT-LATE-ATLAS"),"delayed effect");
 const b=cell==="focus-route-negative"?await untilState(s=>s.rows.some((r:any)=>r.text==="PROMPT-LATE-ATLAS"),"misrouted row applied to B"):await observe();save("02-B-after-A-action");
 if(cell==="focus-route-negative"){
  assert.equal(effect.machine,"birch");
  assert(b.rows.some((r:any)=>r.text==="PROMPT-LATE-ATLAS"));
 }else{
  assert.equal(effect.machine,"atlas");assert(!b.rows.some((r:any)=>r.text==="PROMPT-LATE-ATLAS"));
  issue("switch",{machine:"atlas"});
  await paneWhen(p=>p.includes("PROMPT-LATE-ATLAS"),"A prompt arrived on old owner");
  save("03-A-return");
 }
 return {dispatched,effect,focusedB:b.machine,crossed:effect.machine!=="atlas"};
}
async function newSession(){
 if(cell==="new-plugin"){
  issue("choose");
  await paneWhen(p=>p.includes("Choose fixture machine")&&p.includes("Cedar"),"plugin machine chooser");
  save("01-machine-choice");
  clickText("Cedar");
  const created=await wait(()=>events().find(e=>e.kind==="plugin-created"),"explicit C create");
  assert.equal(created.machine,"cedar");
  await paneWhen(p=>p.includes("Cedar CURRENT"),"C created session");
  const p=await prompt("cedar","PROMPT-PLUGIN-NEW");
  const create=events().find(e=>e.kind==="effect"&&e.operation==="create");
  return {chosen:created.machine,create,prompt:p.effect};
 }
 await choose("birch");
 issue("dispatch",{id:"session.new"});
 const home=await untilState(s=>s.route.type==="home","native new session Home");
 save("01-new-home");
 type("PROMPT-NEW-SESSION");await paneWhen(p=>p.includes("PROMPT-NEW-SESSION"),"new draft");keys("Enter");
 const create=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="create"),"native create");
 const expected=cell==="new-inherit"?"birch":"atlas";
 assert.equal(create.machine,expected);
 if(cell==="bad-create-rewrite"){
  const failure=await wait(()=>events().find(e=>e.kind==="unknown-session"&&e.alias===create.proposed&&
    (e.suffix==="/model"||e.suffix==="/prompt")),"rewritten result breaks outbound action alias");
  assert.notEqual(create.proposed,create.returned);
  await pause(80);save("02-bad-create");
  assert(!events().some(e=>e.kind==="effect"&&e.operation==="prompt"));
  return {homeLocation:home.location,create,failure};
 }
 const effect=await wait(()=>events().find(e=>e.kind==="effect"&&e.operation==="prompt"&&e.body.text==="PROMPT-NEW-SESSION"),"new prompt");
 assert.equal(effect.machine,expected);assert.equal(create.proposed,create.returned);
 const after=await untilState(s=>s.rows.some((r:any)=>r.text==="PROMPT-NEW-SESSION"),"new prompt displayed");
 save("02-new-created");
 return {from:"birch",homeLocation:home.location,create,prompt:effect,after:after.route};
}
async function modelPreference(){
 issue("dispatch",{id:"model.list"});
 await paneWhen(p=>p.includes("Select model")&&p.includes("Atlas Model"),"Atlas model picker");
 keys("C-f");await pause(80);save("01-Atlas-favorite");
 keys("Escape");await pause(60);
 await choose("birch");
 issue("dispatch",{id:"model.list"});
 const b=await paneWhen(p=>p.includes("Select model")&&p.includes("Birch Model"),"Birch model picker");
 save("02-Birch-models",b);
 const favoriteGroup=b.includes("Favorites")||b.includes("unfavorite");
 const line=b.split("\n").find(line=>line.includes("Birch Model")&&(line.includes("*")||line.includes("(Favorite)")));
 const shared=favoriteGroup||!!line;
 if(cell==="model-favorite-raw")assert(shared,"shared model identity should leak favorite");
 else assert(!shared,"qualified model identity should avoid B favorite");
 keys("Escape");await pause(60);
 const p=await prompt("birch","PROMPT-MODEL-PREF-B");
 const translation=events().filter(e=>e.kind==="model-translation").at(-1);
 return {sharedFavorite:shared,marker:line??null,body:p.effect.body,translation};
}
async function globalForms(){
 // Both location-scoped forms share the stock global owner sentinel.
 issue("global-forms");
 await wait(()=>events().find(e=>e.kind==="global-forms-sent"),"sent global forms");
 await pause(120);
 const state=await observe();
 save("01-global-form-Atlas");
 const a=state.catalogs.find((c:any)=>c.machine==="atlas")?.globalForms;
 const b=state.catalogs.find((c:any)=>c.machine==="birch")?.globalForms;
 if(cell==="global-form-raw"){assert.equal(a.length,1);assert.equal(b.length,0)}
 else {assert.equal(a.length,1);assert.equal(b.length,1)}
 return {atlas:a,birch:b,drop:cell==="global-form-raw"};
}
try{
 await launch();
 let result:any;
 if(cell==="qualified")result=await qualified();
 else if(cell==="raw-collision")result=await collision();
 else if(cell==="clock-raw")result=await clock();
 else if(cell==="shared-location")result=await sharedDirectory();
 else if(cell==="offline"||cell==="offline-held-only"||cell==="offline-refreshing")result=await offline();
 else if(cell==="offline-unguarded")result=await offlineUnguarded();
 else if(cell==="row-clock"||cell==="row-presentation")result=await rowClock();
 else if(cell==="late-action"||cell==="focus-route-negative")result=await late();
 else if(cell==="model-favorite-raw"||cell==="model-qualified")result=await modelPreference();
 else if(cell.startsWith("global-form"))result=await globalForms();
 else if(cell.startsWith("new-")||cell==="bad-create-rewrite")result=await newSession();
 else throw Error("unknown cell "+cell);
 const exit=await kill();
 const receipt={run,cell,result,exit,loadStart,loadEnd:loadavg()};
 writeFileSync(join(run,"receipt.json"),JSON.stringify(receipt,null,2)+"\n");
 console.log(JSON.stringify({run,cell,result:
  cell==="qualified"?{list:result.listing.machines,visibleOrder:result.visibleOrder,effects:result.outcomes.map((o:any)=>[o.machine,o.prompt.machine,o.interrupt.machine,o.permission.machine]),wrongPermissionRefused:result.wrongPermissionRefused}:
  cell==="offline"?{list:result.offlineList.machines,draft:result.recovered.draft,otherEffects:result.otherEffects.map((e:any)=>e.machine),recovered:result.recovered.machine}:
  result,loadStart:loadStart[0],loadEnd:loadavg()[0],exit}));
}catch(error){try{save("failed")}catch{};console.error(run,error);process.exitCode=1}
finally{try{tm("kill-session","-t","probe")}catch{}}
