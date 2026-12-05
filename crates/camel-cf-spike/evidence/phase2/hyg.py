import json, subprocess, sys, os, re, collections
root=os.getcwd()
def run(name, mode):
    args=["cargo","check","-p",name,"--message-format=json"]
    args += ["--lib","--bins"] if mode=="lib" else ["--all-targets"]
    p=subprocess.run(args,capture_output=True,text=True)
    need=collections.defaultdict(set); unk=[]
    for line in p.stdout.splitlines():
        try: m=json.loads(line)
        except: continue
        if m.get("reason")!="compiler-message": continue
        msg=m["message"]
        if msg["level"]!="error": continue
        files=[s["file_name"] for s in msg["spans"] if s.get("is_primary")]
        feats=set()
        def walk(x):
            for c in x.get("children",[]):
                texts=[c["message"]]+[sp.get("label") or "" for sp in c.get("spans",[])]
                for tx in texts:
                    mm=re.search(r"gated behind the `([a-z\-_]+)` feature",tx)
                    if mm: feats.add(mm.group(1))
                walk(c)
        walk(msg)
        t=msg["message"]
        if "rt-multi-thread" in t or "new_multi_thread" in t: feats.add("rt-multi-thread")
        if re.search(r"cannot find (macro )?`(select|join|try_join|pin|main|test|task_local)` in", t) or re.search(r"cannot find attribute `(main|test)`", t): feats.add("macros")
        if "macros" in t and "feature" in t: feats.add("macros")
        f=files[0] if files else None
        owner=None
        if f and f.startswith("crates/") or (f and f.startswith(("examples/","benchmarks/","scripts/"))):
            d=os.path.dirname(f)
            while d and not os.path.exists(os.path.join(d,"Cargo.toml")): d=os.path.dirname(d)
            owner=d
        if owner and feats: need[owner]|=feats
        else: unk.append((f,t[:140]))
    return p.returncode,need,unk,p.stderr
_names=None
def pkg_of(dirpath):
    global _names
    if _names is None:
        m=json.loads(subprocess.run(["cargo","metadata","--no-deps","--format-version","1"],capture_output=True,text=True).stdout)
        _names={os.path.dirname(p["manifest_path"]):p["name"] for p in m["packages"]}
    return _names[os.path.abspath(dirpath)]
def apply(dirpath,feats,dev):
    name=pkg_of(dirpath)
    a=["cargo","add","-p",name,"tokio","-F",",".join(sorted(feats))]
    if dev: a.insert(2,"--dev")
    r=subprocess.run(a,capture_output=True,text=True)
    return r.returncode,r.stderr[-200:]
name=sys.argv[1]
for mode in ("lib","all"):
    for it in range(5):
        rc,need,unk,err=run(name,mode)
        if rc==0: print(name,mode,"OK after",it); break
        if not need:
            print(name,mode,"UNRESOLVED",unk[:3],err[-300:]); break
        for d,f in need.items():
            print(name,mode,"add",d,sorted(f),apply(d,f,mode=="all"))
