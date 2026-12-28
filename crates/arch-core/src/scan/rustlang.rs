//! Rust.
//!
//! Khó hơn các ngôn ngữ còn lại vì `use crate::a::b::c` là đường dẫn **logic**
//! trong cây module, không phải đường dẫn file. Phần đoán xem đoạn nào là
//! module và đoạn nào là tên item thuộc về bước phân giải; ở đây chỉ trích ra
//! đường dẫn đầy đủ.
//!
//! Lexer đã gộp `a::b::c` thành một từ nhờ `path_separator`, và dừng trước
//! `::{` và `::*`. Phần còn lại của một câu `use` là một cây: ngoặc nhọn lồng
//! nhau, `self`, `*`, `as`. Đọc nó như một cây, không phải một danh sách từ —
//! bản đọc theo danh sách từng coi tên sau `as` là một thành viên, và quên tiền
//! tố của ngoặc lồng.

use super::{Cfg, Glob, Import, Shadow, Term, Terms, When, exclusive, rustmacro};
use super::lexer::{Tok, Token};
use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Một lá của cây `use`: đường dẫn tới thứ được nhập, và tên nó mang trong phạm
/// vi. `None` khi là `*` hoặc `as _` — không đưa tên nào vào.
#[derive(Default)]
pub(super) struct Leaf {
    pub path: String,
    pub name: Option<String>,
    pub line: usize,
    /// Nằm ở tầng ngoài cùng của file, không trong thân hàm hay `mod` lồng nào.
    /// Chỉ những tên này vào phạm vi của module file.
    top: bool,
    /// `use a::*`.
    pub glob: bool,
    /// `use ::a::b`, `extern crate a`: đoạn đầu chắc chắn là crate.
    rooted: bool,
    scope: usize,
    /// `extern crate`.
    external: bool,
}

pub fn extract(toks: &[Token]) -> Vec<Import> {
    let Walked { leaves, uses, direct, scopes, .. } = walk(toks);
    // Tra tên sau khi đọc hết file: item trong Rust dùng được trước chỗ khai.
    let direct = uses
        .into_iter()
        .flat_map(|u| u.through_name(&scopes))
        .chain(direct.into_iter().flat_map(|d| d.imports(&scopes)));
    let mut out: Vec<Import> =
        leaves.into_iter().filter(|l| !l.path.is_empty()).map(|l| l.import(&scopes)).collect();
    let used: HashSet<String> = out.iter().map(|i| i.spec.clone()).collect();
    // Cùng một đường dẫn viết ở hai module có thể là hai thứ khác nhau.
    let mut seen = HashSet::new();
    for import in direct {
        // `use a::b` đã nói thì `::a::b()` viết thẳng không nói thêm gì.
        // Import theo nhánh `cfg` mang chính chữ của câu `use`, chỉ khác nhánh, và không
        // thay được import chính cùng đường dẫn ở dòng dưới.
        let arm = import.other_arm.then(|| import.shadowed_by.clone());
        if (arm.is_some() || !used.contains(import.spec.trim_start_matches(':')))
            && seen.insert((import.spec.clone(), import.globs.clone(), import.macros_in.clone(), import.shadow, arm))
        {
            out.push(import);
        }
    }
    // Sắp ổn định: các lá của cùng một `use` giữ thứ tự viết.
    out.sort_by_key(|i| i.line);
    out
}

/// Các câu `use` nối nhau trong một file: `use crate::redis; use redis::x; use
/// x::Y;`. Dừng ở tên khai ở hai nhánh `cfg`.
struct Chain {
    /// Các tên ở giữa.
    passes: Vec<String>,
    last: String,
    rooted: bool,
    split: bool,
    /// Phạm vi để tra đoạn đầu của `last`.
    scope: usize,
}

impl Chain {
    /// `scope` là nơi khai `target`, không phải nơi dùng: trong `fn f() { use std::net;
    /// use http::x; }` với `use net::http;` ở ngoài hàm thì `net` là tên ở ngoài.
    fn of(target: &Target, scopes: &Scopes, scope: usize) -> Chain {
        /// Số tên nối tiếp nhau được lần trong một file.
        const MAX_NAMES: usize = 8;

        let mut chain =
            Chain { passes: Vec::new(), last: target.path.clone(), rooted: target.rooted, split: target.split, scope };
        for _ in 0..MAX_NAMES {
            let first = chain.last.split("::").next().unwrap_or(&chain.last);
            if chain.rooted || chain.split || matches!(first, "crate" | "self" | "super") {
                break;
            }
            let Found::Name(target, _, home) = scopes.find(chain.scope, first) else { break };
            // `use log::log;` tự đặt tên `log`: đoạn đầu vẫn là crate.
            if target.path.split("::").next() == Some(first) {
                break;
            }
            let next = format!("{}{}", target.path, &chain.last[first.len()..]);
            (chain.rooted, chain.split, chain.scope) = (target.rooted, target.split, home);
            chain.passes.push(std::mem::replace(&mut chain.last, next));
        }
        chain
    }

    /// Mọi đường dẫn mà `target` chỉ tới khi nó, hay một tên trên đường đi, khai ở
    /// nhiều nhánh `cfg`: `#[cfg(unix)] use crate::sys as k; #[cfg(windows)] use
    /// ::winapi as k;` cho cả hai. Rỗng khi không có tên nào như thế.
    fn arms(target: &Target, scopes: &Scopes, scope: usize) -> Vec<(Arm, usize)> {
        const MAX_STEPS: usize = 64;

        // `(nhánh, phạm vi để tra đoạn đầu, đã qua một tên nhiều nhánh, các tên đã qua)`.
        // `mod alloc; use alloc::alloc;` ở hai nhánh: gặp lại tên đã qua thì dừng.
        let passed = vec![std::ptr::from_ref(target)];
        let mut todo: Vec<_> =
            target.arms().map(|arm| (arm, scope, !target.others.is_empty(), passed.clone())).collect();
        let mut out: Vec<(Arm, usize)> = Vec::new();
        let mut at = 0;
        while let Some((arm, scope, forked, mut passed)) = todo.get(at).cloned() {
            at += 1;
            let first = arm.path.split("::").next().unwrap_or(&arm.path);
            let next = match scopes.find(scope, first) {
                _ if arm.rooted || matches!(first, "crate" | "self" | "super") => None,
                Found::Name(t, _, home)
                    if t.path.split("::").next() != Some(first) && !passed.contains(&std::ptr::from_ref(t)) =>
                {
                    Some((t, home))
                }
                _ => None,
            };
            let Some((target, home)) = next else {
                if forked && !out.iter().any(|(a, _)| a.written() == arm.written()) {
                    out.push((arm, scope));
                }
                continue;
            };
            passed.push(std::ptr::from_ref(target));
            for next in target.arms() {
                if todo.len() < MAX_STEPS && !exclusive(&arm.terms, &next.terms) {
                    let terms = both(&arm.terms, &next.terms);
                    let path = format!("{}{}", next.path, &arm.path[first.len()..]);
                    todo.push((Arm { path, terms, ..next }, home, forked || !target.others.is_empty(), passed.clone()));
                }
            }
        }
        out
    }

    fn written(&self) -> String {
        if self.rooted { format!("::{}", self.last) } else { self.last.clone() }
    }
}

impl Leaf {
    /// `use redis::X` không có `::` dẫn đầu thì `redis` có thể là module khai ở
    /// ngay đây (`mod redis;`, `gen! { redis }`), hay tới từ một glob. Trùng tên
    /// với crate đã khai thì rustc không cho, nên bước phân giải ưu tiên crate.
    fn import(self, scopes: &Scopes) -> Import {
        let first = self.path.split("::").next().unwrap_or_default();
        let import = Import { external: self.external, rooted: self.rooted, ..Import::local(self.path.as_str(), self.line) };
        if self.rooted || matches!(first, "crate" | "self" | "super") {
            return import;
        }
        match scopes.find(self.scope, first) {
            // `use log::log;` tự đặt tên `log`: đoạn đầu vẫn là crate.
            Found::Name(t, ..) if t.path.split("::").next() == Some(first) => import,
            Found::Name(t, when, home) => {
                let chain = Chain::of(t, scopes, home);
                let import =
                    Import { shadowed_by: Some(chain.written()), passes: chain.passes, split: chain.split, terms: t.terms.clone(), ..import };
                match &t.wrapped {
                    _ if when != When::Always || t.gated.is_some() => Import { shadow: Shadow::Sometimes, ..import },
                    Some(module) => Import { shadow: Shadow::Wrapped, macros_in: vec![module.clone()], ..import },
                    None => Import { shadow: Shadow::Always, ..import },
                }
            }
            Found::Local => Import { shadow: Shadow::Always, ..import },
            Found::Outside(globs, macros_in) => Import { globs, macros_in, ..import },
        }
    }
}

/// Kiểu có sẵn cũng viết được `u32::MAX`, `str::from_utf8`.
const PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
    "f16", "f32", "f64", "f128",
];

/// `#[rustfmt::skip]`, `#[allow(clippy::all)]`: tên công cụ, không phải crate.
const TOOLS: &[&str] = &["rustfmt", "clippy", "rustdoc", "miri", "diagnostic"];

/// `(tên, đường dẫn)` cho mọi tên mà một `use` đưa vào phạm vi, kể cả `use`
/// trong thân hàm hay `mod` lồng, sau khi bung ngoặc nhọn: `use
/// pb::kv_server::{Kv, KvServer}` cho `(Kv, pb::kv_server::Kv)` và `(KvServer,
/// pb::kv_server::KvServer)`.
pub(crate) fn uses(toks: &[Token]) -> Vec<(String, String)> {
    leaves(toks).into_iter().filter_map(|l| Some((l.name?, l.path))).collect()
}

/// `(tên, đường dẫn)` cho mỗi tên mà file này đưa vào phạm vi bằng `use` hoặc
/// `extern crate`. `use ::a::b` giữ `::`.
pub fn bindings(toks: &[Token]) -> Vec<(String, String)> {
    let path = |l: &Leaf| if l.rooted && !l.external { format!("::{}", l.path) } else { l.path.clone() };
    leaves(toks).into_iter().filter(|l| l.top).filter_map(|l| Some((l.name.clone()?, path(&l)))).collect()
}

fn leaves(toks: &[Token]) -> Vec<Leaf> {
    walk(toks).leaves
}

/// Một tên ở tầng ngoài cùng của module.
#[derive(Debug, Clone)]
pub struct ModuleName {
    /// Đường dẫn tính từ module này; `None` là kiểu khai tại chỗ.
    pub path: Option<String>,
    /// Có `pub`, kể cả `pub(crate)`. Không thì chỉ module con thấy.
    pub public: bool,
    pub when: When,
    /// Còn một đường dẫn khác ở nhánh `cfg` khác.
    pub split: bool,
    /// Khi `split`: đường dẫn ở mọi nhánh đọc được.
    pub arms: Vec<String>,
    /// Điều kiện của từng nhánh trong `arms`.
    pub arm_terms: Vec<Terms>,
}

