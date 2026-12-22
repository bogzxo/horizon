# Task-owned helper (outside the repository). Crosswalk of the executed C# check assertion names (stdout of the overlay run)
# against the pass labels of a Rust gallery2d report.json. Candidate matching only: a person reads the low scores.
import json,re,sys,difflib,collections
cs_log=sys.argv[1]; rs_json=sys.argv[2]; out=sys.argv[3]
STOP=set('a an the of and or to in on is are it its it\'s as at by for with from that this then be was were has have had does do not no any all each one two their them they his her'.split())
def toks(s):
    s=s.lower(); s=re.sub(r"[^a-z0-9. ]"," ",s)
    out=[]
    for w in s.split():
        if w in STOP: continue
        w=re.sub(r"(ing|ed|es|s)$","",w) if len(w)>4 else w
        out.append(w)
    return out
def score(a,b):
    ta,tb=set(toks(a)),set(toks(b))
    if not ta or not tb: return 0
    j=len(ta&tb)/len(ta|tb); c=len(ta&tb)/min(len(ta),len(tb))
    r=difflib.SequenceMatcher(None,' '.join(toks(a)),' '.join(toks(b))).ratio()
    return max(0.5*j+0.5*r, 0.8*c if len(ta&tb)>=3 else 0)
# C# blocks
blocks=collections.OrderedDict(); cur=[]
for line in open(cs_log,encoding='utf-8',errors='replace'):
    line=line.rstrip('\n')
    m=re.match(r"\[Checks\] (check-[a-z0-9-]+), (\d+) of (\d+) held",line)
    if m: blocks[m.group(1)]=cur; cur=[]; continue
    m=re.match(r"\[(.+?)\] (pass|FAIL): (.*)$",line)
    if m: cur.append((m.group(1),m.group(3)))
rs=json.load(open(rs_json,encoding='utf-8-sig'))
rsby={c['id']:c for c in rs['checks']}
res={}
for cid,labels in blocks.items():
    r=rsby.get(cid)
    rl=[p.split(': ',1)[1] if ': ' in p else p for p in (r['passes'] if r else [])]
    rows=[]
    for t,n in labels:
        best=max(((score(n,x),i) for i,x in enumerate(rl)),default=(0,-1))
        rows.append({'title':t,'name':n,'score':round(best[0],2),'rust':rl[best[1]] if best[1]>=0 else None})
    used=set()
    for row in rows:
        if row['rust'] is not None and row['score']>=0.5: used.add(row['rust'])
    res[cid]={'csharpCount':len(labels),'rustCount':len(rl),'rustSkips':(r or {}).get('skips',[]),'rows':rows,'rustUnmatched':[x for x in rl if x not in used]}
json.dump(res,open(out,'w'),indent=1)
for cid,v in res.items():
    low=[x for x in v['rows'] if x['score']<0.5]
    print(f"{cid}: C# {v['csharpCount']} Rust {v['rustCount']} (skips {len(v['rustSkips'])}); C# labels with no Rust label >=0.5: {len(low)}; Rust labels not matched by any C# label: {len(v['rustUnmatched'])}")
