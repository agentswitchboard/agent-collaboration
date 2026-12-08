import csv, os, re, sys, glob
r=sys.argv[1]
links=["phone","worse"]; stacks=[("quinn","cubic"),("quinn","bbr"),("quiche","cubic"),("quiche","bbr2")]; seeds=[29,83,181]
targets=["open-window","live-before-pages","read-three","ten-second-outage","recover-wake-cut","resume-partial-page","page-before-focus","focus-B-existing-stream","focus-A-existing-stream","interrupt-retry","migration-page-started","address-change","second-device-window","second-device-prompt","second-device-page","second-device-first-live","independent-device-focus","migrated-page-result","home-demand-fence","home-full-coverage","return-to-bottom","shared-action-log"]
alts=["migrated-page-finish","retry-on-existing-association","migration-fresh-page"]
modes=["baseline","no-loss","small-preview","newest-first","first-window","larger-flight","held-window","checked-focus","no-waveform","short-window","quiet-resume","renew-page","quiet-read"]
def load(p):
    rc=open(p+".receipt").read()
    m=re.search(r"^exit=(\d+)$",rc,re.M)
    if not m or m.group(1)!="0": return None
    rows={}
    for row in csv.DictReader(open(p+".csv")): rows[row["step"]]=row
    return rows
def tgt(rows,step):
    if step=="migrated-page-result": return "ok" if any(rows.get(a,{}).get("result")=="ok" for a in alts) else "miss"
    return rows.get(step,{}).get("result","not reached")
def first(rows):
    for t in targets:
        if tgt(rows,t)!="ok": return t
    return "none"
print("mode link entire open read resume focus | first misses")
base={}
for mode in modes:
    for link in links:
        n=dict(e=0,o=0,rd=0,rs=0,f=0); fm={}; err=0
        for eng,cc in stacks:
            for s in seeds:
                rows=load(f"{r}/results/journey/{eng}-{cc}-{link}-{mode}-{s}")
                if rows is None: err+=1; fm["adapter error"]=fm.get("adapter error",0)+1; continue
                f=first(rows); fm[f]=fm.get(f,0)+1
                if mode=="baseline": base[(link,eng,cc,s)]=(f,rows)
                n["e"]+= f=="none"
                n["o"]+= tgt(rows,"open-window")=="ok"; n["rd"]+=tgt(rows,"read-three")=="ok"; n["rs"]+=tgt(rows,"resume-partial-page")=="ok"; n["f"]+=tgt(rows,"focus-B-existing-stream")=="ok"
        print(mode,link,n["e"],n["o"],n["rd"],n["rs"],n["f"],"|",fm)
print()
# cold-open first misses on worse: compare 4000 ms deadline with every isolated controller at same seed
print("worse-phone baseline first misses and isolated open times at the same seed (ms):")
for (link,eng,cc,s),(f,rows) in sorted(base.items()):
    if link!="worse": continue
    iso=[]
    if f=="open-window":
        for e2,c2 in stacks:
            p=f"{r}/results/oracle/{e2}-{c2}-worse-open-{s}-0-loss.csv"
            if os.path.exists(p):
                row=list(csv.DictReader(open(p)))
                iso.append((e2+"/"+c2, row[0]["elapsed_ms"], row[0]["complete"]) if row else (e2+"/"+c2,"-","-"))
    row=rows.get(f,{}) if f!="none" else {}
    print(eng,cc,s,"first miss:",f, "waited", (int(row["end_ms"])-int(row["start_ms"])) if row else "", iso)
