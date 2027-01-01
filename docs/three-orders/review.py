"""Independent evaluator for the two three-handed ICM regression spots.

Input is the public library's recorded strategy and action-value matrices.
The audit neither builds nor solves a game. It compares every active action
to fold, conditioning on compatible hands and every opponent action.
"""
import argparse, csv, functools, hashlib, itertools, json, math, os, shutil, struct, subprocess, sys
from pathlib import Path
from fractions import Fraction as Q
HERE=Path(__file__).resolve().parent
R="AKQJT98765432"
H=[a+b if a==b else a+b+"s" if i<j else b+a+"o" for i,a in enumerate(R) for j,b in enumerate(R)]
C=[6 if len(h)==2 else 4 if h.endswith("s") else 12 for h in H]
DEN=1326*1225*1128*1370754
ROLES=("BTN","SB","BB")
NODES=("", "J", "JC", "JF", "F", "FJ")
LEAVES=("JCC","JCF","JFC","JFF","FJC","FJF","FF")
ORDERS=[xyz for xyz in itertools.product(range(3),repeat=3) if set(xyz)==set(range(1+max(xyz)))]
LAW_HASH="923a07db66d146c3b0a173247e35facf92a20e2bb4ca136d72172b24e2ef2e97"
# Stacks BEFORE forced posts, ante debits, payouts, all in seat order.
# Stakes and pools below are in 1/8 big blind. Indices 0,1,2 are BTN,SB,BB.
CASES={
 "T005":((33,23,32),(1,1,1),(369,123,88)),
 "T008":((33,36,27),(0,0,8),(347,67,40))}
# Explicit chips left after all returns and pots including dead money.
POTS={
 "T005":{
  "JCC":((1,0,0), [(69,(0,1,2)),(18,(0,2))]),
  "JCF":((10,0,23),[(55,(0,1))]),
  "JFC":((1,18,0), [(69,(0,2))]),
  "JFF":((24,18,23),[(23,(0,))]),
  "FJC":((32,0,9),[(47,(1,2))]),
  "FJF":((32,14,23),[(19,(1,))]),
  "FF": ((32,18,27),[(11,(2,))])},
 "T008":{
  "JCC":((0,3,0),[(65,(0,1,2)),(28,(0,1))]),
  "JCF":((0,3,11),[(82,(0,1))]),
  "JFC":((14,32,0),[(50,(0,2))]),
  "JFF":((25,32,11),[(28,(0,))]),
  "FJC":((33,17,0),[(46,(1,2))]),
  "FJF":((33,28,11),[(24,(1,))]),
  "FF": ((33,32,15),[(16,(2,))])}}
def close(a,b,tol=2e-10):
    if not (math.isfinite(a+b) and abs(a-b)<=tol):raise ValueError((a,b,tol))

def menu(key):
    # Derive posted amounts and pot layers from scratch. Compare all
    # 14 leaves against the explicit ledger before using it as a reference.
    gross,ante,_=CASES[key];caps=[u-v for u,v in zip(gross,ante)]
    found={}
    for path in LEAVES:
        paid=[0,4,8];live=[0,1,2]
        for seat,action in enumerate(path):
            j=path[:seat];to=min(caps[seat],max(caps[s]for s in live if s!=seat)) if "J" not in j else min(caps[seat],max(paid))
            label="jam" if "J" not in j else "call"
            node=(ROLES[seat],sum(paid)+sum(ante),label,to)
            if j in found:assert node==found[j]
            found[j]=node
            if action=="F":live.remove(seat)
            else:assert action==label[0].upper();paid[seat]=to
        cap=sorted(paid)[1];net=[min(q,cap) for q in paid]
        behind=tuple(c-s for c,s in zip(caps,net))
        # Allocate each eighth to its eligible seats. The first increment
        # of the live bet receives all ante money, even from a folded player.
        pools={tuple(live):sum(ante)}
        for e in range(1,cap+1):
            eligible=tuple(i for i in live if net[i]>=e)
            assert eligible
            pools[eligible]=pools.get(eligible,0)+sum(x>=e for x in net)
        assert (behind,[(v,t)for t,v in pools.items()])==POTS[key][path],(key,path,behind,pools)
    return found

