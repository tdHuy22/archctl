"""Gói nhiều crate root, file đặt nhiều chỗ, cfg(test), mod viết lồng trùng tên. rustc làm chuẩn."""
import re,random,os,shutil,subprocess,json,sys,collections,itertools
from concurrent.futures import ThreadPoolExecutor
S=os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),'target','rust-gate')
BASE,NEW=map(os.path.abspath,(os.environ['BASE'],os.environ['NEW'])); G=S+'/w/gen2'
ROOTS=['src/lib.rs','src/main.rs','src/bin/x/main.rs','src/bin/y.rs','tests/it.rs','tests/deep/main.rs','examples/e/main.rs']
CF=['x','y','test','any(x, y)','not(x)','all(x, y)']
def neg(c): return c[4:-1] if c.startswith('not(') else f'not({c})'
def gen(seed):
    r=random.Random(seed); L=collections.defaultdict(list); uses=[]; n=itertools.count()
    roots=r.sample(ROOTS[1:],r.randint(1,2))+(['src/lib.rs'] if r.random()<.7 else [])
    home=os.path.dirname(r.choice(roots))
    leaf=[f'{home}/{x}.rs' for x in ('p','q','w')]
    for f in leaf: L[f].append('pub const W: &str = file!();')
    shared=[f'{home}/s{i}.rs' for i in range(2)]
    def use(f,e): i=next(n); L[f].append(f'pub fn u{i}() {{ println!("{i} {{}}", {e}); }}'); uses.append((f,len(L[f]),i))
    plat=r.random()<.6; pd=f'{home}/sys'
    def mount(root,f,name,gate,public='pub '):
        d=os.path.dirname(root); stem=os.path.basename(f)[:-3]; plain=os.path.dirname(f)==d and name==stem and os.path.basename(root) in('lib.rs','main.rs','y.rs','it.rs')
        g=f'#[cfg({gate})] ' if gate else ''
        L[root].append(f'{g}{public}mod {name};' if plain and r.random()<.7 else f'{g}#[path = "{os.path.relpath(f,d)}"] {public}mod {name};')
    calls=collections.defaultdict(list)
    for root in roots:
        for f in leaf: mount(root,f,os.path.basename(f)[:-3],None)
        for k in ('k0','k1'):
            c=r.choice(CF); a,b=r.sample('pqw',2)
            how=r.random()
            if how<.7:
                L[root].append(f'#[cfg({c})] pub use {a} as {k};'); L[root].append(f'#[cfg({neg(c)})] pub use {b} as {k};')
            else: L[root].append(f'pub use {a} as {k};')
        for f in shared:
            s=os.path.basename(f)[:-3]
            if r.random()<.25 : continue
            g=r.choice([None,None]+CF); mount(root,f,s,g); calls[root].append((s,g))
            if r.random()<.25:
                g2=neg(g) if g and r.random()<.6 else r.choice([None]+CF)
                L[root].append((f'#[cfg({g2})] ' if g2 else '')+f'#[path = "{os.path.relpath(f,os.path.dirname(root))}"] pub mod {s}b;'); calls[root].append((s+'b',g2))
        if plat:
            c=r.choice(['x','y']); rel=os.path.relpath(pd,os.path.dirname(root)); g=r.choice([None,None,'test'])
            gg=f'#[cfg({g})] ' if g else ''
            if r.random()<.5: L[root].append(f'{gg}#[cfg_attr({c}, path = "{rel}/a.rs")] #[cfg_attr({neg(c)}, path = "{rel}/b.rs")] pub mod sys;')
            else:
                for q,t in ((c,'a'),(neg(c),'b')): L[root].append(f'{gg}#[cfg({q})] #[path = "{rel}/{t}.rs"] pub mod sys;')
            calls[root].append(('sys',g))
    if plat:
        real=r.random()
        for t in 'ab':
            f=f'{pd}/{t}.rs'; L[f].append('pub const W: &str = file!();')
            if (t=='a')==(real<.4) or real>.8:
                L[f].append((f'#[cfg({r.choice(CF)})] ' if r.random()<.3 else '')+'pub mod child;')
            else: L[f].append(r.choice(['pub mod child { }','// mod child;','pub const D: &str = "mod child;";','']))
            for _ in range(2): use(f,r.choice(['crate::k0::W','super::k1::W','crate::sys::W']))
        f=f'{pd}/child.rs'; L[f].append('')
        for e in r.sample(['crate::sys::W','super::W','crate::k0::W','super::super::k1::W','crate::p::W'],4): use(f,e)
    for f in shared:
        L[f].append('')
        for e in r.sample(['crate::k0::W','crate::k1::W','super::k0::W','super::q::W','crate::sys::W'],4): use(f,e)
        if r.random()<.4:
            L[f].append(f'use crate::k{r.randint(0,1)} as j;'); use(f,'j::W')
    if 'src/lib.rs' in roots:
        for root in roots:
            if root!='src/lib.rs':
                L[root].append('use app::k0 as o;'); use(root,'o::W'); use(root,'app::p::W')
    for root in roots:
        for k in('k0','k1'): use(root,f'crate::{k}::W')
    own=collections.defaultdict(list)
    for f,_,i in uses: own[f].append(i)
    for f in list(L):
        if f in roots: continue
        kid=[f'child::all();'] if any(l.endswith('pub mod child;') for l in L[f]) else []
        gate=[l.split(' pub mod child;')[0] for l in L[f] if l.endswith('pub mod child;')]
        kid=[(g+' ' if g.startswith('#') else '')+'{ child::all(); }' for g in gate]
        L[f].append(('ALL',own[f],kid))
    for root in roots:
        kid=[(f'#[cfg({g})] ' if g else '')+f'{{ {s}::all(); }}' for s,g in calls[root]]
        L[root].append(('ALL',own[root],kid))
    return dict(L),uses,roots
