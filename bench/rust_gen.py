import random,os,shutil,subprocess,json,sys,itertools,collections
from concurrent.futures import ThreadPoolExecutor
S=os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),'target','rust-gate')
BASE,NEW=map(os.path.abspath,(os.environ['BASE'],os.environ['NEW']))
G=S+'/w/gen'
VIA={}
CF=['x','not(x)','y','not(y)','any()','all(x, y)','all(not(x), y)','not(any(x, y))','any(not(x), y)']
def gen(seed):
    r=random.Random(seed); files={}; items=itertools.count(); mods={'':'src/lib.rs'}
    lines=collections.defaultdict(list); paths=[('crate',)] ; owner=[]  # paths: logic path of modules
    n=r.randint(4,8); names=['a','b','c','d','e','f','g','h']
    def put(f,l): lines[f].append(l)
    def newfile(f):
        w=f'W{next(items)}'; put(f,f'pub const {w}: &str = file!(); pub const ME: &str = file!();'); owner.append((f,w)); return w
    newfile('src/lib.rs')
    put('src/lib.rs','macro_rules! g { ($n:ident, $w:ident) => { $n::$w } }')
    dirs={'src/lib.rs':('src','crate')}
    todo=['src/lib.rs']
    cnt=0
    while cnt<n:
        f=r.choice(todo); d,p=dirs[f]; nm=names[cnt]; cnt+=1; k=r.random()
        own=os.path.dirname(f)
        if k<.45:
            t=f'{d}/{nm}.rs' ; c=''
            if r.random()<.3: c=f'#[cfg({r.choice(CF)})] '
            put(f,f'{c}pub mod {nm};'); newfile(t); dirs[t]=(f'{d}/{nm}',f'{p}::{nm}'); todo.append(t)
        elif k<.65:
            t=f'src/p{cnt}/{nm}_impl.rs'; put(f,f'#[path = "{os.path.relpath(t,own)}"] pub mod {nm};'); newfile(t); dirs[t]=(f'src/p{cnt}',f'{p}::{nm}'); todo.append(t)
        elif k<.85:
            c=r.choice(['x','y']); ts=[f'src/p{cnt}/{nm}1.rs',f'src/p{cnt}/{nm}2.rs']
            if r.random()<.5:
                for t,q in zip(ts,(c,f'not({c})')): put(f,f'#[cfg({q})] #[path = "{os.path.relpath(t,own)}"] pub mod {nm};')
            else: put(f,f'#[cfg_attr({c}, path = "{os.path.relpath(ts[0],own)}")] #[cfg_attr(not({c}), path = "{os.path.relpath(ts[1],own)}")] pub mod {nm};')
            w=f'W{next(items)}'
            for t in ts:
                put(t,f'pub const {w}: &str = file!();'); owner.append((t,w)); newfile(t); dirs[t]=(os.path.dirname(t),f'{p}::{nm}')
                todo.append(t)
        else:
            w=f'W{next(items)}'
            put(f,f'pub mod {nm} {{ pub const {w}: &str = file!(); pub const ME: &str = file!(); pub use {r.choice([q for _,q in dirs.values()])}::*; }}'); owner.append((f,w))
            dirs[f+'#'+nm]=(None,f'{p}::{nm}')
    logic=sorted({q for _,q in dirs.values()})
    fs=[f for f in dirs if '#' not in f]
    for _ in range(r.randint(2,7)):
        f=r.choice(fs); q=r.choice(logic); c=f'#[cfg({r.choice(CF)})] ' if r.random()<.45 else ''
        s=r.random(); al=f'z{r.randint(0,2)}'
        if s<.45: l=f'{c}pub use {q}::*;'
        elif s<.7: l=f'{c}pub use {q} as {al};'
        elif s<.85: l=f'{c}pub use {q}::{r.choice(owner)[1]};'
        else: l=f'{c}pub use {q}::{r.choice(names)};'
        put(f,l)
    # nơi dùng
    use=0; uses=[]; via={}
    for f in fs:
        for _ in range(9):
            q=r.choice(logic+['crate']*3+['self','super']); mid=r.choice(['','','::z0','::z1','::z2','::'+r.choice(names)]); w=r.choice(owner)[1]
            s=r.random()
            if s<.75: e=f'{q}{mid}::{w}'
            elif s<.9: e=f'g!({r.choice(names+["z0","z1","z2"])}, {w})'
            else: e=f'{r.choice(names+["z0","z1"])}::{w}'
            put(f,f'pub fn u{use}() -> &\'static str {{ {e} }}'); uses.append((f,len(lines[f]),use)); me=use; use+=1
            p=(e.split('g!(')[1].split(',')[0]+'::' if e.startswith('g!') else e).split('::')[:-1]
            for i in range(1,len(p)+1):
                if p[:i] in (['crate'],['self'],['super']) or i==len(p) or p[i-1] not in('self','super'):
                    put(f,f"pub fn u{use}() -> &'static str {{ {'::'.join(p[:i])}::ME }}"); uses.append((f,len(lines[f]),use)); via[use]=me; use+=1
    uses=list(uses); VIA[seed]=via; return dict(lines),uses,dirs
