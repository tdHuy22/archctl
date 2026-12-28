//! Tên trong mã Rust trỏ đi đâu, lần theo cả crate như rustc.
//!
//! Mỗi crate là một cây module dựng từ file gốc. Một file đặt ở nhiều chỗ (`src/lib.rs`
//! và `src/main.rs` cùng `mod util;`, hay `#[path]` ở hai nhánh `cfg`) thì có nhiều
//! module, mỗi module thuộc một crate và một điều kiện; đích của một đường dẫn là gộp
//! các đích tính từ từng module đó.
//!
//! Tên trong một module là một phương trình: khai tại chỗ, `use` trỏ tới đâu, và mọi tên
//! của các module mà `use …::*` đưa vào. Các module gọi vòng nhau nên giải tới điểm bất
//! động, chỉ cho những tên được hỏi. Nghiệm nhỏ nhất là duy nhất, nên kết quả không tùy
//! file nào được kiểm trước.

use super::{Resolved, Resolver, dir_of, join};
use crate::scan::rustcfg::{ALWAYS, Cond, Conds, NEVER};
use crate::scan::rustitems::{Decl, PathRef, RustFile, UsePath, What, Written};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

type ModId = usize;
type Name = Rc<str>;

/// Một phụ thuộc: các đích của một đường dẫn viết trong mã.
#[derive(Debug, Clone)]
pub struct RustDep {
    pub line: usize,
    /// Đường dẫn để in ra.
    pub spec: String,
    pub targets: Vec<Resolved>,
}

struct Module {
    /// Rỗng khi không có file: gốc của gói không có `lib.rs`.
    file: Rc<str>,
    source: Rc<RustFile>,
    scope: usize,
    parent: Option<ModId>,
    root: ModId,
    /// Điều kiện để file này có mặt ở chỗ này.
    cond: Cond,
    /// Nơi tìm file của `mod x;`.
    dir: String,
    /// Nơi `#[path]` tính từ đó.
    path_dir: String,
    /// Nhìn từ crate khác, nên không bao giờ có `cfg(test)`.
    outside: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Chính crate đó.
    Whole,
    /// Một tên viết thường trong crate: module hay hàm.
    Lower,
    Upper,
}

#[derive(Debug, Clone, PartialEq)]
enum To {
    Module(ModId),
    /// Item khai trong module đó; `true` là giá trị (`fn`, `const`), không đứng trước `::` được.
    Item(ModId, bool),
    Crate(Name, Part),
    /// Có thể là crate này, có thể không.
    Unsure(Name),
    /// Tên này có thể tới từ một chỗ không đọc được: `use serde::*`.
    Open,
}

#[derive(Debug, Clone, PartialEq)]
struct Binding {
    to: To,
    cond: Cond,
    /// Chỉ module này và các module trong nó thấy; `None` là ai cũng thấy.
    seen_by: Option<ModId>,
    /// Qua `use …::*`.
    glob: bool,
    /// Chỉ tính khi không có đích nào chắc hơn.
    guess: bool,
}

struct Entry {
    module: ModId,
    name: Name,
    found: Vec<Binding>,
    /// Các ô phải tính lại khi ô này đổi.
    users: Vec<usize>,
    waiting: bool,
}

#[derive(Default)]
pub struct State {
    conds: Conds,
    files: HashMap<String, Rc<RustFile>>,
    modules: Vec<Module>,
    /// `(file gốc, nhìn từ crate khác)` → module gốc.
    roots: HashMap<(String, bool), ModId>,
    children: HashMap<(ModId, Rc<str>, usize), ModId>,
    entries: Vec<Entry>,
    keys: HashMap<(ModId, Name), usize>,
    /// Gói → file → các module của file đó.
    placed: HashMap<String, Rc<HashMap<String, Vec<ModId>>>>,
}

/// Một đích đang lần dở.
#[derive(Debug, Clone)]
struct Way {
    to: To,
    cond: Cond,
    guess: bool,
}

pub struct Map<'a> {
    r: &'a Resolver,
    s: &'a mut State,
    queue: VecDeque<usize>,
}

const MAX_WAYS: usize = 64;