def text(ls,drop,f):
    o=[]
    for i,l in enumerate(ls):
        if isinstance(l,tuple): l='pub fn all() { '+' '.join(f'u{k}();' for k in l[1] if k not in drop)+' '.join(l[2])+' }'
        elif l.startswith('pub fn u') and int(l[8:l.index('(')]) in drop: l=''
        o.append(l)
    return '\n'.join(o)+'\n'
def build(d,L,uses,root,cfg,test,libs):
    """{lần dùng: file} hay None."""
    drop=set(); t=d
    byline={(f,l):i for f,l,i in uses}
    islib=root=='src/lib.rs'
    for _ in range(12):
        for f,ls in L.items():
            os.makedirs(os.path.dirname(f'{t}/{f}'),exist_ok=True); s=text(ls,drop,f)
            if f==root: s+='#[test] fn t() { all() }\n' if test else ('' if islib else 'fn main() { all() }\n')
            open(f'{t}/{f}','w').write(s)
        a=['rustc','--edition','2021','--cap-lints','allow','--error-format','json',root,'-o',f'{t}/{"libapp.rlib" if islib and not test else "out"}','--crate-name','app' if islib else 'r']
        for c in cfg: a+=['--cfg',c]
        if test: a.append('--test')
        elif islib: a+=['--crate-type','rlib']
        if not islib and libs: a+=['--extern',f'app={libs}']
        p=subprocess.run(a,cwd=t,capture_output=True,text=True)
        if p.returncode==0: break
        bad=set()
        for l in p.stderr.splitlines():
            m=json.loads(l)
            if m.get('level')=='error':
                for s in m['spans']:
                    while s:
                        if (s['file_name'],s['line_start']) in byline: bad.add(byline[s['file_name'],s['line_start']])
                        s=(s.get('expansion') or {}).get('span')
        if not bad-drop:
            if os.environ.get('DBG'): print(root,cfg,test,[(m['message'][:90],m['spans'][:1] and (m['spans'][0]['file_name'],m['spans'][0]['line_start'],m['spans'][0]['text'][:1])) for m in map(json.loads,p.stderr.splitlines()) if m.get('level')=='error'][:2])
            return None
        drop|=bad
    else: return None
    if islib and not test:
        open(f'{t}/drv.rs','w').write('fn main() { app::all() }\n')
        if subprocess.run(['rustc','--edition','2021','drv.rs','--extern',f'app={t}/libapp.rlib','-o','drv'],cwd=t,capture_output=True).returncode: return None
        o=subprocess.run([f'{t}/drv'],capture_output=True,text=True).stdout
    else: o=subprocess.run([f'{t}/out']+(['--nocapture'] if test else []),capture_output=True,text=True).stdout
    out={}
    for l in o.splitlines():
        w=l.split()
        if len(w)==2 and w[0].isdigit(): out[int(w[0])]=os.path.normpath(w[1])
        elif len(w)>2 and w[-2].isdigit() and w[-1].endswith('.rs'): out[int(w[-2])]=os.path.normpath(w[-1])
    return out