@functools.lru_cache(None)
def prizes(key,stacks):
    gross,_,pay=CASES[key];alive=[i for i in range(3) if stacks[i]]
    assert min(stacks)>=0 and sum(stacks)==sum(gross)
    bust=tuple(sorted((i for i in range(3) if i not in alive),key=gross.__getitem__,reverse=True))
    assert len(set(gross))==3
    res=[Q(0)]*3
    for finish in itertools.permutations(alive):
        chance=Q(1);remaining=Q(sum(gross))
        for seat in finish:
            chance*=stacks[seat]/remaining
            remaining-=stacks[seat]
        for i,v in zip(finish+bust,pay):res[i]+=chance*v
    assert sum(res)==sum(pay)
    return res

@functools.lru_cache(None)
def values(key,leaf):
    start=prizes(key,CASES[key][0])
    left,pools=POTS[key][leaf];out=[]
    for rank in ORDERS:
        final=list(map(Q,left))
        for amount,eligible in pools:
            winners=[i for i in eligible if all(rank[i]<=rank[j]for j in eligible)]
            for i in winners:final[i]+=Q(amount,len(winners))
        out.append(tuple(float(v-w)for v,w in zip(prizes(key,tuple(final)),start)))
    return out

@functools.lru_cache(None)
def deck():
    cards=[[]for _ in H]
    for x,y in itertools.combinations(range(52),2):
        a,b=sorted((x%13,y%13));h=13*a+b if x//13==y//13 else 13*b+a
        cards[h].append((x,y))
    assert list(map(len,cards))==C
    return cards

def direct_mass(policy,path):
    # Physical two-card assignments. Hold a representative of hero's class
    # fixed, then remove overlapping opponent holdings by inclusion/exclusion.
    if not path:return [x/1326 for x in C]
    aa=[x[path[0]=="F"]for x in policy[""]]
    bb=[x[path[1]=="F"]for x in policy[path[0]]] if len(path)==2 else [1]*169
    a,b=[],[]
    for w,l in [(aa,a),(bb,b)]:
        den=max(v.as_integer_ratio()[1] for v in w)
        l.extend(int(v*den) for v in w);l.append(den)
    cards=deck()
    flat=[(x,y,a[h],b[h]) for h,row in enumerate(cards) for x,y in row]
    prob=[]
    for h,group in enumerate(cards):
        c,d=group[0];total=0;by=[0]*52;z=0
        allowed=[t for t in flat if c not in t[:2] and d not in t[:2]]
        for x,y,_,v in allowed:total+=v;by[x]+=v;by[y]+=v
        for x,y,u,v in allowed:z+=u*(total-by[x]-by[y]+v)
        assert z>=0
        prob.append(z*len(group)/(1326*1225*1128*a[-1]*b[-1]))
    return prob

def parse(row,ids):
    key=row["id"];cfg=row["cfg"];gross,ante,pay=CASES[key]
    assert tuple(cfg["positions"])==ROLES and tuple(cfg["posts"])==(0,0.5,1)
    assert tuple(8*(cfg.get("ante",0)+(cfg.get("bb_ante",0) if i==2 else 0))for i in range(3))==ante
    assert tuple(8*v+a for v,a in zip(cfg["stacks"],ante))==gross
    assert tuple(cfg["icm"]["payouts"])==pay and not cfg["icm"].get("bounties")
    assert not cfg["icm"].get("field") and not cfg["icm"].get("field_groups")
    usd=sum(pay)*8/sum(gross)
    meta=menu(key);pol={};reported={}
    available=len(row["nodes"]);assert available in (3,6)
    for path,v in zip(NODES,row["nodes"]):
        role,pot,label,to=meta[path]
        assert role==v["seat"] and v["pot"]*8==pot
        f,m=v["actions"]
        assert (f["kind"],f["to"],m["kind"],8*m["to"])==("fold",0,label,to)
        s=v["strategy"];ev=v["ev"];assert len(s)==len(ev)==338
        pol[path]=[];reported[path]=[]
        for h in ids:
            x,y=s[h+169],s[h]
            assert min(x,y)>=0 and abs(x+y-1)<2e-7
            pol[path].append((x/(x+y),y/(x+y)))
            reported[path].append(tuple(t*usd if t is not None else None for t in (ev[h+169],ev[h])))
    for path in NODES[available:]:pol[path]=[(0.5,0.5)]*169
    return pol,reported