/// Tên của một module có thân nằm trong file.
#[derive(Debug, Default)]
pub struct Module {
    pub names: HashMap<String, ModuleName>,
    pub globs: Vec<Glob>,
    /// Lời gọi macro ở tầng module.
    pub calls: Vec<MacroCall>,
    /// Có `include!`: còn những tên không đọc được.
    pub includes: bool,
    /// Hàm, hằng khai tại chỗ, và nó có `pub` không. Để riêng vì chúng không che
    /// một module hay crate trùng tên.
    pub items: HashMap<String, bool>,
    /// Các module con có `#[path]`.
    pub placed: HashMap<String, Placed>,
    /// Điều kiện `cfg` của các module con chỉ có ở một số cấu hình.
    pub mods: HashMap<String, Terms>,
}

/// Nơi `#[path = "…"]` đặt một module con.
#[derive(Debug, Default, Clone)]
pub struct Placed {
    /// Như được viết, theo thứ tự, kèm điều kiện; nhiều cái khi mỗi nhánh `cfg` một file.
    pub files: Vec<(String, Terms)>,
    /// Có cấu hình mà module ở chỗ thường lệ: `#[cfg_attr(windows, path = "w.rs")]`.
    pub plain: bool,
    /// `#[path = "thư_mục"] mod x { … }`.
    pub inline: bool,
}

/// `gen! { redis, pub kafka => "x" }` ở tầng module.
#[derive(Debug, Clone, Default)]
pub struct MacroCall {
    /// Như được viết: `gen`, `crate::gen`.
    pub path: String,
    pub cfg: Cfg,
    pub args: Vec<Token>,
    /// Dài hơn [`MAX_MACRO_ARGS`]: `args` chỉ còn mỗi chữ một lần.
    pub long: bool,
    /// Từ đứng ở chỗ của một tên module: `redis`, `kafka`.
    pub names: HashSet<String>,
}

#[derive(Debug, Default)]
pub struct ModuleNames {
    /// `self` là module của chính file; `self::a::b` là `mod` viết lồng. Đường
    /// dẫn bên trong đều đã đổi về module của file.
    pub modules: HashMap<String, Module>,
    /// `(tên mới, crate)` của `extern crate a as b;` ở tầng ngoài cùng. Trong
    /// file gốc thì tên mới dùng được ở cả crate.
    pub renamed_crates: Vec<(String, String)>,
    pub macros: HashMap<String, Vec<MacroRules>>,
    /// Module con có `#[macro_use]`: `self::net`. Macro khai trong đó dùng được ở
    /// module này.
    pub macro_use: HashSet<String>,
}

/// Một `macro_rules!`.
#[derive(Debug, Clone)]
pub struct MacroRules {
    /// Module chứa nó: `self`, `self::tests`.
    pub module: String,
    /// `#[macro_export]`.
    pub exported: bool,
    pub def: Rc<rustmacro::MacroDef>,
}

/// Glob không biết đưa vào tên gì. Có nó thì bước phân giải không được kết luận
/// rằng một tên lạ là crate.
pub const UNKNOWN_GLOB: &str = "*";

fn unknown_glob() -> Glob {
    Glob { path: UNKNOWN_GLOB.to_string(), ..Glob::default() }
}

/// Lời gọi macro nhiều token hơn thế này thì không khai triển.
const MAX_MACRO_ARGS: usize = 4096;
/// Số tên trong tham số của một lời gọi macro được xét làm đầu một đường dẫn.
const MAX_HEADS: usize = 256;

/// Macro của thư viện chuẩn và vài macro quen thuộc không bao giờ sinh module.
const PLAIN_MACROS: &[&str] = &["thread_local", "lazy_static", "compile_error", "macro_rules", "include", "bitflags"];

pub fn module_names(toks: &[Token]) -> ModuleNames {
    let toks = &join_paths(toks);
    let Walked { mut scopes, renamed_crates, rules, macro_use, .. } = walk_joined(toks);
    let modules = std::mem::take(&mut scopes.modules)
        .into_iter()
        .map(|(path, at)| {
            let names = std::mem::take(&mut scopes.names[at])
                .into_iter()
                .map(|(name, e)| {
                    let when = e.target.as_ref().map_or(When::Always, |t| t.when(&name));
                    let split = e.target.as_ref().is_some_and(|t| t.split);
                    let (arms, arm_terms) = match &e.target {
                        Some(t) if !t.others.is_empty() => t.arms().map(|a| (a.written(), a.terms)).unzip(),
                        _ => Default::default(),
                    };
                    (name, ModuleName { path: e.target.map(|t| t.written()), public: e.public, when, split, arms, arm_terms })
                })
                .collect();
            let calls = std::mem::take(&mut scopes.calls[at])
                .into_iter()
                .map(|c| {
                    let args = toks.get(c.open + 1..c.end).unwrap_or_default();
                    let long = args.len() > MAX_MACRO_ARGS;
                    let mut names = c.names;
                    let args = if long {
                        let mut seen = HashSet::new();
                        args.iter().filter(|t| matches!(&t.tok, Tok::Word(w) if seen.insert(w))).cloned().collect()
                    } else {
                        args.to_vec()
                    };
                    if long {
                        names.extend(args.iter().filter_map(|t| if let Tok::Word(w) = &t.tok { Some(w.clone()) } else { None }));
                    }
                    MacroCall { path: c.path, cfg: c.cfg, args, long, names }
                })
                .collect();
            let includes = scopes.includes.contains(&at);
            let globs = std::mem::take(&mut scopes.globs[at]);
            let items = scopes.items.remove(&at).unwrap_or_default();
            let mut placed = scopes.placed.remove(&at).unwrap_or_default();
            placed.retain(|_, p| !p.files.is_empty());
            let mut mods = scopes.mods.remove(&at).unwrap_or_default();
            mods.retain(|_, terms| !terms.is_empty());
            (path, Module { names, globs, calls, includes, items, placed, mods })
        })
        .collect();
    let mut macros: HashMap<String, Vec<MacroRules>> = HashMap::new();
    for r in rules {
        let def = rustmacro::read(toks.get(r.open + 1..r.end.saturating_sub(1)).unwrap_or_default());
        macros.entry(r.name).or_default().push(MacroRules { module: r.module, exported: r.exported, def: Rc::new(def) });
    }
    ModuleNames { modules, renamed_crates, macros, macro_use }
}

struct Walked {
    leaves: Vec<Leaf>,
    /// Câu `use` mở đầu bằng một tên không phải từ khoá.
    uses: Vec<Direct>,
    /// Đường dẫn viết thẳng.
    direct: Vec<Direct>,
    invocations: Vec<Invocation>,
    scopes: Scopes,
    renamed_crates: Vec<(String, String)>,
    rules: Vec<Rules>,
    macro_use: HashSet<String>,
}

/// Chỗ khai một `macro_rules!`; thân chỉ đọc khi cần.
struct Rules {
    name: String,
    module: String,
    exported: bool,
    open: usize,
    end: usize,
}

/// Tên khai trong từng cặp `{ }`. Tên ở khối trong che tên ở khối ngoài, và
/// dừng ở ranh giới module: tên của `mod t { }` không thấy được từ ngoài, và
/// `mod t { }` không thấy tên của module chứa nó.
///
/// Không theo ranh giới này thì một mock cùng tên trong `mod tests` đủ để che
/// một crate ở cả file.
struct Scopes {
    /// Phạm vi ngoài của mỗi phạm vi; `None` ở gốc file và ở thân `mod`.
    outer: Vec<Option<usize>>,
    open: Vec<usize>,
    names: Vec<HashMap<String, Entry>>,
    /// Mỗi `use …::*` trong phạm vi đó.
    globs: Vec<Vec<Glob>>,
    /// Lời gọi macro ở mỗi module; phạm vi khác thì rỗng.
    calls: Vec<Vec<Call>>,
    /// Các module có `include!`.
    includes: HashSet<usize>,
    /// Xem [`Module::items`] và [`Module::placed`].
    items: HashMap<usize, HashMap<String, bool>>,
    placed: HashMap<usize, HashMap<String, Placed>>,
    mods: HashMap<usize, HashMap<String, Terms>>,
    /// Điều kiện của mỗi phạm vi, tính từ module chứa nó.
    terms: Vec<Terms>,
    /// Phạm vi → các nhánh `if #[cfg(…)]` đã đọc trong đó đều không đúng.
    passed: HashMap<usize, Vec<Term>>,
    /// Điều kiện của phạm vi này, gồm cả các phạm vi ngoài cùng module.
    cfgs: Vec<Cfg>,
    /// Đường dẫn của mỗi module có thân nằm trong file này → phạm vi của nó.
    modules: HashMap<String, usize>,
    /// Chiều ngược của `modules`; rỗng ở phạm vi không phải module.
    paths: Vec<String>,
    kinds: Vec<Block>,
    /// Nhánh cuối của macro `cfg`: `else { … }`, `_ => { … }`.
    last: Vec<bool>,
    /// Nơi các glob của mỗi phạm vi dẫn tới, tính một lần khi cần.
    reach: Vec<OnceCell<Reach>>,
}

/// Cặp `{ }` mở một phạm vi là gì.
#[derive(Clone, Copy, PartialEq)]
enum Block {
    Module,
    Function,
    /// `cfg_if! { … }`, `cfg_select! { … }`.
    CfgMacro,
    Macro,
    /// Một nhánh của macro bọc item: `if #[cfg(x)] { … }`, `else { … }`, và
    /// `unix => { … }` ngay trong `cfg_…!`.
    Arm,
    /// Thân của `macro_rules!`.
    Rules,
    Other,
}

/// `mod x { }` ở đây thuộc về đâu.
#[derive(PartialEq)]
enum Home {
    /// Module chứa nó, dù qua một macro bọc ngoài.
    Module,
    /// Chỉ khối này thấy.
    Block,
    /// Không biết: thân của `macro_rules!`, hay một khối lạ trong macro.
    Unknown,
}

struct Call {
    path: String,
    cfg: Cfg,
    open: usize,
    end: usize,
    names: HashSet<String>,
}

#[derive(Default)]
struct Reach {
    /// Phạm vi đó, rồi các module trong file, kèm điều kiện của các glob dẫn tới.
    inside: Vec<(usize, Cfg)>,
    /// Glob ra ngoài file.
    outside: Vec<Glob>,
}

#[derive(Default)]
struct Entry {
    /// Thứ mà tên đại diện (tên nhập bằng `use`, module con), hay `None`: kiểu
    /// khai tại chỗ.
    target: Option<Target>,
    public: bool,
}

/// Kết quả tra một tên.
enum Found<'a> {
    /// Kèm phạm vi khai tên đó: các tên trong đường dẫn của nó tính từ đấy.
    Name(&'a Target, When, usize),
    /// Kiểu khai tại chỗ.
    Local,
    /// Không có trong file; có thể tới từ các glob này, hay do macro gọi trong
    /// các module này sinh ra.
    Outside(Vec<Glob>, Vec<String>),
}

#[derive(Clone)]
struct Target {
    path: String,
    /// Do `use` đưa vào, và câu `use` đó đã là một phụ thuộc.
    used: bool,
    cfg: Cfg,
    /// `#[cfg(…)]` đứng trước, hay nhánh chứa nó.
    gated: Option<Gate>,
    /// Ở cấu hình khác, cũng tên này là crate: `use redis;` ở nhánh kia.
    crate_too: bool,
    /// Khai trong một macro bọc ngoài của module này. Macro đó có thể tự thêm
    /// `#[cfg(test)]`; xem [`Shadow::Wrapped`].
    wrapped: Option<String>,
    /// Gộp từ hai bản khai có đường dẫn khác nhau.
    split: bool,
    /// `use ::redis;`: đoạn đầu chắc chắn là crate.
    rooted: bool,
    /// Đường dẫn ở các nhánh `cfg` khác.
    others: Vec<Arm>,
    /// Điều kiện của `path`.
    terms: Terms,
}