def rustc(d,combo,lines,uses,tag):
    """Trả về {số lần dùng: file} dưới một tổ hợp cfg; None khi cấu trúc hỏng."""
    drop=set()
    for _ in range(12):
        t=f'{d}/rc{tag}'; shutil.rmtree(t,ignore_errors=True)
        for f,ls in lines.items():
            os.makedirs(os.path.dirname(f'{t}/{f}'),exist_ok=True)
            open(f'{t}/{f}','w').write('\n'.join('' if (f,i+1) in drop else l for i,l in enumerate(ls))+'\n')
        fl=[]
        for c in combo: fl+=['--cfg',c]
        p=subprocess.run(['rustc','--edition','2021','--crate-type','lib','--emit','metadata','--cap-lints','allow','--error-format','json','-o',f'{t}/o.rmeta','src/lib.rs',*fl],cwd=t,capture_output=True,text=True)
        if p.returncode==0: break
        bad=set(); us={(f,l) for f,l,_ in uses}
        for l in p.stderr.splitlines():
            m=json.loads(l)
            if m.get('level')!='error': continue
            for s in m['spans']:
                q=s
                hits=[]
                while q: hits.append((q['file_name'],q['line_start'])); q=(q.get('expansion') or {}).get('span')
                for h in hits: bad.add(h)
        ub=bad&us
        if ub-drop: drop|=ub
        else: return ('struct',{b for b in bad if b[0] in lines})
    else: return ('struct',set())
    # chạy để hỏi từng tên
    ok=[(f,l,u) for f,l,u in uses if (f,l) not in drop]
    return ('ok',(ok,drop))
def ask(d,combo,lines,ok,drop,dirs,tag):
    t=f'{d}/rc{tag}'
    # gọi được mọi u bằng cách đăng ký qua static
    out=[]
    for f,ls in lines.items():
        L=['' if (f,i+1) in drop else l for i,l in enumerate(ls)]
        L=[l.replace('pub fn u','#[no_mangle] pub fn u') if l.startswith('pub fn u') else l for l in L]
        open(f'{t}/{f}','w').write('\n'.join(L)+'\n')
    us=[u for *_,u in ok]
    main='extern "Rust" { '+' '.join(f"fn u{u}() -> &'static str;" for u in us)+' }\nfn main() { unsafe { '+' '.join(f'println!("{u} {{}}", u{u}());' for u in us)+' } }'
    # một u ở file không có mặt trong tổ hợp này thì không có ký hiệu: hỏi file có mặt
    open(f'{t}/m.rs','w').write('#[allow(unused)] extern crate l;\n'+main)
    return t
def truth(d,combo,lines,uses,dirs,tag):
    s,v=rustc(d,combo,lines,uses,tag)
    if s!='ok': return None,v
    ok,drop=v; t=f'{d}/rc{tag}'; fl=[]
    for c in combo: fl+=['--cfg',c]
    # file có mặt: xem dep-info
    subprocess.run(['rustc','--edition','2021','--crate-type','lib','--emit',f'dep-info={t}/o.d','--cap-lints','allow','src/lib.rs',*fl],cwd=t,capture_output=True)
    dep=open(f'{t}/o.d').read(); here={f for f in lines if f' {f}' in dep.split('\n')[0] or f'\n{f}:' in dep}
    ok=[q for q in ok if q[0] in here]
    ask(d,combo,lines,ok,drop,dirs,tag)
    p=subprocess.run(['rustc','--edition','2021','--crate-type','rlib','--crate-name','l','--cap-lints','allow','src/lib.rs',*fl],cwd=t,capture_output=True,text=True)
    q=subprocess.run(['rustc','--edition','2021','--cap-lints','allow','--extern',f'l={t}/libl.rlib','-o',f'{t}/m','m.rs'],cwd=t,capture_output=True,text=True)
    if p.returncode or q.returncode: return None,('link',(p.stderr+q.stderr)[-400:])
    o=subprocess.run([f'{t}/m'],capture_output=True,text=True).stdout
    return {int(l.split()[0]):l.split()[1] for l in o.splitlines()},None
