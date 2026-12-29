"""Tên trần sau `use crate::*`: kiểu, giá trị, biến thể enum. Chạy mã sinh ra bằng rustc để biết mỗi
tên ra file nào. python3 rust_names.py <binary> <seed> <giây>"""
import random,os,subprocess,sys,shutil,time,re
from concurrent.futures import ThreadPoolExecutor
B=sys.argv[1]; seed0=int(sys.argv[2]); T=float(sys.argv[3]); D=os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),'target','rust-gate')+'/names/'
N=['Ab','Cd','Ef','Gh','ij','kl']
def item(R,m,n,used):
    w=R.random()
    if n in used: return ''
    used.add(n)
    if w<.55: return None
    if w<.75: return f'#[derive(Clone,Copy,PartialEq)] pub struct {n} {{ pub r: u8 }}\n'
    if w<.85: return f'#[derive(Clone,Copy,PartialEq)] pub struct {n}(u8); impl {n} {{ pub fn mk() -> {n} {{ {n}(1) }} }}\n'
    if w<.92: return f'#[derive(Clone,Copy,PartialEq)] pub struct {n}(pub u8);\n'
    return f'pub const {n}: K = K;\n'
def gen(seed):
    R=random.Random(seed); mods=['m0','m1','m2']; src={}; lib='pub mod a;\n'
    pool=N[:]; R.shuffle(pool); part={'m0':pool[:2],'m1':pool[2:4],'m2':pool[4:]}
    for m in mods:
        used=set(); s='#[derive(Clone,Copy,PartialEq)] pub struct K;\n'; vs=[]
        for n in part[m]:
            i=item(R,m,n,used)
            if i is None: vs.append(n+R.choice(['','(u8)','{r:u8}','','(u8)']))
            else: s+=i
        en='E'+m[1]
        if vs:
            s+=f'#[derive(Clone,Copy,PartialEq)] pub enum {en} {{ {", ".join(vs)}, Z{m[1]} }}\n'
            if R.random()<.7: s+=f'pub use {en}::*;\n'
        src[m]=s; lib+=f'pub mod {m};\n'
        if R.random()<.8: lib+=f'pub use {m}::*;\n'
        elif vs and R.random()<.7: lib+=f'pub use {m}::{en}::*;\n'
    for n in N:
        if R.random()<.2: lib+=f'pub use {[m for m in mods if n in part[m]][0]}::{n};\n'
    a=f'use crate::*;\nuse std::any::type_name;\nfn nm<T>(_: T) -> &\'static str {{ type_name::<T>() }}\n'
    if R.random()<.35: a+=R.choice(['struct %s { r: u8 }\n','enum Q { %s, Y }\n','struct %s;\n','type %s = u8;\n','const %s: u8 = 1;\n'])%R.choice(N)
    sn=[]
    for k in range(12):
        n=R.choice(N); P=f'pub fn p{k}() {{ '; O=f'println!("%d {{}}", '%k
        c=[P+O+f'nm({n})); }}',P+O+f'nm({n}(1))); }}',P+O+f'nm({n} {{ r: 1 }})); }}',P+f'let r = 1; '+O+f'nm({n} {{ r }})); }}',
           P+O+f'type_name::<{n}>()); }}',P+f'let v: Option<{n}> = None; '+O+'nm(v)); }',P+O+f'Some(1u8).map({n}).map(nm).unwrap()); }}',
           P+O+f'Some(1u8).map(|r| {n} {{ r }}).map(nm).unwrap()); }}',
           f'fn g{k}(x: {n}) -> &\'static str {{ nm(x) }}\n'+P+f'let _ = g{k}; '+O+f'type_name::<{n}>()); }}',
           P+f'enum L {{ {n}, W }} use L::*; let _ = W; '+O+f'nm({n})); }}',
           P+f'{{ enum L {{ {n}, W }} use L::*; let _ = W; let _ = {n}; }} '+O+f'nm({n})); }}',
           P+f'let v = {n}(1); match v {{ {n}(x) if x > 0 => '+O+'nm(v)), _ => {} } }',
           P+f'let v = {n}; if v == {n} {{ '+O+'nm(v)); } }',
           P+f'let v = {n} {{ r: 1 }}; if let {n} {{ r }} = v {{ let _ = r; '+O+'nm(v)); } }',
           P+f'let v = {n} {{ r: 1 }}; match v {{ {n} {{ r }} if r > 0 => '+O+'nm(v)), _ => {} } }',
           P+f'let mut v = {n} {{ r: 1 }}; if let Some(r) = Some(1u8) {{ v = {n} {{ r }}; }} '+O+'nm(v)); }',
           f'trait T{k} {{ type O; }} impl<\'a> T{k} for &\'a {n} {{ type O = {n}; }}\nfn g{k}(x: <&\'static {n} as T{k}>::O) {{}}\n'+P+f'let _ = g{k}; '+O+f'type_name::<{n}>()); }}',
           P+f'let v = [{n}, {n}]; '+O+'nm(v)); }',
           f'fn g{k}<X>(x: X) where X: Clone, {n}: Clone {{}}\n'+P+f'g{k}(1u8); '+O+f'type_name::<{n}>()); }}',
           P+O+f'type_name::<dyn Iterator<Item = {n}>>()); }}',P+f'let v = {n}; let w = v; '+O+'nm(w)); }',
           P+f'let f = {n}; '+O+'nm(f)); }']
        sn.append(R.choice(c).replace('\n',' '))
    return src,lib,a,sn