def tool(b,d,fs):
    j=json.loads(subprocess.run([b,'check','--root',d,'--json'],capture_output=True,text=True,timeout=60).stdout)
    nm={f'F{i}':f for i,f in enumerate(fs)}
    return {(v['file'],v['line'],nm[v['to']]) for v in j['violations']}
def one(seed):
    L,uses,roots=gen(seed); d=f'{G}/{seed}'; shutil.rmtree(d,ignore_errors=True); os.makedirs(d)
    tr=collections.defaultdict(set); broken=0
    for cfg in([],['x'],['y'],['x','y']):
        lib=None
        if 'src/lib.rs' in roots:
            v=build(f'{d}/lib',L,uses,'src/lib.rs',cfg,False,None)
            if v is None: broken+=1
            else: lib=f'{d}/lib/libapp.rlib'; [tr[u].add(f) for u,f in v.items()]
        for root in roots:
            for test in(False,True):
                if root=='src/lib.rs' and not test: continue
                if root.startswith('tests/') and not test: continue
                v=build(f'{d}/r',L,uses,root,cfg,test,lib)
                if v is None: broken+=1; continue
                for u,f in v.items(): tr[u].add(f)
    shutil.rmtree(d); fs=sorted(L)
    for f in fs: os.makedirs(os.path.dirname(f'{d}/{f}'),exist_ok=True); open(f'{d}/{f}','w').write(text(L[f],set(),f))
    os.makedirs(d+'/.arch'); open(d+'/Cargo.toml','w').write('[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n')
    open(d+'/.arch/system.arch','w').write('\n'.join(f'component F{i} at {f} @human #accepted' for i,f in enumerate(fs))+'\n'+'\n'.join(f'deny F{i} -> {", ".join(f"F{j}" for j in range(len(fs)) if j!=i)} @human #accepted' for i in range(len(fs)))+'\n')
    res={}
    V={t:tool(b,d,fs) for t,b in(('base',BASE),('new',NEW))}
    for t,v in V.items():
        miss=[];fp=[]
        for f,l,u in uses:
            if u not in tr: continue
            got={x for a,c,x in v if (a,c)==(f,l)}; want=tr[u]-{f}
            e=L[f][l-1]; j='j::' in e or 'o::W' in e
            tail=lambda q: re.sub(r'(fn u|")[0-9]+',r'\1',str(q))
            got|={x for a,c,x in v if a==f and tail(L[f][c-1])==tail(e)}
            if j: got|={x for a,c,x in v if a==f and ' as j;' in str(L[f][c-1]) and 'j::' in e or a==f and 'app::k0 as o' in str(L[f][c-1]) and 'o::W' in e}
            miss+=[(f,l,x) for x in want-got]; fp+=[(f,l,x) for x in got-want if x in fs and not x.endswith(('main.rs','lib.rs','y.rs','it.rs'))]
        res[t]=(miss,fp)
    if '-k' not in sys.argv and not any(res['new']): shutil.rmtree(d)
    return seed,broken,len(tr),res,V,L,uses,tr
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); T=collections.Counter(); ex=[]
    with ThreadPoolExecutor(4) as pool:
        for seed,br,n,res,V,L,uses,tr in pool.map(one,range(a,b)):
            T['gói']+=1; T['dùng']+=n; T['hỏng']+=br
            for t in res: T[t+' sót']+=len(res[t][0]); T[t+' nhầm']+=len(res[t][1])*(br==0)
            T['gói đủ']+=br==0
            if br: res['new']=(res['new'][0],[])
            for k,name in((0,'SÓT MỚI'),(1,'NHẦM MỚI')):
                e=set(res['new'][k])-set(res['base'][k])
                if e: T[name]+=len(e); ex.append((name,seed,[(f,l,x,str(L[f][l-1])) for f,l,x in sorted(e)[:3]]))
    print(dict(T))
    for e in ex[:int(sys.argv[3]) if len(sys.argv) > 3 else 5]: print(*e)