/// Đường dẫn của một tên ở một nhánh `cfg`.
#[derive(Clone)]
struct Arm {
    path: String,
    rooted: bool,
    /// Như [`Target::used`].
    used: bool,
    terms: Terms,
}

impl Arm {
    fn written(&self) -> String {
        if self.rooted { format!("::{}", self.path) } else { self.path.clone() }
    }
}

/// Điều kiện của một tên, chỉ đủ để so hai điều kiện: chữ của nó dài tuỳ ý, mà
/// mỗi tên giữ một bản.
#[derive(Clone, Copy, PartialEq)]
enum Gate {
    Attribute {
        text: u64,
        /// Phần trong ngoặc khi cả điều kiện là `not(…)`.
        negated: Option<u64>,
    },
    Arm { at: usize, macro_at: usize, last: bool },
}

impl Target {
    fn arm(&self) -> Arm {
        Arm { path: self.path.clone(), rooted: self.rooted, used: self.used, terms: self.terms.clone() }
    }

    fn arms(&self) -> impl Iterator<Item = Arm> {
        std::iter::once(self.arm()).chain(self.others.iter().cloned())
    }

    /// Đường dẫn như được viết, giữ `::` dẫn đầu.
    fn written(&self) -> String {
        if self.rooted { format!("::{}", self.path) } else { self.path.clone() }
    }

    fn when(&self, name: &str) -> When {
        // `if #[cfg(unix)] { use redis; } else { use crate::m::redis; }`: nhánh
        // kia là crate thật.
        match self.cfg.when(name) {
            _ if self.crate_too => When::Elsewhere,
            When::Perhaps if self.used && self.cfg.branches > 0 => When::Elsewhere,
            when => when,
        }
    }

    /// Cùng một tên khai ở hai cấu hình (`#[cfg(unix)] mod x; #[cfg(windows)] mod
    /// x;`) thì coi như luôn có. Mock thì chỉ khi bên kia là `not(test)`.
    fn covers(&self, other: &Target) -> bool {
        let (Some(a), Some(b)) = (self.gated, other.gated) else { return false };
        let opposite = match (a, b) {
            (Gate::Attribute { text: a, negated: not_a }, Gate::Attribute { text: b, negated: not_b }) => {
                not_a == Some(b) || not_b == Some(a)
            }
            (Gate::Arm { macro_at: a, last: last_a, .. }, Gate::Arm { macro_at: b, last: last_b, .. }) => {
                a == b && (last_a || last_b)
            }
            _ => false,
        };
        a != b && (opposite || !self.cfg.test && !other.cfg.test)
    }

    /// Điều kiện còn lại của một tên khai ở cả hai: `all(unix, not(x))` và
    /// `all(windows, not(x))` thì vẫn là `not(x)`.
    fn shared(&self, other: &Target) -> Cfg {
        let (a, b) = (&self.cfg, &other.cfg);
        let arms = matches!((self.gated, other.gated), (Some(Gate::Arm { .. }), Some(Gate::Arm { .. })));
        Cfg {
            test: a.test && b.test,
            without: a.without.iter().filter(|f| b.without.contains(f)).cloned().collect(),
            branches: a.branches.min(b.branches).saturating_sub(u8::from(arms)),
            never: a.never && b.never,
        }
    }

    /// Gộp hai bản khai của `name`; `keep_old` chọn đường dẫn.
    fn merge(old: Target, new: Target, name: &str, keep_old: impl FnOnce(&Target, &Target, bool) -> bool) -> Target {
        /// Số nhánh khác được giữ cho một tên.
        const MAX_ARMS: usize = 32;

        let covered = old.covers(&new);
        let shared = covered.then(|| old.shared(&new));
        let gated = old.gated.is_some() || new.gated.is_some();
        // `if #[cfg(x)] { extern crate redis; } else { mod redis { } }`.
        let mixed = gated && (old.path == name) != (new.path == name);
        let crate_too = mixed || old.crate_too || new.crate_too;
        // `mod fill; use fill::fill;`: một module và một hàm, cả hai đều có.
        let split = old.split || new.split || gated && old.path != new.path;
        let keep = if mixed { new.path == name } else { keep_old(&old, &new, covered) };
        let (mut out, mut lost) = if keep { (old, new) } else { (new, old) };
        let mut others = std::mem::take(&mut out.others);
        others.append(&mut lost.others);
        // `mixed`: `crate_too` đã nói nhánh kia là crate.
        if gated && !mixed {
            others.push(lost.arm());
        } else {
            out.terms = Terms::default();
        }
        for arm in others {
            // Cùng một đường dẫn ở hai nhánh thì chỉ còn các điều kiện chung.
            if out.written() == arm.written() {
                out.terms = shared_terms(&out.terms, &arm.terms);
            } else if let Some(known) = out.others.iter_mut().find(|known| known.written() == arm.written()) {
                known.terms = shared_terms(&known.terms, &arm.terms);
            } else if out.others.len() < MAX_ARMS {
                out.others.push(arm);
            }
        }
        if let Some(cfg) = shared {
            out.cfg = cfg;
            out.gated = None;
        }
        out.crate_too = crate_too;
        out.split = split;
        out
    }
}

impl Scopes {
    fn new() -> Self {
        Scopes {
            outer: vec![None],
            open: vec![0],
            names: vec![HashMap::new()],
            globs: vec![Vec::new()],
            calls: vec![Vec::new()],
            includes: HashSet::new(),
            items: HashMap::new(),
            placed: HashMap::new(),
            mods: HashMap::new(),
            terms: vec![Terms::default()],
            passed: HashMap::new(),
            cfgs: vec![Cfg::default()],
            modules: HashMap::from([("self".to_string(), 0)]),
            paths: vec!["self".to_string()],
            kinds: vec![Block::Module],
            last: vec![false],
            reach: vec![OnceCell::new()],
        }
    }

    fn current(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    /// Quá [`MAX_SCOPES`] tầng thì dùng chung phạm vi đang mở, để việc tra tên
    /// không dài theo độ lồng của mã đối kháng.
    fn enter(&mut self, kind: Block, cfg: &Cfg, last: bool, terms: &Terms) {
        let mut at = self.current();
        if self.open.len() < MAX_SCOPES {
            self.outer.push((kind != Block::Module).then_some(at));
            self.kinds.push(kind);
            self.last.push(last);
            self.names.push(HashMap::new());
            self.globs.push(Vec::new());
            self.calls.push(Vec::new());
            self.paths.push(String::new());
            self.cfgs.push(if kind == Block::Module { cfg.clone() } else { cfg.and(&self.cfgs[at]) });
            self.terms.push(if kind == Block::Module { Terms::default() } else { both(terms, &self.terms[at]) });
            self.reach.push(OnceCell::new());
            at = self.outer.len() - 1;
        }
        self.open.push(at);
    }

    /// Điều kiện của nhánh mở ở `i`: của chính nó, và mọi nhánh trước trong cùng chuỗi
    /// `if … else if …` đều không đúng.
    fn arm_terms(&mut self, toks: &[Token], i: usize) -> Terms {
        let passed = self.passed.entry(self.current()).or_default();
        let own = attributes(toks, i);
        // `if` đứng ngay trước `#[…]` đầu tiên.
        let start = i - own.iter().map(|a| a.len() + 3).sum::<usize>().min(i);
        let chained = |at: usize| at >= 1 && next_word(toks, at - 1) == Some("else");
        let follows = if own.is_empty() {
            chained(i)
        } else {
            start >= 1 && next_word(toks, start - 1) == Some("if") && chained(start - 1)
        };
        if !follows {
            passed.clear();
        }
        let mut out = terms(toks, i).to_vec();
        out.extend(passed.iter().take(MAX_PASSED));
        if let [one] = own[..]
            && next_word(one, 0) == Some("cfg")
            && one.len() > 3
        {
            read_terms(&one[2..one.len() - 1], false, 0, passed);
        }
        out.into()
    }

    /// Trả về loại của khối vừa đóng.
    fn leave(&mut self) -> Block {
        let kind = self.kinds[self.current()];
        if self.open.len() > 1 {
            self.open.pop();
        }
        kind
    }

    fn declare(&mut self, name: &str, public: bool, target: Option<Target>) {
        let at = self.current();
        let slot = self.names[at].entry(name.to_string()).or_default();
        slot.public |= public;
        if let Some(new) = target {
            // Hàm và module trùng tên được (`mod b; use b::b;`), và chỉ module
            // đứng trước `::`. `mod` khai tại chỗ thì chắc; giữa hai câu `use`
            // thì `b` chứa `b::b`.
            let keep = |old: &Target, new: &Target, covered: bool| {
                let (was, is) = (old.when(name), new.when(name));
                if was != is && !covered {
                    return is > was;
                }
                new.used && (!old.used || new.path.strip_prefix(&old.path).is_some_and(|r| r.starts_with("::")))
            };
            slot.target = Some(match slot.target.take() {
                Some(old) => Target::merge(old, new, name, keep),
                None => new,
            });
        }
    }

    /// `mod x;` nằm trong một khối thì khối đó là macro (`cfg_if!`), vì trong
    /// thân hàm không khai được module có file riêng: tên thuộc về module.
    fn declare_in_module(&mut self, name: &str, public: bool, target: Option<Target>) {
        let at = self.module();
        let slot = match self.names[at].entry(name.to_string()) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(Entry { target, public });
                return;
            }
            std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
        };
        slot.public |= public;
        let (Some(new), Some(old)) = (target, slot.target.take()) else { return };
        // Bản luôn có thắng bản chỉ có ở một cấu hình.
        slot.target = Some(Target::merge(old, new, name, |old, new, covered| covered || new.when(name) >= old.when(name)));
    }

    /// Phạm vi của module chứa phạm vi đang mở.
    fn module(&self) -> usize {
        let mut at = self.current();
        while let Some(outer) = self.outer[at] {
            at = outer;
        }
        at
    }

    /// Đang ở trong macro bọc item của module (`cfg_net! { use crate::net; }`):
    /// tên khai ở đây cả module thấy.
    fn wrapped(&self) -> bool {
        self.in_block() && self.home() == Home::Module
    }

    /// Nhánh `cfg` của macro bọc ngoài đang mở, nếu có.
    fn branch(&self) -> Option<Gate> {
        let mut at = self.current();
        while let Some(outer) = self.outer[at] {
            if self.kinds[at] == Block::Arm {
                return Some(Gate::Arm { at, macro_at: outer, last: self.last[at] });
            }
            at = outer;
        }
        None
    }

    fn in_block(&self) -> bool {
        self.outer[self.current()].is_some()
    }

    fn home(&self) -> Home {
        let mut at = self.current();
        if self.outer[at].is_none() {
            return Home::Module;
        }
        let (mut wrapped, mut other) = (false, false);
        while let Some(outer) = self.outer[at] {
            match self.kinds[at] {
                Block::Rules => return Home::Unknown,
                Block::Function => return Home::Block,
                Block::Macro | Block::CfgMacro => wrapped = true,
                // `static ref A: u8 = { use …; … }` trong `lazy_static!`.
                Block::Other => other = true,
                Block::Arm | Block::Module => {}
            }
            at = outer;
        }
        match (wrapped, other) {
            (false, _) => Home::Block,
            (true, false) => Home::Module,
            (true, true) => Home::Unknown,
        }
    }

    fn find(&self, from: usize, name: &str) -> Found<'_> {
        let mut at = Some(from);
        let mut outside: Vec<Glob> = Vec::new();
        let mut macros_in: Vec<String> = Vec::new();
        while let Some(scope) = at {
            at = self.outer[scope];
            // Phần lớn khối không khai gì.
            if self.names[scope].is_empty() && self.globs[scope].is_empty() && self.calls[scope].is_empty() {
                continue;
            }
            let reach = self.reach[scope].get_or_init(|| self.reach_of(scope));
            if let Some((e, cfg, home)) =
                reach.inside.iter().find_map(|(m, c)| self.names[*m].get(name).map(|e| (e, c, *m)))
            {
                let when = |t: &Target| cfg.when(name).max(t.when(name));
                return e.target.as_ref().map_or(Found::Local, |t| Found::Name(t, when(t), home));
            }
            for (m, _) in &reach.inside {
                if !self.calls[*m].is_empty() && !macros_in.contains(&self.paths[*m]) {
                    macros_in.push(self.paths[*m].clone());
                }
            }
            for glob in &reach.outside {
                if outside.len() < MAX_GLOBS && !outside.contains(glob) {
                    outside.push(glob.clone());
                }
            }
        }
        if outside.len() == MAX_GLOBS {
            outside.push(unknown_glob());
        }
        Found::Outside(outside, macros_in)
    }

    fn reach_of(&self, scope: usize) -> Reach {
        let mut reach = Reach { inside: vec![(scope, Cfg::default())], outside: Vec::new() };
        let mut steps = 0;
        let mut at = 0;
        while let Some((scope, cfg)) = reach.inside.get(at).cloned() {
            at += 1;
            for glob in &self.globs[scope] {
                steps += 1;
                let cfg = cfg.and(&glob.cfg);
                let glob = Glob { cfg: cfg.clone(), ..glob.clone() };
                let full = match self.modules.get(&glob.path) {
                    Some(m) if reach.inside.iter().any(|(old, _)| old == m) => false,
                    Some(m) => {
                        reach.inside.push((*m, cfg));
                        reach.inside.len() > MAX_GLOBS
                    }
                    None if reach.outside.contains(&glob) => false,
                    None => {
                        reach.outside.push(glob);
                        reach.outside.len() >= MAX_GLOBS
                    }
                };
                if full || steps >= MAX_GLOB_STEPS {
                    reach.outside.truncate(MAX_GLOBS - 1);
                    reach.outside.push(unknown_glob());
                    return reach;
                }
            }
        }
        reach
    }
}