def one(seed):
    src,lib,head,sn=gen(seed); d=D+str(seed); shutil.rmtree(d,ignore_errors=True); os.makedirs(d+'/src')
    W=lambda p,s: open(d+'/'+p,'w').write(s)
    W('Cargo.toml','[package]\nname="app"\nedition="2021"\n'); W('src/lib.rs',lib)
    for m in src: W(f'src/{m}.rs',src[m])
    q=lambda *x: subprocess.run(x,capture_output=True,text=True)
    base=head.count('\n'); fine=False
    for _ in range(6):
        W('src/a.rs',head+'\n'.join(sn)+'\npub fn run() {'+''.join(f'p{i}();' for i in map(int,re.findall(r'pub fn p(\d+)',' '.join(sn))))+'}\n')
        r=q('rustc','--edition','2021','-Awarnings','--crate-type','lib','--crate-name','app',d+'/src/lib.rs','-o',d+'/libapp.rlib')
        if not r.returncode: fine=True; break
        ln={int(x) for x in re.findall(r'error.*\n +--> .*/a\.rs:(\d+)',r.stderr)}
        n=len(sn); sn=[x for i,x in enumerate(sn) if i+base+1 not in ln]
        if len(sn)==n or not sn: break
    if not fine: shutil.rmtree(d); return None
    W('src/main.rs','fn main(){ app::a::run(); }\n')
    q('rustc','--edition','2021','--extern','app='+d+'/libapp.rlib',d+'/src/main.rs','-o',d+'/x'); out=q(d+'/x').stdout
    os.remove(d+'/x'); os.remove(d+'/libapp.rlib')
    true={f'src/{x}.rs' for x in re.findall(r'app::(m\d)::',out)}
    got={w for l in q(B,'scan','--root',d,'src/a.rs').stdout.splitlines()[1:] for w in l.split() if w.startswith('src/m')}
    if true==got: shutil.rmtree(d)
    return seed,len(true),true-got,got-true
if __name__=='__main__':
    end=time.time()+T; s=seed0; ok=bad=pr=mi=ex=0; L=[]
    with ThreadPoolExecutor(4) as p:
        while time.time()<end:
            for r in p.map(one,range(s,s+80)):
                if r is None: bad+=1; continue
                ok+=1; pr+=r[1]; mi+=bool(r[2]); ex+=bool(r[3])
                if r[2] or r[3]: L.append(r)
            s+=80
    L.sort(key=lambda r:(not r[2],r[0]))
    for r in L[:40]: print(r)
    print(dict(ok=ok,bad=bad,dich=pr,sot=mi,thua=ex))