def tool(b,d,lines):
    j=json.loads(subprocess.run([b,'check','--root',d,'--json'],capture_output=True,text=True,timeout=60).stdout)
    nm={f'F{i}':f for i,f in enumerate(sorted(lines))}
    return {(v['file'],v['line'],nm[v['to']]) for v in j['violations']},{(u['file'],u['line']) for u in j['unresolved']}
def one(seed):
    lines,uses,dirs=gen(seed); d=f'{G}/{seed}'; shutil.rmtree(d,ignore_errors=True)
    for _ in range(10):
        tr=collections.defaultdict(set); again=False
        for i,combo in enumerate([[],['x'],['y'],['x','y']]):
            t,e=truth(d,combo,lines,uses,dirs,i)
            if t is None:
                if e and isinstance(e,set):
                    # bỏ câu `use` hỏng khỏi cấu trúc
                    ch=[b for b in e if b[0] in lines and b[1]<=len(lines[b[0]]) and 'use ' in lines[b[0]][b[1]-1] and 'pub mod' not in lines[b[0]][b[1]-1]]
                    if ch:
                        for f,l in ch: lines[f][l-1]=''
                        again=True; break
                shutil.rmtree(d,ignore_errors=True); return seed,('E',str(e)[:300]+str([lines[b[0]][b[1]-1] for b in e if b[0] in lines] if isinstance(e,set) else ''))
            for u,f in t.items(): tr[u].add(f)
        if not again: break
    else: return seed,None
    shutil.rmtree(d,ignore_errors=True)
    for f,ls in lines.items():
        os.makedirs(os.path.dirname(f'{d}/{f}'),exist_ok=True); open(f'{d}/{f}','w').write('\n'.join(ls)+'\n')
    os.makedirs(d+'/.arch'); fs=sorted(lines)
    open(d+'/Cargo.toml','w').write('[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n')
    open(d+'/.arch/system.arch','w').write('\n'.join(f'component F{i} at {f} @human #accepted' for i,f in enumerate(fs))+'\n'+'\n'.join(f'deny F{i} -> {", ".join(f"F{j}" for j in range(len(fs)) if j!=i)} @human #accepted' for i in range(len(fs)) if len(fs)>1)+'\n')
    res={}
    for tag,b in(('base',BASE),('new',NEW)):
        v,un=tool(b,d,lines); miss=[];fp=[]
        okay=collections.defaultdict(set)
        for u,m in VIA[seed].items(): okay[m]|=tr.get(u,set())
        text=lambda f,l: lines[f][l-1].split('{ ',1)[-1]
        plain={(f,l) for f,l,_ in uses}
        for f,l,u in uses:
            if u in VIA[seed]: continue
            tt={x for x in tr.get(u,()) if x!=f}
            got={t for a,c,t in v if a==f and c==l}; anyw={t for a,c,t in v if a==f and ((f,c) not in plain or text(f,c)==text(f,l))}
            if u not in tr: continue
            if tt and not (anyw & (tt|okay[u])): x=min(tt); miss.append((f,l,x,bool(got),(f,l) in un))
            for x in got-tr[u]-okay[u]: fp.append((f,l,x))
        res[tag]=(miss,fp)

    if '-k' not in sys.argv and not any(res['new']): shutil.rmtree(d,ignore_errors=True)
    return seed,(len(tr),res)
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); T=collections.Counter(); ex=[]
    with ThreadPoolExecutor(5) as pool:
        for seed,r in pool.map(one,range(a,b)):
            if r is None or r[0]=='E':
                T['hỏng']+=1
                if r and T['hỏng']<4: print(seed,r[1])
                continue
            T['crate']+=1; T['dùng']+=r[0]
            for tag in('base','new'):
                m,f=r[1][tag]; T[tag+' sót']+=len(m); T[tag+' sót trắng']+=sum(not q[3] and not q[4] for q in m); T[tag+' nhầm']+=len(f)
            bm,nm=set(r[1]['base'][0]),set(r[1]['new'][0]); bf,nf=set(r[1]['base'][1]),set(r[1]['new'][1])
            if nm: ex.append(('SÓT',seed,sorted(nm)[:3]))
            if nm-bm: ex.append(('SÓT MỚI',seed,sorted(nm-bm)[:2]))
            if nf-bf: ex.append(('NHẦM MỚI',seed,sorted(nf-bf)[:2]))
    print(dict(T)); [print(*e) for e in ex[:int(sys.argv[3]) if len(sys.argv)>3 else 20]]; print(len(ex))