def integrate(batch,law):
    packed=bytearray(struct.pack("<i",len(batch)))
    for _,_,p,_ in batch:
        for path in NODES:
            for a in range(2):packed.extend(struct.pack("<169d",*(z[a] for z in p[path])))
        packed.extend(struct.pack("<169d",*([1]*169)))
    packed.extend(law)
    exe=HERE/("mass.exe"if os.name=="nt"else"mass")
    if not exe.exists() or exe.stat().st_mtime<(HERE/"mass.cpp").stat().st_mtime:
        compiler=os.environ.get("CXX","g++")
        if not shutil.which(compiler):raise SystemExit("Set CXX or build mass.cpp with a C++17 compiler first.")
        subprocess.run([compiler,"-std=c++17","-O3","-ffp-contract=off","mass.cpp","-o",exe.name],cwd=HERE,check=True)
    out=subprocess.run([exe],input=packed,stdout=subprocess.PIPE,check=True).stdout
    assert len(out)==len(batch)*7*3*169*13*8
    raw=struct.iter_unpack("<13d",out)
    for record in batch:
        yield record,{l:[[next(raw) for _ in H] for _ in range(3)] for l in LEAVES}

def review(row,pol,reported,weights,tag,sequence):
    key=row["id"];iteration=row.get("iterations",row.get("iteration",0));meta=dict(file=tag,id=key,rounds=iteration,row=sequence)
    partial=len(reported)<6
    gain=[0.0]*3;money=[0.0]*3
    mass={};cash={};behind=0;walk=0;overall=[0.]*13
    for leaf in LEAVES:
        util=values(key,leaf);own=[];rank_mass=[]
        mass[leaf]=[];cash[leaf]=[]
        for seat in range(3):
            grid=weights[leaf][seat]
            p=[v[leaf[seat]=="F"]for v in pol[leaf[:seat]]] if seat<len(leaf) else [1]*169
            w=[math.fsum(r)/DEN for r in grid]
            v=[math.fsum(x*y[seat] for x,y in zip(r,util))/DEN for r in grid]
            mass[leaf].append(w);cash[leaf].append(v)
            actual=math.fsum(i*j for i,j in zip(p,v))
            money[seat]+=actual
            if seat>=len(leaf):behind+=actual
            rank_mass.append([math.fsum(i*r[j] for i,r in zip(p,grid))/DEN for j in range(13)])
        for i in range(1,3):
            for x,y in zip(rank_mass[0],rank_mass[i]):close(x,y,1e-12)
        walk+=math.fsum(rank_mass[0])
        for o,m in enumerate(rank_mass[0]):overall[o]+=m
    close(walk,1.,2e-12);close(math.fsum(money),0.,2e-10)
    for i,ri in enumerate(ORDERS):
        for j,rj in enumerate(ORDERS):
            if sorted(ri)==sorted(rj):close(overall[i],overall[j],1e-12)
    cost=behind;best=behind
    summary=[];hands=[];worst=0;masserr=0
    for path in (NODES if not partial else ("JC",)):
        seat=len(path);action="C" if "J" in path else "J"
        direct=direct_mass(pol,path)
        d=[];numer=[];optimal=[];different=[];loss=[];abs_error=[];pure_error=[];missing=blocked=0
        for h,(x,y) in enumerate(pol[path]):
            cond=[];reach=[]
            for a in (action,"F"):
                paths=[leaf for leaf in LEAVES if leaf.startswith(path+a)]
                w=math.fsum(mass[leaf][seat][h] for leaf in paths)
                v=math.fsum(cash[leaf][seat][h] for leaf in paths)
                reach.append(w);cond.append(v/w if w>0 else None)
                masserr=max(masserr,abs(w-direct[h]))
                close(w,direct[h],1e-14)
            w=reach[0];close(w,reach[1],1e-14)
            if w<=0:
                blocked+=1;continue
            u,f=cond;delta=u-f
            cost+=w*(x*u+y*f);best+=w*max(u,f)
            published=reported[path][h]
            err=flip=adv=None
            if None not in published:
                adv=published[0]-published[1]
                err=adv-delta
                pure_error.extend(abs(a-b)for a,b in zip(cond,published))
                flip=adv*delta<0 and min(abs(adv),abs(delta))>1.e-6
                if flip:different.append(H[h])
                abs_error.append(abs(err))
            else:missing+=1
            g=w*(y*delta if delta>0 else -x*delta)
            assert g>=0
            gain[seat]+=g
            numer.append(x*w);optimal.append(w if delta>0 else 0)
            d.append(w);loss.append(g)
            hands.append(dict(**meta,path=path or "root",seat=ROLES[seat],hand=H[h],probability=w,active_pct=x*100,
                external_active=u,external_fold=f,reported_active=published[0],reported_fold=published[1],
                external_delta=delta,reported_delta=adv,delta_error=err,opposite=flip,gain_per_deal=g))
        total=math.fsum(d)
        summary.append(dict(**meta,path=path or "root",seat=ROLES[seat],available=len(d),blocked=blocked,missing=missing,
             probability=total,played_pct=100*math.fsum(numer)/total if total else None,
             best_pct=100*math.fsum(optimal)/total if total else None,gain_per_deal=math.fsum(loss),opposite=len(different),
             max_delta_error=max(abs_error,default=0),max_action_error=max(pure_error,default=0),different=" ".join(different)))
        worst=max(worst,max(abs_error,default=0))
    if not partial:
        close(cost,0.,2e-10);close(best-cost,sum(gain))
    totals=dict(**meta,scope="JC" if partial else "all",positions=sum(t["available"]for t in summary),
        missing=sum(t["missing"]for t in summary),opposite=sum(t["opposite"]for t in summary),
        max_delta_error=worst,max_action_error=max(t["max_action_error"]for t in summary),
        max_reach_error=masserr,balance=abs(sum(money)),gain_btn=gain[0],gain_sb=gain[1],gain_bb=gain[2],
        mean_gain=sum(gain)/3 if not partial else None)
    if row.get("gaps") and not partial:
        totals["reported_mean_gap_usd"]=sum(row["gaps"])*8*sum(CASES[key][2])/sum(CASES[key][0])/3
    if not partial:totals.update(table_btn=money[0],table_sb=money[1],table_bb=money[2])
    return totals,summary,hands