/// `use a::*` này có thể đưa vào một tên module hay crate không. Thư viện chuẩn
/// không có gì trùng tên crate ngoài; `use Kind::*` chỉ đưa vào biến thể.
pub(super) fn brings_modules(glob: &str) -> bool {
    let first = glob.split("::").next().unwrap_or_default();
    let last = glob.rsplit("::").next().unwrap_or_default();
    !matches!(first, "std" | "core" | "alloc") && !last.starts_with(char::is_uppercase)
}

/// Gộp đường dẫn viết rời: `crate :: b`, `crate::/* c */b`. Lexer chỉ gộp khi
/// các ký tự liền nhau.
pub(crate) fn join_paths(toks: &[Token]) -> Cow<'_, [Token]> {
    /// Từ khoá đứng trước được một đường dẫn mở đầu bằng `::`.
    const BEFORE_PATH: &[&str] = &[
        "as", "async", "await", "box", "break", "const", "dyn", "else", "extern", "for", "if", "impl", "in", "let",
        "loop", "match", "move", "mut", "pub", "raw", "ref", "return", "static", "unsafe", "use", "where", "while",
        "yield",
    ];
    let split = |i: usize, before: Option<&Token>| {
        is_punct(toks, i, ':')
            && is_punct(toks, i + 1, ':')
            && next_word(toks, i + 2).is_some()
            && matches!(before, Some(Token { tok: Tok::Word(w), .. }) if !BEFORE_PATH.contains(&w.as_str()))
    };
    // Mã qua rustfmt không có chỗ nào như vậy: khỏi chép cả dãy token.
    let Some(first) = (1..toks.len()).find(|&i| split(i, toks.get(i - 1))) else {
        return Cow::Borrowed(toks);
    };
    let mut out = toks[..first].to_vec();
    let mut i = first;
    while i < toks.len() {
        if split(i, out.last())
            && let Some(next) = next_word(toks, i + 2)
            && let Some(Token { tok: Tok::Word(word), .. }) = out.last_mut()
        {
            word.push_str("::");
            word.push_str(next);
            i += 3;
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    Cow::Owned(out)
}

/// Dấu `{` ở `i`, không phải thân hàm, mở khối gì. `closed` là khối vừa đóng
/// trước nó, `inside` là khối chứa nó.
fn block_kind(toks: &[Token], i: usize, closed: Block, inside: Block) -> Block {
    let arrow = i >= 2 && is_punct(toks, i - 1, '>') && is_punct(toks, i - 2, '=');
    if i >= 2 && is_punct(toks, i - 1, '!') && let Some(name) = next_word(toks, i - 2) {
        let name = name.rsplit("::").next().unwrap_or(name);
        if name.starts_with("cfg_") { Block::CfgMacro } else { Block::Macro }
    } else if i >= 3 && is_punct(toks, i - 2, '!') && next_word(toks, i - 3) == Some("macro_rules") {
        Block::Rules
    } else if arrow && inside == Block::CfgMacro
        || i >= 1 && next_word(toks, i - 1) == Some("else") && closed == Block::Arm
        || closes_attribute(toks, i)
    {
        Block::Arm
    } else {
        Block::Other
    }
}

/// Ngay trước `i` là một `#[…]`: `if #[cfg(unix)] {`.
pub(super) fn closes_attribute(toks: &[Token], i: usize) -> bool {
    /// Điều kiện `cfg` dài hơn thế này thì coi như khối thường.
    const MAX_BACK: usize = 256;

    if i == 0 || !is_punct(toks, i - 1, ']') {
        return false;
    }
    let mut level = 0usize;
    for at in (i.saturating_sub(MAX_BACK)..i).rev() {
        if is_punct(toks, at, ']') {
            level += 1;
        } else if is_punct(toks, at, '[') {
            level -= 1;
            if level == 0 {
                return at > 0 && is_punct(toks, at - 1, '#');
            }
        }
    }
    false
}

/// Điều kiện của thứ ở `i` (`use`, `mod`, hay `{` của `if #[cfg(…)] {`).
///
/// `#[cfg(feature = "redis")] use crate::store::redis;` không để lại gì trong
/// [`Cfg`]: mọi chỗ dùng `redis` cũng nằm sau feature đó.
fn condition(toks: &[Token], i: usize) -> (Cfg, Option<Gate>) {
    let mut cfg = Cfg::default();
    let mut all: Vec<&[Token]> = Vec::new();
    for a in attributes(toks, i) {
        if next_word(a, 0) != Some("cfg") || a.len() < 3 {
            continue;
        }
        match verdict(&a[2..a.len() - 1], 0) {
            Some(true) => continue,
            Some(false) => cfg.never = true,
            None => read_cfg(&a[1..], &mut cfg),
        }
        all.push(&a[2..a.len() - 1]);
    }
    let negated = match all[..] {
        [one] if next_word(one, 0) == Some("not") && rustmacro::group_end(one, 1) == Some(one.len()) => {
            Some(hash_of(&[&one[2..one.len() - 1]]))
        }
        _ => None,
    };
    let gate = (!all.is_empty()).then(|| Gate::Attribute { text: hash_of(&all), negated });
    (cfg, gate)
}

/// Số điều kiện đơn giữ lại cho một tên.
const MAX_TERMS: usize = 48;
/// Số điều kiện của các nhánh trước được giữ cho một nhánh.
const MAX_PASSED: usize = 32;

pub fn both(a: &Terms, b: &Terms) -> Terms {
    if a.is_empty() || b.is_empty() {
        return if a.is_empty() { b.clone() } else { a.clone() };
    }
    a.iter().chain(b.iter().filter(|t| !a.contains(t))).take(MAX_TERMS).copied().collect()
}

pub fn shared_terms(a: &Terms, b: &Terms) -> Terms {
    a.iter().filter(|t| b.contains(t)).copied().collect()
}

/// Các điều kiện đơn của thứ ở `i`.
fn terms(toks: &[Token], i: usize) -> Terms {
    let mut out = Vec::new();
    for a in attributes(toks, i) {
        if next_word(a, 0) == Some("cfg") && a.len() > 3 {
            read_terms(&a[2..a.len() - 1], true, 0, &mut out);
        }
    }
    out.truncate(MAX_TERMS);
    out.into()
}

fn named(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

/// Chỉ có khi dịch với `cfg(test)`.
pub fn needs_test(terms: &[Term]) -> bool {
    let test = named("test");
    terms.iter().any(|t| t.key == test && t.yes)
}

/// Bỏ `test`, và các điều kiện ghép nhắc tới nó.
pub fn without_test(terms: &[Term]) -> Terms {
    let test = named("test");
    terms.iter().filter(|t| t.key != test && t.value != WITH_TEST).copied().collect()
}

/// `value` của `any(a, b)`, `not(all(a, b))`: có nhắc tới `test` hay không.
const WITH_TEST: u64 = 1;
const COMPOSITE: u64 = 2;

fn read_terms(toks: &[Token], yes: bool, depth: usize, out: &mut Vec<Term>) {
    const MAX_DEPTH: usize = 8;
    const SINGLE: &[&str] = &["target_os", "target_arch", "target_env", "target_endian", "target_pointer_width", "target_vendor"];

    let Some(word) = next_word(toks, 0).filter(|_| depth < MAX_DEPTH) else { return };
    // Mọi hệ có `unix` hoặc `windows`, không có cả hai.
    let family = |value: &str| Term { key: named("family"), value: named(value), yes, single: true };
    if let Some(Tok::Str(value)) = toks.get(2).map(|t| &t.tok).filter(|_| toks.len() == 3 && is_punct(toks, 1, '=')) {
        match (word, value.as_str()) {
            ("target_family", "unix" | "windows") => out.push(family(value)),
            _ => out.push(Term { key: named(word), value: named(value), yes, single: SINGLE.contains(&word) }),
        }
        match (word, value.as_str()) {
            ("target_os", "windows") if yes => out.push(family("windows")),
            ("target_os", "linux" | "macos" | "ios" | "android" | "freebsd" | "netbsd" | "openbsd" | "dragonfly") if yes => {
                out.push(family("unix"));
            }
            _ => {}
        }
        return;
    }
    if toks.len() == 1 {
        out.push(match word {
            "unix" | "windows" => family(word),
            _ => Term { key: named(word), value: 0, yes, single: false },
        });
        return;
    }
    if rustmacro::group_end(toks, 1) != Some(toks.len()) {
        return;
    }
    let inner = &toks[2..toks.len() - 1];
    match word {
        "not" => return read_terms(predicates(inner).first().copied().unwrap_or_default(), !yes, depth + 1, out),
        "all" if yes => predicates(inner).into_iter().for_each(|part| read_terms(part, yes, depth + 1, out)),
        "any" if !yes => predicates(inner).into_iter().for_each(|part| read_terms(part, yes, depth + 1, out)),
        _ => {}
    }
    // `any(a, b)` và `not(any(a, b))`.
    let test = toks.iter().any(|t| matches!(&t.tok, Tok::Word(w) if w == "test"));
    out.push(Term { key: hash_of(&[toks]), value: if test { WITH_TEST } else { COMPOSITE }, yes, single: false });
}

/// Điều kiện `cfg` này luôn đúng, không bao giờ đúng, hay tùy cấu hình (`None`).
fn verdict(toks: &[Token], depth: usize) -> Option<bool> {
    const MAX_DEPTH: usize = 16;

    let word = next_word(toks, 0)?;
    if toks.len() == 1 {
        return match word {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
    }
    if depth > MAX_DEPTH || rustmacro::group_end(toks, 1) != Some(toks.len()) {
        return None;
    }
    let parts = predicates(&toks[2..toks.len() - 1]);
    let mut all = parts.iter().map(|part| verdict(part, depth + 1));
    // `wanted` ở một điều kiện con là đủ; nếu không thì mọi điều kiện con phải ngược lại.
    let mut decided = |wanted: bool| {
        let mut unsure = false;
        for found in &mut all {
            match found {
                Some(found) if found == wanted => return Some(wanted),
                None => unsure = true,
                _ => {}
            }
        }
        (!unsure).then_some(!wanted)
    };
    match word {
        "all" => decided(false),
        "any" => decided(true),
        "not" => parts.first().and_then(|part| verdict(part, depth + 1)).map(|v| !v),
        _ => None,
    }
}

/// Các điều kiện con, cách nhau bằng dấu phẩy.
fn predicates(toks: &[Token]) -> Vec<&[Token]> {
    let mut level = 0usize;
    let mut comma = |t: &Token| {
        match t.tok {
            Tok::Punct('(') => level += 1,
            Tok::Punct(')') => level = level.saturating_sub(1),
            _ => {}
        }
        level == 0 && t.tok == Tok::Punct(',')
    };
    toks.split(|t| comma(t)).filter(|part| !part.is_empty()).collect()
}

fn hash_of(parts: &[&[Token]]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in parts {
        for t in *part {
            match &t.tok {
                Tok::Word(w) => (0, w).hash(&mut hasher),
                Tok::Str(s) => (1, s).hash(&mut hasher),
                Tok::Punct(c) => (2, c).hash(&mut hasher),
                _ => 3.hash(&mut hasher),
            }
        }
        4.hash(&mut hasher);
    }
    hasher.finish()
}

pub(super) fn has_attribute(toks: &[Token], i: usize, name: &str) -> bool {
    attributes(toks, i).iter().any(|a| next_word(a, 0) == Some(name))
}

/// Phần trong ngoặc vuông của các `#[…]` đứng ngay trước item ở `i`.
pub(super) fn attributes(toks: &[Token], i: usize) -> Vec<&[Token]> {
    /// Thuộc tính dài hơn thế này, hay nhiều hơn thế này, thì thôi.
    const MAX_BACK: usize = 256;
    const MAX_ATTRIBUTES: usize = 16;

    let mut out = Vec::new();
    let mut end = i;
    if end >= 1 && next_word(toks, end - 1) == Some("pub") {
        end -= 1;
    } else if end >= 4 && is_punct(toks, end - 1, ')') {
        let Some(open) = (end.saturating_sub(6)..end - 1).rev().find(|&k| is_punct(toks, k, '(')) else { return out };
        if open == 0 || next_word(toks, open - 1) != Some("pub") {
            return out;
        }
        end = open - 1;
    }
    while end >= 1 && is_punct(toks, end - 1, ']') && out.len() < MAX_ATTRIBUTES {
        let mut level = 0usize;
        let Some(open) = (end.saturating_sub(MAX_BACK)..end).rev().find(|&k| {
            level += usize::from(is_punct(toks, k, ']'));
            level -= usize::from(is_punct(toks, k, '['));
            level == 0
        }) else {
            break;
        };
        if open == 0 || !is_punct(toks, open - 1, '#') {
            break;
        }
        out.push(&toks[open + 1..end - 1]);
        end = open - 1;
    }
    out
}

fn read_cfg(toks: &[Token], cfg: &mut Cfg) {
    /// Tên feature dài hơn thế này thì cắt; crates.io chỉ nhận tên gói 64 ký tự.
    const MAX_FEATURE: usize = 80;

    let mut level = 0usize;
    let mut negated: Option<usize> = None;
    for (i, t) in toks.iter().enumerate() {
        match &t.tok {
            Tok::Punct('(') => {
                if negated.is_none() && i > 0 && next_word(toks, i - 1) == Some("not") {
                    negated = Some(level);
                }
                level += 1;
            }
            Tok::Punct(')') => {
                level = level.saturating_sub(1);
                if negated == Some(level) {
                    negated = None;
                }
            }
            Tok::Word(w) if negated.is_none() && w == "test" => cfg.test = true,
            Tok::Str(s) if negated.is_none() && names_test(s) => cfg.test = true,
            Tok::Str(s)
                if negated.is_some()
                    && !names_test(s)
                    && cfg.without.len() < Cfg::MAX_FEATURES
                    && i >= 2
                    && next_word(toks, i - 2) == Some("feature") =>
            {
                cfg.without.push(s.chars().take(MAX_FEATURE).collect());
            }
            _ => {}
        }
    }
}

/// `cfg_test! { … }` tự thêm `#[cfg(test)]`; `cfg_not_test!`, `testing::w!` thì
/// không.
pub(super) fn wraps_test(path: &str) -> bool {
    let name = path.rsplit("::").next().unwrap_or(path);
    names_test(name) && !name.split('_').any(|w| w == "not")
}

/// `mock`, `test-util`, `cfg_test`; không phải `latest`, `attestation`.
pub(crate) fn names_test(name: &str) -> bool {
    const WORDS: &[&str] =
        &["test", "tests", "testing", "mock", "mocks", "mocked", "fake", "fakes", "stub", "stubs"];
    name.split(|c: char| !c.is_alphanumeric()).any(|w| WORDS.contains(&w))
}

/// Dấu `{` ở `i` trong khai báo hàm là tham số hằng (`Foo<{ N }>`), không phải
/// thân hàm.
pub(super) fn const_argument(toks: &[Token], i: usize) -> bool {
    const MAX_LEN: usize = 16;
    let Some(close) = (i + 1..i + MAX_LEN).find(|&k| is_punct(toks, k, '}')) else { return false };
    let after = |c| is_punct(toks, close + 1, c);
    after('>') || after(',') && i > 0 && (is_punct(toks, i - 1, '<') || is_punct(toks, i - 1, ','))
}

/// Các tên đứng riêng trong ngoặc mở ở `open`, như `redis` trong `gen! { redis,
/// pub kafka => "x" }`, và vị trí ngoặc đóng. Thân hàm trong đó thì bỏ qua: biến
/// không phải tên module.
pub(super) fn macro_names(toks: &[Token], open: usize, out: &mut HashSet<String>) -> usize {
    let mut level = 0usize;
    // Đã thấy `fn tên` ở độ sâu này, chưa tới thân.
    let mut signature: Option<usize> = None;
    // Độ sâu ngay ngoài thân hàm đang đọc.
    let mut body: Option<usize> = None;
    let mut i = open;
    while let Some(token) = toks.get(i) {
        match &token.tok {
            Tok::Punct(c @ ('{' | '(' | '[')) => {
                if *c == '{' && signature == Some(level) && !const_argument(toks, i) {
                    signature = None;
                    body = body.or(Some(level));
                }
                level += 1;
            }
            Tok::Punct('}' | ')' | ']') => {
                level -= 1;
                if level == 0 {
                    return i;
                }
                if body == Some(level) {
                    body = None;
                }
                if signature.is_some_and(|s| level < s) {
                    signature = None;
                }
            }
            Tok::Punct(';') if signature == Some(level) => signature = None,
            Tok::Word(w) if w == "fn" => {
                if next_word(toks, i + 1).is_some() {
                    signature = Some(level);
                }
            }
            Tok::Word(w) if body.is_none() && !w.contains("::") && !w.starts_with(char::is_uppercase) => {
                let starts = matches!(&toks[i - 1].tok, Tok::Punct('{' | '(' | '[' | ',' | ';'))
                    || next_word(toks, i - 1) == Some("pub");
                let ends = matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Punct('}' | ')' | ']' | ',' | ';' | ':' | '=' | '{')));
                if starts && ends {
                    out.insert(w.clone());
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

/// Tên mà `fn`, `const`, `static` ở `i` khai.
pub(super) fn item_name<'a>(toks: &'a [Token], i: usize, word: &str) -> Option<&'a str> {
    let name = match word {
        "fn" => next_word(toks, i + 1)?,
        "const" | "static" => {
            let at = i + 1 + usize::from(next_word(toks, i + 1) == Some("mut"));
            next_word(toks, at).filter(|_| is_punct(toks, at + 1, ':'))?
        }
        _ => return None,
    };
    (name != "_").then_some(name)
}

/// Vị trí của từ khoá đầu tiên trong `const unsafe extern "C" fn`.
pub(super) fn before_qualifiers(toks: &[Token], mut i: usize) -> usize {
    while i > 0
        && (matches!(next_word(toks, i - 1), Some("const" | "async" | "unsafe" | "safe" | "extern"))
            || matches!(toks[i - 1].tok, Tok::Str(_)) && i > 1 && next_word(toks, i - 2) == Some("extern"))
    {
        i -= 1;
    }
    i
}

/// Các file mà `#[path]` đặt trước `mod` ở `i` chỉ tới, và có cái nào luôn áp dụng
/// không (không nằm trong `cfg_attr`).
fn placed_at(toks: &[Token], i: usize, outer: &Terms) -> (Vec<(String, Terms)>, bool) {
    let mut files = Vec::new();
    let mut always = false;
    // `attributes` đi ngược từ `mod` lên.
    for a in attributes(toks, i).into_iter().rev() {
        if !matches!(next_word(a, 0), Some("path" | "cfg_attr")) {
            continue;
        }
        let mut own = Vec::new();
        if next_word(a, 0) == Some("cfg_attr") && a.len() > 3 {
            predicates(&a[2..a.len() - 1]).first().into_iter().for_each(|cond| read_terms(cond, true, 0, &mut own));
        }
        let terms = both(&own.into(), outer);
        for k in 0..a.len() {
            if next_word(a, k) == Some("path")
                && is_punct(a, k + 1, '=')
                && let Some(Tok::Str(file)) = a.get(k + 2).map(|t| &t.tok)
            {
                files.push((file.clone(), terms.clone()));
                always |= k == 0;
            }
        }
    }
    (files, always)
}

/// Câu ở `i` (`use`, `mod`) có `pub` hay `pub(…)` đứng trước không.
pub(super) fn is_public(toks: &[Token], i: usize) -> bool {
    if i >= 1 && next_word(toks, i - 1) == Some("pub") {
        return true;
    }
    i >= 1
        && is_punct(toks, i - 1, ')')
        && (2..=5).any(|n| i > n && is_punct(toks, i - n, '(') && next_word(toks, i - n - 1) == Some("pub"))
}

/// Lá của mọi câu `use`, và mọi đường dẫn viết thẳng ngoài `use`:
/// `crate::b::g()`, `x: super::T`, `serde_json::json!(…)`.
///
/// Với `crate::`, `self::`, `super::` thì chắc chắn. Với `a::b`, tra `a` theo
/// phạm vi: tên nhập bằng `use` thì thay bằng đường dẫn đã nhập (`use
/// crate::net; net::http::f()` là `crate::net::http::f`), module con thì
/// thành `self::a`, kiểu khai tại chỗ thì bỏ, còn lại là crate `a`. Tên mở đầu
/// bằng chữ hoa là kiểu, không phải crate.
///
/// Tên có thể tới từ `use super::*` thì `a::b` được ghi là `::a::b` kèm các
/// glob đó, để bước phân giải lần theo và đối chiếu với `Cargo.toml`.
fn walk(toks: &[Token]) -> Walked {
    walk_joined(&join_paths(toks))
}

fn walk_joined(toks: &[Token]) -> Walked {
    let mut out: Vec<Leaf> = Vec::new();
    let mut direct: Vec<Direct> = Vec::new();
    let mut uses: Vec<Direct> = Vec::new();
    let mut invocations = Vec::new();
    let mut scopes = Scopes::new();
    let mut renamed_crates = Vec::new();
    let mut depth = 0usize;
    // `mod tên { ... }` đang mở, kèm độ sâu ngoặc ngay bên ngoài nó.
    let mut inline: Vec<(String, usize)> = Vec::new();
    // Đã thấy `fn tên`, chưa tới thân; số là độ sâu `(` và `[` từ đó: trong
    // `[u8; { N }]` thì `;` chưa hết khai báo và `{` chưa phải thân.
    let mut signature: Option<usize> = None;
    // Độ sâu `{` ở chỗ khai `fn` đó. `fn $n() $b` trong `macro_rules!` không có
    // thân; ra khỏi khối chứa nó là hết.
    let mut signature_depth = 0;
    let mut closed = Block::Other;
    // Hết macro ngoài cùng đang đọc.
    let mut macro_end = 0;
    let mut rules = Vec::new();
    let mut rules_end = 0;
    let mut macro_use = HashSet::new();
    let mut i = 0;
    while i < toks.len() {
        let word = match &toks[i].tok {
            Tok::Punct('{') => {
                depth += 1;
                let function = signature == Some(0) && !const_argument(toks, i);
                if function {
                    signature = None;
                }
                let kind = if function { Block::Function } else { block_kind(toks, i, closed, scopes.kinds[scopes.current()]) };
                let cfg = match kind {
                    Block::Arm => Cfg { branches: 1, ..condition(toks, i).0 },
                    Block::Macro | Block::CfgMacro => {
                        Cfg { test: next_word(toks, i - 2).is_some_and(wraps_test), ..Cfg::default() }
                    }
                    _ => Cfg::default(),
                };
                let last = i > 0 && next_word(toks, i - 1) == Some("else") || i > 2 && next_word(toks, i - 3) == Some("_");
                let terms = if kind == Block::Arm { scopes.arm_terms(toks, i) } else { Terms::default() };
                scopes.enter(kind, &cfg, last, &terms);
                i += 1;
                continue;
            }
            Tok::Punct('}') => {
                depth = depth.saturating_sub(1);
                if depth < signature_depth {
                    signature = None;
                }
                closed = scopes.leave();
                if inline.last().is_some_and(|(_, outer)| *outer == depth) {
                    inline.pop();
                }
                i += 1;
                continue;
            }
            Tok::Word(word) => word.as_str(),
            Tok::Punct(c) => {
                signature = match (signature, c) {
                    (Some(n), '[' | '(') => Some(n + 1),
                    (Some(n), ']' | ')') => Some(n.saturating_sub(1)),
                    (Some(0), ';') => None,
                    (same, _) => same,
                };
                i += 1;
                continue;
            }
            _ => {
                i += 1;
                continue;
            }
        };
        if word == "fn" && next_word(toks, i + 1).is_some() {
            signature = Some(0);
            signature_depth = depth;
        }
        if let Some(name) = item_name(toks, i, word)
            && scopes.home() == Home::Module
        {
            let public = is_public(toks, before_qualifiers(toks, i));
            *scopes.items.entry(scopes.module()).or_default().entry(name.to_string()).or_default() |= public;
        }
        // Lời gọi lồng trong macro bọc ngoài (`cfg_net! { gen! { redis } }`) cũng
        // tính, trừ khi macro ngoài quá dài: mỗi lời gọi đọc hết phần của nó.
        if word == "macro_rules"
            && i >= rules_end
            && is_punct(toks, i + 1, '!')
            && let Some(name) = next_word(toks, i + 2)
            && scopes.home() == Home::Module
        {
            rules_end = rustmacro::group_end(toks, i + 3).unwrap_or(toks.len());
            // `#[macro_use] mod t { … }` đưa macro ra module ngoài.
            let mut module = scopes.paths[scopes.module()].clone();
            while macro_use.contains(&module)
                && let Some((outer, _)) = module.rsplit_once("::")
            {
                module.truncate(outer.len());
            }
            rules.push(Rules {
                name: name.to_string(),
                module,
                exported: has_attribute(toks, i, "macro_export"),
                open: i + 3,
                end: rules_end,
            });
        }
        if is_punct(toks, i + 1, '!')
            && matches!(toks.get(i + 2).map(|t| &t.tok), Some(Tok::Punct('(' | '[' | '{')))
            && !rustmacro::is_plain(word)
        {
            let module = scopes.paths[scopes.module()].clone();
            invocations.push(Invocation { path: word.to_string(), module, scope: scopes.current(), open: i + 2 });
        }
        if (i >= macro_end || macro_end - i <= MAX_MACRO_ARGS / 4)
            && is_punct(toks, i + 1, '!')
            && ['{', '(', '['].iter().any(|c| is_punct(toks, i + 2, *c))
            && scopes.home() == Home::Module
        {
            let mut names = HashSet::new();
            let end = macro_names(toks, i + 2, &mut names);
            macro_end = macro_end.max(end);
            let name = word.rsplit("::").next().unwrap_or(word);
            if name == "include" {
                scopes.includes.insert(scopes.module());
            }
            if !PLAIN_MACROS.contains(&name) {
                let at = scopes.module();
                let cfg = condition(toks, i).0.and(&scopes.cfgs[scopes.current()]);
                if cfg.never {
                    i += 1;
                    continue;
                }
                let names_of: Vec<&str> = inline.iter().map(|(n, _)| n.as_str()).collect();
                let path = if word.contains("::") { from_file_module(word, &names_of) } else { word.to_string() };
                scopes.calls[at].push(Call { path, cfg, open: i + 2, end: end.min(toks.len()), names });
            }
        }
        let names: Vec<&str> = inline.iter().map(|(n, _)| n.as_str()).collect();
        let start = out.len();
        let mut public = false;
        let mut cfg = Cfg::default();
        let mut rooted = false;
        let mut gated = None;
        let mut when = Terms::default();
        match word {
            "struct" | "enum" | "union" | "type" | "trait" => {
                if let Some(name) = next_word(toks, i + 1) {
                    let public = is_public(toks, i);
                    scopes.declare(name, public, None);
                    // `gen! { type redis => 1 }` không khai kiểu nào.
                    if name.starts_with(char::is_uppercase) && scopes.wrapped() {
                        scopes.declare_in_module(name, public, None);
                    }
                }
                i += 1;
                continue;
            }
            // `mod x;` khai một module file; chỉ `mod x {` mới mở một module
            // viết lồng.
            "mod" => {
                let (name, after) = match next_word(toks, i + 1) {
                    Some(name) => (name.to_string(), i + 2),
                    // `paste! { mod [<redis _pool>] { … } }`.
                    None => match rustmacro::pasted(toks, i + 1) {
                        Some(found) => found,
                        None => {
                            i += 1;
                            continue;
                        }
                    },
                };
                let name = name.as_str();
                let path = from_file_module(&format!("self::{name}"), &names);
                let (cfg, gated) = condition(toks, i);
                // Ở ngoài khối này thì còn phải kể điều kiện của khối.
                let outer = cfg.and(&scopes.cfgs[scopes.current()]);
                let gated = gated.or_else(|| scopes.branch());
                if has_attribute(toks, i, "macro_use") {
                    macro_use.insert(path.clone());
                }
                // `mod k { … }` viết ở cả hai nhánh `cfg`: chỉ đọc được một.
                let split = is_punct(toks, after, '{') && scopes.modules.contains_key(&path);
                let wrapped = scopes.wrapped().then(|| scopes.paths[scopes.module()].clone());
                let target = Target { path: path.clone(), used: false, cfg, gated, crate_too: false, wrapped, split, rooted: false, others: Vec::new(), terms: both(&terms(toks, i), &scopes.terms[scopes.current()]) };
                let public = is_public(toks, i);
                let dead = outer.never;
                if !dead {
                    scopes.declare(name, public, Some(target.clone()));
                }
                let at = i;
                i = after;
                // Trong `macro_rules!` thì `mod x { }` chỉ có khi macro được gọi.
                if !dead && (is_punct(toks, i, ';') || scopes.home() == Home::Module) {
                    let (files, always) = placed_at(toks, at, &target.terms);
                    scopes
                        .mods
                        .entry(scopes.module())
                        .or_default()
                        .entry(name.to_string())
                        .and_modify(|terms| *terms = shared_terms(terms, &target.terms))
                        .or_insert_with(|| target.terms.clone());
                    let placed = scopes.placed.entry(scopes.module()).or_default().entry(name.to_string()).or_default();
                    placed.plain |= !always;
                    placed.inline |= is_punct(toks, i, '{');
                    placed.files.extend(files);
                    placed.files.truncate(MAX_PLACES);
                }
                if !dead && scopes.in_block() && (is_punct(toks, i, ';') || scopes.home() == Home::Module) {
                    scopes.declare_in_module(name, public, Some(Target { cfg: outer, ..target }));
                }
                if is_punct(toks, i, '{') {
                    if inline.len() < MAX_MODS {
                        inline.push((name.to_string(), depth));
                    }
                    scopes.enter(Block::Module, &Cfg::default(), false, &Terms::default());
                    let at = scopes.current();
                    if scopes.kinds[at] == Block::Module && scopes.paths[at].is_empty() {
                        scopes.paths[at].clone_from(&path);
                    }
                    scopes.modules.insert(path, at);
                    depth += 1;
                    i += 1;
                }
                continue;
            }
            "use" => {
                public = is_public(toks, i);
                rooted = is_punct(toks, i + 1, ':') && is_punct(toks, i + 2, ':');
                (cfg, gated) = condition(toks, i);
                gated = gated.or_else(|| scopes.branch());
                when = both(&terms(toks, i), &scopes.terms[scopes.current()]);
                let head = toks[i + 1..].iter().take(3).find(|t| matches!(t.tok, Tok::Word(_))).map_or(0, |t| t.line);
                i = tree(toks, i + 1, "", &mut out);
                // Trong phần khai triển của macro, `use $n::{A, B}` tính theo `$n`.
                for leaf in out[start..].iter_mut().filter(|l| l.line == 0) {
                    leaf.line = head;
                }
            }
            // `extern crate serde;`, `extern crate foo as bar;` — cách viết cũ,
            // vẫn gặp.
            "extern" if next_word(toks, i + 1) == Some("crate") => {
                if let Some(name) = next_word(toks, i + 2) {
                    let bound = match next_word(toks, i + 3) {
                        Some("as") => next_word(toks, i + 4),
                        _ => Some(name),
                    };
                    (cfg, gated) = condition(toks, i);
                    gated = gated.or_else(|| scopes.branch());
                    if let Some(new) = bound.filter(|b| depth == 0 && *b != name) {
                        renamed_crates.push((new.to_string(), name.to_string()));
                    }
                    out.push(Leaf {
                        path: name.to_string(),
                        name: bound.filter(|b| *b != "_").map(str::to_string),
                        line: toks[i].line,
                        rooted: true,
                        external: true,
                        ..Leaf::default()
                    });
                }
                i += 3;
            }
            _ => {
                if let Some(rooted) = path_start(toks, i, word) {
                    // `$crate` trong `macro_rules!` là crate định nghĩa macro.
                    let path = from_file_module(word.strip_prefix('$').unwrap_or(word), &names);
                    direct.push(Direct { path, line: toks[i].line, rooted, scope: scopes.current() });
                }
                i += 1;
                continue;
            }
        }
        let wrapped = scopes.wrapped().then(|| scopes.paths[scopes.module()].clone());
        // Trong `cfg_if!` thì nhánh kia có thể là crate thật. `w! { use a::b; }`
        // hay `cfg_net! { … }` thì chỗ dùng cũng nằm sau điều kiện đó.
        let outer = cfg.and(&scopes.cfgs[scopes.current()]);
        for leaf in &mut out[start..] {
            leaf.path = from_file_module(&leaf.path, &names);
            leaf.top = depth == 0;
            leaf.rooted |= rooted;
            leaf.scope = scopes.current();
            // Câu `use` vẫn là một phụ thuộc, nhưng tên của nó không bao giờ có.
            if outer.never {
                continue;
            }
            if let Some(name) = &leaf.name {
                let target = Target {
                    path: leaf.path.clone(),
                    used: true,
                    cfg: cfg.clone(),
                    gated,
                    crate_too: false,
                    wrapped: None,
                    split: false,
                    rooted: leaf.rooted && !leaf.external,
                    others: Vec::new(),
                    terms: when.clone(),
                };
                if wrapped.is_some() {
                    let hoisted = Target { cfg: outer.clone(), wrapped: wrapped.clone(), ..target.clone() };
                    scopes.declare_in_module(name, public, Some(hoisted));
                }
                scopes.declare(name, public, Some(target));
            }
            if leaf.glob && brings_modules(&leaf.path) {
                let at = scopes.current();
                let glob = Glob { path: leaf.path.clone(), public, cfg: cfg.clone(), terms: when.clone() };
                if wrapped.is_some() {
                    let at = scopes.module();
                    scopes.globs[at].push(Glob { cfg: hoisted_glob(&outer), ..glob.clone() });
                }
                scopes.globs[at].push(glob);
            }
            // `use net::http` sau `use crate::net`, hay sau `mod net;`.
            if !leaf.rooted && leaf.path.contains("::") && !leaf.path.starts_with(char::is_uppercase) {
                uses.push(Direct { path: leaf.path.clone(), line: leaf.line, rooted: false, scope: scopes.current() });
            }
        }
    }
    Walked { leaves: out, uses, direct, invocations, scopes, renamed_crates, rules, macro_use }
}

/// Một lời gọi macro ở bất cứ đâu, kể cả trong thân hàm.
struct Invocation {
    path: String,
    /// Module chứa nó.
    module: String,
    scope: usize,
    open: usize,
}

/// Một lời gọi macro, kèm thứ mà mỗi chữ trong tham số có thể là khi macro viết nó
/// ở đầu một đường dẫn.
#[derive(Debug)]
pub struct GlueCall {
    pub path: String,
    pub module: String,
    pub args: Vec<Token>,
    /// Quá dài: `args` rỗng.
    pub long: bool,
    /// Tên đứng một mình → các import của `tên::…`, với [`REST`] ở chỗ phần sau.
    pub heads: HashMap<String, Vec<Import>>,
    /// Tên trong `heads` chỉ viết như một trường: `self.redis`.
    pub fields: HashSet<String>,
}

/// Chỗ của phần sau trong [`GlueCall::heads`].
pub const REST: &str = "\0";

/// Mọi lời gọi các macro mà `wanted` nhận, viết như trong mã.
pub fn glue_calls(toks: &[Token], wanted: impl Fn(&str) -> bool) -> Vec<GlueCall> {
    let toks = &join_paths(toks);
    let Walked { invocations, scopes, .. } = walk_joined(toks);
    let mut out = Vec::new();
    let mut outer = 0;
    for call in invocations.into_iter().filter(|c| wanted(&c.path)) {
        // Lời gọi lồng nhau: mỗi token chỉ đọc lại khi lời gọi ngoài ngắn.
        if call.open < outer && outer - call.open > MAX_MACRO_ARGS {
            continue;
        }
        let end = rustmacro::group_end(toks, call.open).unwrap_or(toks.len());
        outer = outer.max(end);
        let args = toks.get(call.open + 1..end.saturating_sub(1)).unwrap_or_default();
        let mut heads = HashMap::new();
        let mut fields = HashSet::new();
        for (k, t) in args.iter().enumerate() {
            let Tok::Word(name) = &t.tok else { continue };
            let bare = !name.contains("::") && name.starts_with(|c: char| c.is_lowercase() || c == '_');
            let joined = is_punct(args, k + 1, ':') && is_punct(args, k + 2, ':');
            // `#[serde(…)]`.
            let attribute = k >= 2 && is_punct(args, k - 1, '[') && is_punct(args, k - 2, '#');
            // `self.redis`; `a..redis` thì không phải.
            let field = k >= 1 && is_punct(args, k - 1, '.') && !(k >= 2 && is_punct(args, k - 2, '.'));
            if bare && !joined && !attribute && !field {
                fields.remove(name);
            }
            if bare && !joined && !attribute && heads.len() < MAX_HEADS && !heads.contains_key(name) {
                let direct = Direct { path: format!("{name}::{REST}"), line: t.line, rooted: false, scope: call.scope };
                heads.insert(name.clone(), direct.imports(&scopes));
                if field {
                    fields.insert(name.clone());
                }
            }
        }
        let long = args.len() > MAX_MACRO_ARGS;
        let args = if long { Vec::new() } else { args.to_vec() };
        out.push(GlueCall { path: call.path, module: call.module, args, long, heads, fields });
    }
    out
}

/// Một đường dẫn mà macro ghép từ tham số.
#[derive(Debug)]
pub struct Pasted {
    pub path: String,
    /// Có `::` dẫn đầu.
    pub rooted: bool,
    /// Dòng của đoạn đầu.
    pub at: usize,
    /// `use $crate::drivers::*;` trong thân macro: tên có thể tới từ đó.
    pub globs: Vec<Glob>,
    /// Tên có thể tới từ một module viết ngay trong thân macro.
    pub unsure: bool,
}

/// Thứ mà một phần khai triển viết: xem [`written`].
#[derive(Default)]
pub struct Written {
    /// Mọi đường dẫn có đoạn đầu lấy từ tham số.
    pub paths: Vec<Pasted>,
    /// `(macro, tham số)`.
    pub calls: Vec<(String, Vec<Token>)>,
}

/// Đọc phần khai triển của một macro. Token của tham số có dòng khác 0.
pub fn written(toks: &[Token]) -> Written {
    let toks = &join_paths(toks);
    let Walked { leaves, direct, invocations, scopes, .. } = walk_joined(toks);
    let mut out = Written::default();
    let leaves = leaves.into_iter().filter(|l| !l.external).map(|l| (l.path, l.rooted, l.line, l.scope));
    for (path, rooted, at, scope) in leaves.chain(direct.into_iter().map(|d| (d.path, d.rooted, d.line, d.scope))) {
        let Some((first, _)) = path.split_once("::").filter(|_| at > 0) else { continue };
        // Tên khai ngay trong phần khai triển: `mod $n { … } fn f() { $n::open() }`.
        let Found::Outside(globs, _) = scopes.find(scope, first) else { continue };
        let globs = if rooted { Vec::new() } else { globs };
        let inside = |g: &Glob| !matches!(scopes.find(scope, g.path.split("::").next().unwrap_or("")), Found::Outside(..));
        let unsure = globs.iter().any(inside);
        out.paths.push(Pasted { path, rooted, at, globs, unsure });
    }
    let mut outer = 0;
    for call in invocations {
        // Lời gọi lồng trong tham số của lời gọi khác: đọc khi khai triển lời gọi đó.
        if call.open < outer {
            continue;
        }
        outer = rustmacro::group_end(toks, call.open).unwrap_or(toks.len());
        out.calls.push((call.path, toks[call.open + 1..(outer - 1).max(call.open + 1)].to_vec()));
    }
    out
}

/// `use a::*` trong một nhánh: nhánh kia có thể là crate thật.
fn hoisted_glob(cfg: &Cfg) -> Cfg {
    Cfg { test: cfg.test || cfg.branches > 0, ..cfg.clone() }
}

/// Một đường dẫn viết thẳng ngoài `use`.
struct Direct {
    path: String,
    line: usize,
    /// Đoạn đầu nói rõ gốc: `crate`, `self`, `super`, hay `::` dẫn đầu.
    rooted: bool,
    scope: usize,
}

impl Direct {
    fn imports(self, scopes: &Scopes) -> Vec<Import> {
        let (first, rest) = self.path.split_once("::").unwrap_or((&self.path, ""));
        if matches!(first, "crate" | "self" | "super") {
            return vec![Import::local(self.path, self.line)];
        }
        let found =
            if self.rooted { Found::Outside(Vec::new(), Vec::new()) } else { scopes.find(self.scope, first) };
        match found {
            Found::Outside(globs, macros_in) => {
                vec![Import { globs, macros_in, ..Import::local(format!("::{}", self.path), self.line) }]
            }
            Found::Local => Vec::new(),
            Found::Name(target, when, home) => {
                let via = target.used.then(|| target.path.clone());
                let terms = target.terms.clone();
                let mut out = vec![Import { via, terms, ..Import::local(format!("{}::{rest}", target.path), self.line) }];
                // `#[cfg(test)] use crate::mock::redis;`: ở cấu hình kia `redis`
                // vẫn là crate, nếu `Cargo.toml` khai nó.
                if target.path.split("::").next() != Some(first) {
                    let other = Import::local(format!("::{}", self.path), self.line);
                    match (when, &target.wrapped) {
                        (When::Elsewhere, _) => out.push(Import { shadow: Shadow::Sometimes, ..other }),
                        (When::Perhaps, _) => out.push(Import { shadow: Shadow::Perhaps, ..other }),
                        (When::Always, Some(module)) => {
                            out.push(Import { shadow: Shadow::Wrapped, macros_in: vec![module.clone()], ..other });
                        }
                        (When::Always, None) => {}
                    }
                }
                out.extend(Chain::arms(target, scopes, home).into_iter().map(|(arm, _)| {
                    let written = arm.written();
                    let spec = format!("{written}::{rest}");
                    let via = arm.used.then_some(written);
                    Import { via, other_arm: true, terms: arm.terms, ..Import::local(spec, self.line) }
                }));
                out
            }
        }
    }

    /// Đường dẫn của một câu `use` mở đầu bằng tên đã có trong phạm vi. `via`
    /// là chính câu đó như nó được viết, để không báo hai lần cùng một đích.
    fn through_name(self, scopes: &Scopes) -> Vec<Import> {
        let Some((first, rest)) = self.path.split_once("::") else { return Vec::new() };
        if matches!(first, "crate" | "self" | "super") {
            return Vec::new();
        }
        let Found::Name(target, _, home) = scopes.find(self.scope, first) else { return Vec::new() };
        // `use log::log;` tự đặt tên `log`: đoạn đầu vẫn là crate.
        if target.path == self.path || target.path == first {
            return Vec::new();
        }
        let import = |path: &str, rooted: bool, scope: usize| {
            let leaf = Leaf { path: format!("{path}::{rest}"), line: self.line, rooted, scope, ..Leaf::default() };
            Import { via: Some(self.path.clone()), ..leaf.import(scopes) }
        };
        let chain = Chain::of(target, scopes, home);
        let mut out = vec![Import { terms: target.terms.clone(), ..import(&chain.last, chain.rooted, chain.scope) }];
        let arms = Chain::arms(target, scopes, home);
        // `use alloc::x::{alloc, io};`: chính câu này là một nhánh của `alloc`.
        let parent = |path: &str| path.rsplit_once("::").map(|(parent, _)| parent.to_string());
        let itself = |arm: &Arm| arm.path.split("::").next() == Some(first) && parent(&arm.path) == parent(&self.path);
        for (arm, scope) in arms.iter().filter(|(arm, _)| !itself(arm)) {
            let terms = arm.terms.clone();
            out.push(Import { other_arm: true, terms: terms.clone(), ..import(&arm.path, arm.rooted, *scope) });
            // Như câu `use` khi tên chỉ có nhánh này, để bước phân giải lần tiếp nếu
            // nhánh lại trỏ tới một tên trung gian: `use crate::prelude::k;`.
            if !arm.rooted && matches!(arm.path.split("::").next(), Some("crate" | "self" | "super")) {
                let (shadow, shadowed_by) = (Shadow::Always, Some(arm.written()));
                out.push(Import { shadow, shadowed_by, other_arm: true, terms, ..Import::local(self.path.as_str(), self.line) });
            }
        }
        out
    }
}

/// Từ ở `i` có mở đầu một đường dẫn phụ thuộc không; nếu có thì gốc của nó đã
/// rõ chưa (xem [`Direct::rooted`]).
pub(super) fn path_start(toks: &[Token], i: usize, word: &str) -> Option<bool> {
    let (first, _) = word.split_once("::")?;
    // `pub(in crate::a)` chỉ nói ai nhìn thấy.
    if i >= 2 && next_word(toks, i - 1) == Some("in") && is_punct(toks, i - 2, '(') {
        return None;
    }
    if matches!(first, "crate" | "$crate" | "self" | "super") {
        return Some(true);
    }
    if i >= 2 && is_punct(toks, i - 1, ':') && is_punct(toks, i - 2, ':') {
        // `<T>::a::b`, `Vec::<T>::a::b` nối tiếp một kiểu; `::a::b` là crate `a`.
        return (i < 3 || !closes_type(toks, i - 3)).then_some(true);
    }
    // `#krate::x` trong `quote!`.
    if i >= 1 && is_punct(toks, i - 1, '#') {
        return None;
    }
    let crate_like = first.starts_with(|c: char| c.is_lowercase() || c == '_');
    (crate_like && !PRIMITIVES.contains(&first) && !TOOLS.contains(&first)).then_some(false)
}

/// Token ở `at` có phải `>` đóng một kiểu, chứ không phải `->`, `=>`, hay dấu
/// đóng tham số của `impl<T>`, `for<'a>`.
fn closes_type(toks: &[Token], at: usize) -> bool {
    /// Danh sách tham số dài hơn thế này thì coi như kiểu.
    const MAX_BACK: usize = 256;

    let arrow = |i: usize| i > 0 && (is_punct(toks, i - 1, '-') || is_punct(toks, i - 1, '='));
    if !is_punct(toks, at, '>') || arrow(at) {
        return false;
    }
    let mut level = 0usize;
    let mut brackets = 0usize;
    for i in (at.saturating_sub(MAX_BACK)..=at).rev() {
        if is_punct(toks, i, ']') {
            brackets += 1;
        } else if is_punct(toks, i, '[') {
            brackets = brackets.saturating_sub(1);
        } else if brackets == 0 && is_punct(toks, i, ';') {
            // Hết câu mà không có `<`: `x > ::b::C` là phép so sánh.
            return false;
        } else if is_punct(toks, i, '>') && !arrow(i) {
            level += 1;
        } else if is_punct(toks, i, '<') {
            level -= 1;
            if level == 0 {
                return !(i > 0 && matches!(next_word(toks, i - 1), Some("impl" | "for")));
            }
        }
    }
    at > MAX_BACK
}

/// Trần cho mã đối kháng; mã thật chỉ vài tầng, vài đoạn. Quá trần thì `mod`
/// lồng thêm được coi như không có, và các đoạn cuối đường dẫn bị cắt.
const MAX_MODS: usize = 64;
const MAX_SEGMENTS: usize = 64;
const MAX_SCOPES: usize = 64;
/// Số file mà `#[path]` ở các nhánh `cfg` đặt cho một module.
const MAX_PLACES: usize = 16;
const MAX_GLOBS: usize = 16;
/// Số câu `use …::*` đọc cho một phạm vi.
const MAX_GLOB_STEPS: usize = 128;

/// Đường dẫn viết bên trong các `mod` lồng `inline`, đổi về đường dẫn tính từ
/// module của chính file.
///
/// Mỗi `super` đi ra một tầng lồng trước, hết tầng lồng mới tới module cha của
/// file. `self` là tầng lồng trong cùng — không có file riêng, nên về sau nó
/// phân giải ra chính file này.
pub(crate) fn from_file_module(path: &str, inline: &[&str]) -> String {
    let path = match path.match_indices("::").nth(MAX_SEGMENTS - 1) {
        Some((end, _)) => &path[..end],
        None => path,
    };
    // `self::super::a` là `super::a`.
    let path = match path.strip_prefix("self::") {
        Some(up) if up == "super" || up.starts_with("super::") => up,
        _ => path,
    };
    if inline.is_empty() {
        return path.to_string();
    }
    let segs: Vec<&str> = path.split("::").collect();
    let (supers, rest) = match segs[0] {
        "super" => {
            let n = segs.iter().take_while(|s| **s == "super").count();
            (n, &segs[n..])
        }
        "self" => (0, &segs[1..]),
        _ => return path.to_string(),
    };
    let out: Vec<&str> = if supers > inline.len() {
        std::iter::repeat_n("super", supers - inline.len()).chain(rest.iter().copied()).collect()
    } else {
        std::iter::once("self")
            .chain(inline[..inline.len() - supers].iter().copied())
            .chain(rest.iter().copied())
            .collect()
    };
    out.join("::")
}

/// Độ lồng `{` tối đa của một cây `use`. Rust thật hiếm khi quá vài tầng; sâu
/// hơn thì bỏ qua phần lồng thay vì đệ quy tới tràn stack (claude-security F4).
const MAX_USE_DEPTH: usize = 64;

/// Một cây `use` bắt đầu ở `i`, nối sau `prefix`. Trả về vị trí ngay sau cây.
pub(super) fn tree(toks: &[Token], i: usize, prefix: &str, out: &mut Vec<Leaf>) -> usize {
    tree_at(toks, i, prefix, out, 0)
}

fn tree_at(toks: &[Token], mut i: usize, prefix: &str, out: &mut Vec<Leaf>, depth: usize) -> usize {
    // `use ::std::io` — hai chấm dẫn đầu chỉ nói "crate ngoài".
    if is_punct(toks, i, ':') && is_punct(toks, i + 1, ':') {
        i += 2;
    }
    let Some(tok) = toks.get(i) else { return i };
    let word = match &tok.tok {
        Tok::Punct('{') => return group(toks, i, prefix, out, depth + 1),
        Tok::Word(w) => w.as_str(),
        // `{ *, a }`: mọi thứ của tiền tố.
        Tok::Punct('*') if !prefix.is_empty() => {
            out.push(Leaf { path: prefix.to_string(), name: None, line: tok.line, top: false, glob: true, ..Leaf::default() });
            return i + 1;
        }
        _ => return i + 1,
    };
    let line = tok.line;
    // `{self}` là chính tiền tố.
    let path = match (word, prefix.is_empty()) {
        ("self", false) => prefix.to_string(),
        (_, true) => word.to_string(),
        (_, false) => format!("{prefix}::{word}"),
    };

    if is_punct(toks, i + 1, ':') && is_punct(toks, i + 2, ':') {
        match toks.get(i + 3).map(|t| &t.tok) {
            Some(Tok::Punct('{')) => return group(toks, i + 3, &path, out, depth + 1),
            Some(Tok::Punct('*')) => {
                out.push(Leaf { path, name: None, line, top: false, glob: true, ..Leaf::default() });
                return i + 4;
            }
            _ => {}
        }
    }
    if next_word(toks, i + 1) == Some("as") {
        let alias = next_word(toks, i + 2);
        out.push(Leaf { path, name: alias.filter(|a| *a != "_").map(str::to_string), line, top: false, glob: false, ..Leaf::default() });
        return i + 3;
    }
    let name = path.rsplit("::").next().filter(|n| !n.is_empty()).map(str::to_string);
    out.push(Leaf { path, name, line, top: false, glob: false, ..Leaf::default() });
    i + 1
}

/// `{ a, b::{c, d}, e as f }` mở ở dấu `{` tại `open`.
fn group(toks: &[Token], open: usize, prefix: &str, out: &mut Vec<Leaf>, depth: usize) -> usize {
    let mut i = open + 1;
    if depth > MAX_USE_DEPTH {
        // Nhảy tới `}` khớp, không đệ quy.
        let mut level = 1usize;
        while let Some(t) = toks.get(i) {
            match t.tok {
                Tok::Punct('{') => level += 1,
                Tok::Punct('}') => {
                    level -= 1;
                    if level == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        return i;
    }
    while let Some(t) = toks.get(i) {
        match &t.tok {
            Tok::Punct('}') => return i + 1,
            Tok::Punct(',') => i += 1,
            // Luôn tiến về phía trước, kể cả gặp token không hiểu.
            _ => i = tree_at(toks, i, prefix, out, depth).max(i + 1),
        }
    }
    i
}

pub(super) fn is_punct(toks: &[Token], at: usize, c: char) -> bool {
    toks.get(at).map(|t| &t.tok) == Some(&Tok::Punct(c))
}

pub(super) fn next_word(toks: &[Token], at: usize) -> Option<&str> {
    match toks.get(at).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    }
}