impl Resolver {
    /// Mọi phụ thuộc mà file Rust này viết ra.
    pub fn rust_deps_of(&self, file: &str) -> Vec<RustDep> {
        let mut state = self.rust_map.borrow_mut();
        Map { r: self, s: &mut state, queue: VecDeque::new() }.deps(file)
    }
}

impl Map<'_> {
    // ---- Cây module ----

    fn source(&mut self, file: &str) -> Rc<RustFile> {
        if let Some(found) = self.s.files.get(file) {
            return Rc::clone(found);
        }
        let src = std::fs::read(self.r.root.join(file)).unwrap_or_default();
        let src = String::from_utf8_lossy(&src);
        let package = self.r.package_dir(file);
        let source = Rc::new(crate::scan::rust_file(crate::strip_bom(&src), &package, &mut self.s.conds));
        self.s.files.insert(file.to_string(), Rc::clone(&source));
        source
    }

    /// Điều kiện `local` viết trong file của `m`, cộng điều kiện để có `m`.
    fn when(&mut self, m: ModId, local: Cond) -> Cond {
        let Module { cond, outside, .. } = self.s.modules[m];
        let local = if outside { self.s.conds.untested(local) } else { local };
        self.s.conds.and(cond, local)
    }

    fn add(&mut self, module: Module) -> ModId {
        self.s.modules.push(module);
        self.s.modules.len() - 1
    }

    /// Gốc của một crate. `outside`: xem [`Module::outside`].
    fn root(&mut self, file: &str, outside: bool) -> ModId {
        if let Some(found) = self.s.roots.get(&(file.to_string(), outside)) {
            return *found;
        }
        let test = self.s.conds.atom("test", "");
        let package = self.r.package_dir(file);
        let own = file.strip_prefix(&package).unwrap_or(file).trim_start_matches('/');
        let cond = if own.starts_with("tests/") { test } else { ALWAYS };
        let source = self.source(file);
        let id = self.s.modules.len();
        let dir = dir_of(file).to_string();
        self.add(Module { file: file.into(), source, scope: 0, parent: None, root: id, cond, path_dir: dir.clone(), dir, outside });
        self.s.roots.insert((file.to_string(), outside), id);
        id
    }

    /// `mod x { … }` ở phạm vi `scope` của file chứa `parent`.
    fn inline(&mut self, parent: ModId, scope: usize) -> ModId {
        let p = &self.s.modules[parent];
        let key = (parent, Rc::clone(&p.file), scope);
        if let Some(found) = self.s.children.get(&key) {
            return *found;
        }
        let name = p.source.scopes[scope].inline.last().cloned().unwrap_or_default();
        let dir = if p.dir.is_empty() { name } else { format!("{}/{name}", p.dir) };
        let module = Module {
            file: Rc::clone(&p.file),
            source: Rc::clone(&p.source),
            scope,
            parent: Some(parent),
            root: p.root,
            cond: p.cond,
            path_dir: dir.clone(),
            dir,
            outside: p.outside,
        };
        let id = self.add(module);
        self.s.children.insert(key, id);
        id
    }

    fn file_child(&mut self, parent: ModId, file: &str, by_path: bool, cond: Cond) -> Option<ModId> {
        const MAX_DEEP: usize = 64;
        let key = (parent, Rc::from(file), usize::MAX - cond as usize);
        if let Some(found) = self.s.children.get(&key) {
            return Some(*found);
        }
        // `#[path = "a.rs"] mod a;` viết trong chính `a.rs`: rustc cũng từ chối.
        let mut up = Some(parent);
        for _ in 0..MAX_DEEP {
            let Some(at) = up else { break };
            if &*self.s.modules[at].file == file && self.s.modules[at].scope == 0 {
                return None;
            }
            up = self.s.modules[at].parent;
        }
        if up.is_some() || cond == NEVER {
            return None;
        }
        let source = self.source(file);
        let path_dir = dir_of(file).to_string();
        let dir = match file.strip_suffix("/mod.rs") {
            _ if by_path => path_dir.clone(),
            Some(dir) => dir.to_string(),
            None => file.strip_suffix(".rs").unwrap_or(file).to_string(),
        };
        let Module { root, outside, .. } = self.s.modules[parent];
        let id = self.add(Module { file: file.into(), source, scope: 0, parent: Some(parent), root, cond, dir, path_dir, outside });
        self.s.children.insert(key, id);
        Some(id)
    }

    /// Các module mà `decl` khai, kèm điều kiện (tính từ gốc crate).
    fn declared(&mut self, parent: ModId, name: &str, decl: &Decl) -> Vec<(ModId, Cond)> {
        let cond = self.when(parent, decl.cond);
        match &decl.what {
            What::Inline(scope) => vec![(self.inline(parent, *scope), cond)],
            What::File { files, usual, .. } => {
                let mut out = Vec::new();
                for (file, when) in files {
                    let when = self.when(parent, *when);
                    let when = self.s.conds.and(cond, when);
                    let at = join(&self.s.modules[parent].path_dir, file).filter(|f| self.r.exists(f));
                    out.extend(at.and_then(|f| self.file_child(parent, &f, true, when)).map(|m| (m, when)));
                }
                let when = self.when(parent, *usual);
                let when = self.s.conds.and(cond, when);
                let at = self.usual_file(parent, name);
                out.extend(at.and_then(|f| self.file_child(parent, &f, false, when)).map(|m| (m, when)));
                out
            }
            _ => Vec::new(),
        }
    }

    fn usual_file(&self, parent: ModId, name: &str) -> Option<String> {
        let dir = &self.s.modules[parent].dir;
        let at = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
        self.r.first_file([format!("{at}.rs"), format!("{at}/mod.rs")])
    }

    /// Mọi module của gói `package`, theo file.
    fn placed(&mut self, package: &str) -> Rc<HashMap<String, Vec<ModId>>> {
        const MAX_MODULES: usize = 200_000;
        if let Some(found) = self.s.placed.get(package) {
            return Rc::clone(found);
        }
        let mut out: HashMap<String, Vec<ModId>> = HashMap::new();
        let mut todo: Vec<ModId> = self.r.package_roots(package).iter().map(|r| self.root(&r.file, false)).collect();
        let mut seen = 0;
        while let Some(m) = todo.pop() {
            seen += 1;
            if seen > MAX_MODULES {
                break;
            }
            let module = &self.s.modules[m];
            if module.scope == 0 {
                out.entry(module.file.to_string()).or_default().push(m);
            }
            let source = Rc::clone(&module.source);
            let mut names: Vec<_> = source.scopes[module.scope].decls.iter().collect();
            names.sort_by_key(|(name, _)| *name);
            for (name, decls) in names {
                for decl in decls.iter().filter(|d| matches!(d.what, What::Inline(_) | What::File { .. })) {
                    todo.extend(self.declared(m, name, decl).into_iter().map(|(m, _)| m));
                }
            }
        }
        for all in out.values_mut() {
            all.sort_unstable();
        }
        let out = Rc::new(out);
        self.s.placed.insert(package.to_string(), Rc::clone(&out));
        out
    }

    /// Các module mà `file` là file của chúng.
    fn modules_of(&mut self, file: &str) -> Vec<ModId> {
        let package = self.r.package_dir(file);
        if let Some(found) = self.placed(&package).get(file) {
            return found.clone();
        }
        // Không `mod` nào khai file này: xếp theo thư mục.
        let key = (usize::MAX, Rc::from(file), 0);
        if let Some(found) = self.s.children.get(&key) {
            return vec![*found];
        }
        let parent = self.parent_by_dir(file);
        let cond = self.s.modules[parent].cond;
        let Some(id) = self.file_child(parent, file, false, cond) else { return vec![parent] };
        self.s.children.insert(key, id);
        vec![id]
    }

    fn parent_by_dir(&mut self, file: &str) -> ModId {
        let root = self.r.crate_root(file);
        let own = file.strip_suffix("/mod.rs").unwrap_or(file);
        let dir = dir_of(own);
        let root_dir = root.as_ref().map_or(dir, |r| r.dir.as_str());
        if dir != root_dir && dir.len() > root_dir.len() {
            if let Some(up) = self.r.first_file([format!("{dir}.rs"), format!("{dir}/mod.rs")]).filter(|f| f != file) {
                return self.modules_of(&up)[0];
            }
            let up = self.parent_by_dir(&format!("{dir}.rs"));
            return self.empty(dir, Some(up));
        }
        match root.and_then(|r| r.file) {
            Some(root) => self.root(&root, false),
            None => self.empty(dir, None),
        }
    }

    /// Module không có file.
    fn empty(&mut self, dir: &str, parent: Option<ModId>) -> ModId {
        let key = (parent.unwrap_or(usize::MAX), Rc::from(dir), 1);
        if let Some(found) = self.s.children.get(&key) {
            return *found;
        }
        let id = self.s.modules.len();
        let root = parent.map_or(id, |p| self.s.modules[p].root);
        let source = Rc::new(crate::scan::rust_file("", "", &mut self.s.conds));
        let dir = dir.to_string();
        self.add(Module { file: "".into(), source, scope: 0, parent, root, cond: ALWAYS, path_dir: dir.clone(), dir, outside: false });
        self.s.children.insert(key, id);
        id
    }

    // ---- Tên trong một module ----

    fn value(&mut self, module: ModId, name: &str, user: Option<usize>) -> Vec<Binding> {
        let key = (module, Rc::from(name));
        let at = match self.s.keys.get(&key) {
            Some(at) => *at,
            None => {
                let at = self.s.entries.len();
                self.s.entries.push(Entry { module, name: key.1.clone(), found: Vec::new(), users: Vec::new(), waiting: true });
                self.s.keys.insert(key, at);
                self.queue.push_back(at);
                at
            }
        };
        match user {
            Some(user) => {
                let users = &mut self.s.entries[at].users;
                if !users.contains(&user) {
                    users.push(user);
                }
            }
            None => self.solve(),
        }
        self.s.entries[at].found.clone()
    }

    fn solve(&mut self) {
        while let Some(at) = self.queue.pop_front() {
            self.s.entries[at].waiting = false;
            let (module, name) = (self.s.entries[at].module, self.s.entries[at].name.clone());
            let old = std::mem::take(&mut self.s.entries[at].found);
            let mut found = old.clone();
            for new in self.names(module, &name, at) {
                self.merge(&mut found, new);
            }
            let same = found == old;
            self.s.entries[at].found = found;
            if same {
                continue;
            }
            for user in self.s.entries[at].users.clone() {
                if !std::mem::replace(&mut self.s.entries[user].waiting, true) {
                    self.queue.push_back(user);
                }
            }
        }
    }

    /// Một lượt tính: `name` trong `m` là gì, theo giá trị hiện có của các ô khác.
    fn names(&mut self, m: ModId, name: &str, at: usize) -> Vec<Binding> {
        let module = &self.s.modules[m];
        let (source, base) = (Rc::clone(&module.source), module.cond);
        let scope = &source.scopes[module.scope];
        let mut out = Vec::new();
        // Tên khai tại chỗ che tên từ glob; hàm không che module.
        let (mut types, mut values) = (NEVER, NEVER);
        let decls = scope.decls.get(name).map(Vec::as_slice).unwrap_or_default();
        for decl in decls {
            let cond = self.when(m, decl.cond);
            if cond == NEVER {
                continue;
            }
            let seen_by = (!decl.public).then_some(m);
            let covers = if matches!(decl.what, What::Value) { &mut values } else { &mut types };
            *covers = self.s.conds.or(*covers, cond);
            let ways = match &decl.what {
                What::Type => vec![Way { to: To::Item(m, false), cond, guess: false }],
                What::Value => vec![Way { to: To::Item(m, true), cond, guess: false }],
                What::Use(path) => self.follow(m, path, cond, Some(name), at),
                _ => {
                    let found = self.declared(m, name, decl);
                    if found.is_empty() {
                        // File do build sinh ra, hay nằm ngoài repo.
                        vec![Way { to: To::Item(m, false), cond, guess: true }]
                    } else {
                        found.into_iter().map(|(to, cond)| Way { to: To::Module(to), cond, guess: false }).collect()
                    }
                }
            };
            for Way { to, cond, guess } in ways {
                self.merge(&mut out, Binding { to, cond, seen_by, glob: false, guess });
            }
        }
        let (types, values) = (self.s.conds.not(types), self.s.conds.not(values));
        for glob in &scope.globs {
            let cond = self.when(m, glob.cond);
            for way in self.follow(m, &glob.target, cond, None, at) {
                match way.to {
                    To::Module(t) if t != m => {
                        for b in self.value(t, name, Some(at)) {
                            if !self.sees(m, b.seen_by) {
                                continue;
                            }
                            let cond = self.s.conds.and(way.cond, b.cond);
                            let free = if matches!(b.to, To::Item(_, true)) { values } else { types };
                            let cond = self.s.conds.and(cond, free);
                            let seen_by = if glob.public { b.seen_by } else { Some(m) };
                            self.merge(&mut out, Binding { cond, seen_by, glob: true, guess: b.guess || way.guess, ..b });
                        }
                    }
                    To::Crate(..) | To::Unsure(_) | To::Open => {
                        let cond = self.s.conds.and(way.cond, types);
                        let seen_by = (!glob.public).then_some(m);
                        self.merge(&mut out, Binding { to: To::Open, cond, seen_by, glob: true, guess: true });
                    }
                    _ => {}
                }
            }
        }
        // `mod x;` có thể nằm trong macro mà ta không đọc được; file thì có đó.
        if decls.is_empty()
            && let Some(file) = self.usual_file(m, name)
            && let Some(to) = self.file_child(m, &file, false, base)
        {
            self.merge(&mut out, Binding { to: To::Module(to), cond: base, seen_by: None, glob: false, guess: true });
        }
        out
    }

    fn merge(&mut self, out: &mut Vec<Binding>, new: Binding) {
        if new.cond == NEVER {
            return;
        }
        let same = |b: &&mut Binding| b.to == new.to && b.seen_by == new.seen_by && b.glob == new.glob && b.guess == new.guess;
        if let Some(old) = out.iter_mut().find(same) {
            old.cond = self.s.conds.or(old.cond, new.cond);
        } else if out.len() < MAX_WAYS {
            out.push(new);
        }
    }

    fn sees(&self, viewer: ModId, seen_by: Option<ModId>) -> bool {
        let Some(owner) = seen_by else { return true };
        let mut at = Some(viewer);
        while let Some(m) = at {
            if m == owner {
                return true;
            }
            at = self.s.modules[m].parent;
        }
        false
    }

    // ---- Đường dẫn ----

    /// Đích của một câu `use` ở tầng module, khi đang giải ô `at`.
    fn follow(&mut self, m: ModId, path: &UsePath, cond: Cond, own: Option<&str>, at: usize) -> Vec<Way> {
        let (first, rest) = path.path.split_once("::").unwrap_or((&path.path, ""));
        let start = match self.fixed(m, path, first, cond) {
            Some(way) => vec![way],
            None => self.first_in_module(m, first, cond, true, own.map(|_| path), Some(at)),
        };
        self.walk(start, rest, Some(at))
    }

    /// Đoạn đầu có nghĩa cố định: `crate`, `self`, `super`, `::a`.
    fn fixed(&mut self, m: ModId, path: &UsePath, first: &str, cond: Cond) -> Option<Way> {
        let to = match first {
            _ if path.external || path.rooted => return Some(self.external(m, first, cond)),
            "crate" => self.s.modules[m].root,
            "self" => m,
            "super" => self.s.modules[m].parent.unwrap_or(m),
            _ => return None,
        };
        Some(Way { to: To::Module(to), cond, guess: false })
    }

    /// Crate mà mã trong `m` gọi là `name`.
    fn external(&mut self, m: ModId, name: &str, cond: Cond) -> Way {
        let root = self.s.modules[m].root;
        if name == "self" {
            return Way { to: To::Module(root), cond, guess: false };
        }
        let file = self.s.modules[root].file.to_string();
        let lib = self.r.sibling(&file, name).and_then(|c| {
            let roots = self.r.package_roots(super::dir_of(&c.src));
            roots.iter().find(|r| r.lib).map(|r| r.file.clone())
        });
        match lib {
            Some(lib) if lib == file => Way { to: To::Module(root), cond, guess: false },
            Some(lib) => {
                let to = self.root(&lib, true);
                let cond = self.s.conds.and(cond, self.s.modules[to].cond);
                Way { to: To::Module(to), cond, guess: false }
            }
            None => Way { to: To::Crate(name.into(), Part::Whole), cond, guess: false },
        }
    }

    /// Đoạn đầu là một cái tên, tra trong module rồi tới các crate. `line`: đang đọc một
    /// câu `use`, nơi tên từ glob không che được crate đã khai (rustc báo lỗi mơ hồ).
    fn first_in_module(&mut self, m: ModId, name: &str, cond: Cond, line: bool, own: Option<&UsePath>, user: Option<usize>) -> Vec<Way> {
        let root = self.s.modules[m].root;
        let file = self.s.modules[root].file.to_string();
        let known = self.r.names_crate(&file, name);
        let mut out = Vec::new();
        let mut taken = NEVER;
        for b in self.value(m, name, user) {
            if matches!(b.to, To::Item(_, true)) || line && b.glob && known {
                continue;
            }
            let cond = self.s.conds.and(cond, b.cond);
            if cond != NEVER {
                if !b.guess && b.to != To::Open {
                    taken = self.s.conds.or(taken, b.cond);
                }
                out.push(Way { to: b.to, cond, guess: b.guess });
            }
        }
        // `use log::log;` tự đặt tên `log`: đoạn đầu vẫn là crate.
        let module = &self.s.modules[m];
        let source = Rc::clone(&module.source);
        let mut covered = NEVER;
        for decl in source.scopes[module.scope].decls.get(name).into_iter().flatten() {
            let itself = matches!(&decl.what, What::Use(path) if Some(path) == own || path.path.split("::").next() == Some(name));
            if !itself && !matches!(decl.what, What::Value) {
                let when = self.when(m, decl.cond);
                covered = self.s.conds.or(covered, when);
            }
        }
        if !line {
            covered = self.s.conds.or(covered, taken);
        }
        let rest = self.s.conds.not(covered);
        let rest = self.s.conds.and(cond, rest);
        if rest != NEVER {
            if known {
                let sure = covered == NEVER || line || self.stands_in(covered, name);
                let mut way = self.external(m, name, rest);
                if !sure {
                    way.to = To::Unsure(name.into());
                }
                out.push(way);
            } else if covered == NEVER {
                let mut way = self.external(m, name, rest);
                way.guess = true;
                out.push(way);
            } else if line || self.stands_in(covered, name) {
                out.push(Way { to: To::Unsure(name.into()), cond: rest, guess: false });
            }
        }
        out
    }

    /// Tên có ở điều kiện `cond` là bản thay cho crate `name`: khi thử nghiệm, hay khi
    /// không bật feature của crate đó.
    fn stands_in(&self, cond: Cond, name: &str) -> bool {
        self.s.conds.mentions(cond, |key, value| match key {
            "feature" => {
                let feature = value.rsplit('\0').next().unwrap_or(value);
                crate::scan::names_test(feature) || crate::scan::mentions(feature, name)
            }
            _ => crate::scan::names_test(key),
        })
    }

    fn walk(&mut self, mut ways: Vec<Way>, rest: &str, user: Option<usize>) -> Vec<Way> {
        let mut segments = rest.split("::").filter(|s| !s.is_empty()).peekable();
        while let Some(segment) = segments.next() {
            let last = segments.peek().is_none();
            let mut next: Vec<Way> = Vec::new();
            for way in ways {
                match way.to {
                    To::Module(m) if segment == "super" => {
                        let up = self.s.modules[m].parent.unwrap_or(m);
                        next.push(Way { to: To::Module(up), ..way });
                    }
                    To::Module(_) if segment == "self" => next.push(way),
                    To::Module(m) => self.step(m, segment, last, &way, user, &mut next),
                    To::Crate(name, _) => {
                        let part = if segment.starts_with(char::is_uppercase) { Part::Upper } else { Part::Lower };
                        next.push(Way { to: To::Crate(name, part), ..way });
                    }
                    _ => next.push(way),
                }
                if next.len() >= MAX_WAYS {
                    break;
                }
            }
            ways = next;
        }
        ways
    }

    fn step(&mut self, m: ModId, segment: &str, last: bool, way: &Way, user: Option<usize>, next: &mut Vec<Way>) {
        // Item mà module này đưa lại từ chỗ khác thì đích là chính module này; ở gốc crate
        // thì là nơi khai, không thì `lib.rs` thành chỗ rửa phụ thuộc.
        let root = self.s.modules[m].root;
        let front = self.s.modules[m].file != self.s.modules[root].file;
        // Luôn kèm phỏng đoán này, để giá trị của các ô chỉ thêm chứ không bớt.
        let missing = Way { to: To::Item(m, false), cond: way.cond, guess: true };
        for b in self.value(m, segment, user) {
            if !last && matches!(b.to, To::Item(_, true)) {
                continue;
            }
            let cond = self.s.conds.and(way.cond, b.cond);
            if cond == NEVER {
                continue;
            }
            let to = match b.to {
                To::Item(..) if front => To::Item(m, false),
                To::Crate(_, Part::Upper) if front => To::Item(m, false),
                To::Crate(_, Part::Lower) if front && last => To::Item(m, false),
                To::Open => To::Item(m, false),
                to => to,
            };
            let new = Way { to, cond, guess: way.guess || b.guess };
            if !next.iter().any(|w| w.to == new.to && w.cond == new.cond && w.guess == new.guess) {
                next.push(new);
            }
        }
        next.push(missing);
    }

    // ---- Phụ thuộc của một file ----

    fn deps(&mut self, file: &str) -> Vec<RustDep> {
        let source = self.source(file);
        let modules = self.modules_of(file);
        let mut out = Vec::new();
        let mut told: HashMap<String, Vec<Resolved>> = HashMap::new();
        for used in [true, false] {
            for r in source.refs.iter().filter(|r| (r.written != Written::Direct) == used) {
                let mut ways = Vec::new();
                for &m in &modules {
                    ways.extend(self.targets(m, &source, r));
                }
                let targets = self.settle(ways, file);
                let spec = shown(&source, r);
                let seen = told.entry(spec.trim_start_matches(':').to_string()).or_default();
                if !used && targets.iter().all(|t| seen.contains(t)) {
                    continue;
                }
                seen.extend(targets.iter().cloned());
                out.push(RustDep { line: r.line, spec, targets });
            }
        }
        out.sort_by_key(|d| d.line);
        out
    }

    /// Module viết lồng chứa phạm vi `scope`.
    fn enclosing(&mut self, m: ModId, source: &RustFile, scope: usize) -> ModId {
        let mut at = scope;
        while !source.scopes[at].module {
            at = source.scopes[at].outer.unwrap_or(0);
        }
        match source.scopes[at].outer {
            Some(outer) => {
                let parent = self.enclosing(m, source, outer);
                self.inline(parent, at)
            }
            None => m,
        }
    }

    fn targets(&mut self, m: ModId, source: &RustFile, r: &PathRef) -> Vec<Way> {
        let inside = self.enclosing(m, source, r.scope);
        let base = self.s.modules[m].cond;
        let cond = self.when(m, r.cond);
        // Câu `use` ở nhánh không bao giờ có vẫn được báo.
        let cond = if cond == NEVER { base } else { cond };
        self.path(inside, source, r.scope, &r.target, cond, r.written != Written::Direct, 0)
    }

    /// Đích của một đường dẫn viết ở phạm vi `scope`, có thể nằm trong thân hàm.
    fn path(&mut self, m: ModId, source: &RustFile, scope: usize, path: &UsePath, cond: Cond, line: bool, depth: usize) -> Vec<Way> {
        const MAX_CHAIN: usize = 16;
        let (first, rest) = path.path.split_once("::").unwrap_or((&path.path, ""));
        if let Some(way) = self.fixed(m, path, first, cond) {
            return self.walk(vec![way], rest, None);
        }
        let mut out = Vec::new();
        let mut cond = cond;
        let mut at = scope;
        while !source.scopes[at].module && depth < MAX_CHAIN && cond != NEVER {
            let block = &source.scopes[at];
            let outer = block.outer.unwrap_or(0);
            let mut covered = NEVER;
            for decl in block.decls.get(first).into_iter().flatten() {
                let when = self.s.conds.and(cond, decl.cond);
                let itself = matches!(&decl.what, What::Use(p) if p == path);
                if when == NEVER || itself || matches!(decl.what, What::Value) {
                    continue;
                }
                covered = self.s.conds.or(covered, decl.cond);
                match &decl.what {
                    // `use log::log;` tự đặt tên `log`: đoạn đầu tra ở ngoài khối.
                    What::Use(p) => {
                        let from = if p.path.split("::").next() == Some(first) { outer } else { at };
                        out.extend(self.path(m, source, from, p, when, true, depth + 1));
                    }
                    What::Inline(scope) => {
                        let to = self.inline(m, *scope);
                        out.push(Way { to: To::Module(to), cond: when, guess: false });
                    }
                    _ => out.push(Way { to: To::Item(m, false), cond: when, guess: false }),
                }
            }
            for glob in &block.globs {
                let when = self.s.conds.and(cond, glob.cond);
                for way in self.path(m, source, outer, &glob.target, when, true, depth + 1) {
                    match way.to {
                        To::Module(t) => {
                            for b in self.value(t, first, None) {
                                let when = self.s.conds.and(way.cond, b.cond);
                                if when != NEVER && self.sees(m, b.seen_by) && !matches!(b.to, To::Item(_, true)) {
                                    if !b.guess {
                                        covered = self.s.conds.or(covered, b.cond);
                                    }
                                    out.push(Way { to: b.to, cond: when, guess: b.guess });
                                }
                            }
                        }
                        To::Crate(..) | To::Unsure(_) => out.push(Way { to: To::Open, cond: way.cond, guess: true }),
                        _ => {}
                    }
                }
            }
            let rest = self.s.conds.not(covered);
            cond = self.s.conds.and(cond, rest);
            at = outer;
        }
        if cond != NEVER {
            let own = line.then_some(path);
            out.extend(self.first_in_module(m, first, cond, line, own, None));
        }
        self.name_unsure(m, first, &mut out);
        self.walk(out, rest, None)
    }

    /// Tên có thể tới từ một glob không đọc được: chỉ là crate khi `Cargo.toml` khai một
    /// gói tên gần giống.
    fn name_unsure(&mut self, m: ModId, first: &str, ways: &mut Vec<Way>) {
        if !ways.iter().any(|w| w.to == To::Open) {
            return;
        }
        ways.retain(|w| w.to != To::Open);
        let file = self.s.modules[self.s.modules[m].root].file.to_string();
        if self.r.near_crate(&file, first) {
            return;
        }
        for way in ways.iter_mut().filter(|w| w.guess && matches!(w.to, To::Crate(..))) {
            way.to = To::Unsure(first.into());
        }
    }

    /// Các đích cuối cùng của một đường dẫn, gộp từ mọi module của file.
    fn settle(&self, ways: Vec<Way>, file: &str) -> Vec<Resolved> {
        let sure = ways.iter().any(|w| !w.guess);
        let mut out = Vec::new();
        for way in ways.into_iter().filter(|w| !w.guess || !sure) {
            let found = match way.to {
                To::Module(m) | To::Item(m, _) => match &*self.s.modules[m].file {
                    own if own == file || own.is_empty() => Resolved::Internal,
                    other => Resolved::Path(other.to_string()),
                },
                To::Crate(name, _) => Resolved::Package(name.to_string()),
                To::Unsure(name) => Resolved::Uncertain(name.to_string()),
                To::Open => continue,
            };
            if !out.contains(&found) {
                out.push(found);
            }
        }
        out
    }
}