def self_test(law):
    """Known probabilities and independent pot values, no solver inputs."""
    jobs=[]
    for name in CASES:
        menu(name)
        policy={p:[(0.5,0.5)]*169 for p in NODES}
        unknown={p:[(None,None)]*169 for p in NODES}
        jobs.append((name,0,policy,unknown))
    for (name,_,policy,unknown),grid in integrate(jobs,law):
        total,nodes,hands=review({"id":name},policy,unknown,grid,"test",0)
        assert total["positions"]==1014
        for n in nodes:
            path=n["path"] if n["path"]!="root" else ""
            close(n["probability"],0.5**len(path))
            close(n["played_pct"],50.)
        for h in hands:
            path=h["path"] if h["path"]!="root" else ""
            close(h["probability"],0.5**len(path)*C[H.index(h["hand"])]/1326,1e-14)
        # Uniform play is independent of the cards. Unconditional orders
        # must have equal masses for every permutation of the three seats.
        for seat in (0,1,2):
            for leaf in LEAVES:
                factor=0.25 if len(leaf)==3 or seat==2 else 0.5
                values_by_order=[sum(h[t] for h in grid[leaf][seat]) for t in range(13)]
                close(sum(values_by_order)/(factor*DEN),1.0,1e-11)
                for j,order in enumerate(ORDERS):
                    for i,other in enumerate(ORDERS):
                        if sorted(order)==sorted(other):
                            close((values_by_order[i]-values_by_order[j])/DEN,0.,1e-12)
        for h in range(169):
            # All 13 orders add to the number of complete deals for this class.
            for seat in range(3):
                integer_count=sum(grid["JCC"][seat][h])*4
                assert integer_count==C[h]*1225*1128*1370754
        print(name,"OK: 1,014 action values, 7 terminal paths, 13 orders.")
    print("Both independent pot ledgers, all class masses and cash balances passed.")

