"""`scan --json` so với `syn` trên các gói trong ~/.cargo/registry, bằng chính hàm so của bench/oracle.py.
python3 rust_syn.py <repo archctl> <binary> [gói…]"""
import sys,os,glob,json,subprocess,collections
repo,binary=sys.argv[1:3]; sys.path.insert(0,repo+'/bench'); import oracle
helper=oracle.build_syn_helper(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),'target','rust-gate'))
roots=sorted(glob.glob(os.path.expanduser('~/.cargo/registry/src/*/*')))+[repo]
if len(sys.argv)>3: roots=[r for r in roots if any(x in r for x in sys.argv[3:])]
t=oracle.Tally('Rust')
for root in roots:
    fs=[os.path.relpath(os.path.join(d,f),root) for d,_,n in os.walk(root) for f in n if f.endswith('.rs') and '/target/' not in d]
    if not fs: continue
    got={}
    for i in range(0,len(fs),400):
        p=subprocess.run([binary,'scan','--root',root,'--json',*fs[i:i+400]],capture_output=True,text=True)
        for f in json.loads(p.stdout)['files']: got[f['file']]=[(m['line'],m['spec']) for m in f['imports']]
    n=len(t.notes) if hasattr(t,'notes') else 0
    for file,truth in oracle.syn_truth(helper,root,fs).items():
        if truth is None or file not in got: continue
        want,paths,macros,_=truth; have=collections.Counter(got[file])
        for (line,spec),k in (have-want).items():
            if any(a<=line<=b for a,b in macros): have[(line,spec)]-=k
        oracle.check_paths(t,os.path.basename(root)+'/'+file,want,paths,have); oracle.check_lines(t,os.path.basename(root)+'/'+file,want,+have)
print(t.imports,'import',t.bad,'lệch'); print('\n'.join(str(x) for x in list(vars(t).values()) if isinstance(x,list) for x in x[:30]))