/// Đường dẫn để in ra: tên nhập bằng `use` trong cùng file thì thay bằng đường dẫn đã
/// nhập, tên crate thì có `::` dẫn đầu.
fn shown(source: &RustFile, r: &PathRef) -> String {
    const MAX_SEGMENTS: usize = 64;
    let inline = |scope: usize| -> Vec<&str> { source.scopes[scope].inline.iter().map(String::as_str).collect() };
    let written = crate::scan::from_file_module(&r.target.path, &inline(r.scope));
    let (first, rest) = written.split_once("::").unwrap_or((&written, ""));
    if r.written != Written::Direct || matches!(first, "crate" | "self" | "super") {
        return written;
    }
    let mut at = Some(r.scope).filter(|_| !r.target.rooted);
    let mut seen = HashSet::new();
    while let Some(scope) = at.filter(|s| seen.len() < MAX_SEGMENTS && seen.insert(*s)) {
        for decl in source.scopes[scope].decls.get(first).into_iter().flatten() {
            let path = match &decl.what {
                What::Use(path) => crate::scan::from_file_module(&path.path, &inline(scope)),
                What::Inline(_) | What::File { .. } => crate::scan::from_file_module(&format!("self::{first}"), &inline(scope)),
                _ => continue,
            };
            return format!("{path}::{rest}");
        }
        at = source.scopes[scope].outer.filter(|_| !source.scopes[scope].module);
    }
    format!("::{written}")
}