def validate_replay(batch):
    # A replay can re-normalize the serialized single-precision probabilities.
    # Check all decisions against the same saved iteration before comparing prices.
    by_key={(name,r["id"],r.get("iterations",r.get("iteration"))):p
            for name,j,p,(r,_) in batch}
    for (name,k,it),p in by_key.items():
        if name!="fixed" or ("base",k,it) not in by_key:continue
        original=by_key["base",k,it]
        shift=max(abs(y-x)for key in NODES for v,u in zip(p[key],original[key])
            for x,y in zip(v,u))
        print(k,"replay: maximum strategy shift",format(shift,".9g"))
        if shift>2e-7:raise ValueError("fixed and base strategies differ")

def main():
    if not __debug__:raise SystemExit("Please run without Python -O, which disables checks.")
    if sys.byteorder!="little":raise SystemExit("The counter reader needs a little-endian machine.")
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files",type=Path,nargs="*",help="JSON captures, default base.json fixed.json exact.json")
    parser.add_argument("--law",type=Path,default=Path("cache/preflop_order3.bin"))
    parser.add_argument("--tag",default="audit",help="prefix for the three CSV files beside review.py")
    parser.add_argument("--rounds",type=int,help="select one checkpoint")
    parser.add_argument("--self-test",action="store_true",help="check the counter table and evaluator without captures")
    args=parser.parse_args()
    if not args.tag or not all(c.isalnum() or c in '-_' for c in args.tag):
        raise SystemExit("Choose an alphanumeric --tag, optionally with - or _")
    raw=args.law.read_bytes()
    if len(raw)!=42577868 or raw[:8]!=b"GTO3ORD1" or hashlib.sha256(raw).hexdigest()!=LAW_HASH:
        raise SystemExit("Expected the original preflop_order3.bin data file.")
    law=raw[8:]
    if args.self_test:
        self_test(law);return
    batch=[]
    for src in args.files or [Path(x+".json") for x in ("base","fixed","exact")]:
        d=json.loads(src.read_text("utf-8-sig"))
        ids=[d["classes"].index(h)for h in H]
        assert len(d["classes"])==len(set(ids))==169
        for j,row in enumerate(d["records"]):
            if row["id"] not in CASES:continue
            if args.rounds is not None and row.get("iterations",row.get("iteration"))!=args.rounds:continue
            if len(row["nodes"])!=6:raise ValueError("Each three-player spot requires all six decisions")
            pol,r=parse(row,ids);batch.append((src.stem,j,pol,(row,r)))
    if not batch:raise SystemExit("No matching three-player captures")
    validate_replay(batch)
    reports=[[],[],[]]
    for i in range(0,len(batch),6):
        for (tag,seq,pol,(row,r)),grid in integrate(batch[i:i+6],law):
            results=review(row,pol,r,grid,tag,seq)
            print(json.dumps(results[0]),flush=True)
            for dst,obj in zip(reports,results):
                if isinstance(obj,list):dst.extend(obj)
                else:dst.append(obj)
    for dst,name in zip(reports,("totals","nodes","hands")):
        fields=list(dict.fromkeys(k for r in dst for k in r))
        with (HERE/(args.tag+"-"+name+".csv")).open("w",encoding="utf-8",newline="")as f:
            w=csv.DictWriter(f,fieldnames=fields);w.writeheader();w.writerows(dst)

if __name__=="__main__":main()

