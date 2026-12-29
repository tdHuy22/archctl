//! Một file Rust, đọc thành các phạm vi: mỗi phạm vi khai những tên nào, ở điều kiện
//! `cfg` nào, và mỗi đường dẫn trong mã viết ở phạm vi nào.
//!
//! Ở đây chưa biết tên nào trỏ đi đâu: việc đó cần cả crate, xem `rustmap.rs`.

use super::Import;
use super::lexer::{Tok, Token};
use super::rustcfg::{ALWAYS, Cond, Conds, NEVER, split_commas};
use super::rustlang::*;
use super::rustmacro::{self, MacroDef, group_end};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Trần cho mã đối kháng: lồng sâu hơn thì dùng chung phạm vi đang mở.
const MAX_SCOPES: usize = 64;
/// Lời gọi macro dài hơn thế này thì không khai triển.
pub const MAX_ARGS: usize = 4096;

/// Một tên khai lại nhiều lần hơn thế này trong một module (mỗi nhánh `cfg` một lần) thì bỏ
/// phần sau; ai tra tên đó thì coi như chạm trần.
pub const MAX_SAME: usize = 1024;
/// Mỗi lời gọi xét hết các bản khai cùng tên. Quá trần thì coi tên trong module là không biết hết.
const MAX_MACRO_DEFS: usize = 1024;

#[derive(Debug, Default)]
pub struct RustFile {
    /// Phạm vi 0 là module của chính file.
    pub scopes: Vec<Scope>,
    pub refs: Vec<PathRef>,
    /// Các khối `{ … }` trong thân hàm có `mod x;`, kèm module chứa nó; xếp theo module.
    blocks: Vec<(usize, usize)>,
    /// Lời gọi macro nằm trong thân hàm hay biểu thức.
    pub calls: Vec<Call>,
    /// Chỉ giữ cho phần khai triển của macro; của file thì đọc lại khi cần.
    pub code: Option<Rc<Code>>,
    /// Số phạm vi có lời gọi macro ở tầng module.
    pub calling: usize,
    /// Số token.
    pub size: usize,
    /// Các crate khai bằng `#[macro_use] extern crate`.
    pub macro_crates: Vec<(String, Cond)>,
    /// Từ token nào thì mã ở điều kiện nào, xếp theo token.
    turns: Vec<(usize, Cond)>,
}

impl RustFile {
    /// Các khối trong thân hàm của module `scope` có `mod x;`.
    pub fn blocks_in(&self, scope: usize) -> impl Iterator<Item = usize> + '_ {
        let first = self.blocks.partition_point(|b| b.1 < scope);
        self.blocks[first..].iter().take_while(move |b| b.1 == scope).map(|b| b.0)
    }

    /// Điều kiện `cfg` của mã ở token `at`.
    pub fn cond_at(&self, at: usize) -> Cond {
        let k = self.turns.partition_point(|(from, _)| *from <= at);
        k.checked_sub(1).map_or(ALWAYS, |k| self.turns[k].1)
    }
}

/// Token của một đoạn mã, và ngoặc nào đóng ở đâu.
#[derive(Debug)]
pub struct Code {
    pub toks: Vec<Token>,
    /// Ngay sau ngoặc đóng của ngoặc mở ở vị trí đó; không đóng, hay không phải ngoặc mở,
    /// thì là hết đoạn.
    ends: Vec<u32>,
    called: OnceCell<HashSet<String>>,
}

impl Code {
    /// Đoạn mã có gọi `name!` hay `name(…)` không.
    pub fn calls(&self, name: &str) -> bool {
        let all = self.called.get_or_init(|| {
            let called = self.toks.windows(2).filter(|w| matches!(w[1].tok, Tok::Punct('!' | '(')));
            called.filter_map(|w| if let Tok::Word(x) = &w[0].tok { Some(x.clone()) } else { None }).collect()
        });
        all.contains(name)
    }

    pub fn new(toks: Vec<Token>) -> Self {
        let mut ends = vec![toks.len() as u32; toks.len()];
        let mut open = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            match t.tok {
                Tok::Punct('(' | '[' | '{') => open.push(i),
                Tok::Punct(')' | ']' | '}') => {
                    if let Some(at) = open.pop() {
                        ends[at] = i as u32 + 1;
                    }
                }
                _ => {}
            }
        }
        Code { toks, ends, called: OnceCell::new() }
    }

    pub fn end(&self, open: usize) -> usize {
        self.ends.get(open).map_or(self.toks.len(), |end| *end as usize)
    }

    /// Phần trong ngoặc mở ở `open`.
    pub fn arguments(&self, open: usize) -> &[Token] {
        self.toks.get(open + 1..self.end(open).saturating_sub(1)).unwrap_or_default()
    }
}

#[derive(Debug, Default)]
pub struct Scope {
    pub outer: Option<usize>,
    /// Module viết lồng (hay chính file): tên tra ở đây, không ra ngoài nữa.
    pub module: bool,
    /// Các `mod` viết lồng bọc ngoài, từ ngoài vào.
    pub inline: Rc<Vec<String>>,
    /// Điều kiện để tới được đây, tính từ đầu file.
    pub cond: Cond,
    pub decls: HashMap<String, Vec<Decl>>,
    pub globs: Vec<Glob>,
    /// `use Kind::*`: chỉ đưa vào biến thể.
    pub variants: Vec<Glob>,
    /// Biến thể của mỗi `enum` khai ở đây.
    pub enums: HashMap<String, Vec<String>>,
    /// Kiểu mà tên không phải một giá trị: `struct S { … }`, `enum`, `type`, `trait`.
    pub plain: HashSet<String>,
    /// `struct S(u8);` có trường không `pub`: nơi khác không gọi `S(1)` được.
    pub closed: HashSet<String>,
    /// Biến thể `V { … }` của các `enum`: không phải một giá trị.
    pub fielded: HashSet<String>,
    pub calls: Vec<Call>,
    pub macros: HashMap<String, Vec<Macro>>,
    /// `#[macro_use] mod x { … }`.
    pub uses_macros: bool,
    /// Có `include!`: tên ở đây không biết hết.
    pub open: bool,
    /// `#[path = "…"] mod x { … }`: thư mục của các module con, và khi nào thì ở chỗ thường lệ.
    pub path: (Vec<(String, Cond)>, Cond),
}

/// Ai thấy được một tên.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// Chỉ module khai nó và các module trong đó.
    Here,
    /// `pub(super)`.
    Parent,
    /// `pub(crate)`.
    Crate,
    /// `pub(in crate::a::b)`.
    In(String),
    All,
}

impl Seen {
    /// Module khác có thể thấy.
    pub fn beyond(&self) -> bool {
        *self != Seen::Here
    }
}

#[derive(Debug, Clone)]
pub struct Decl {
    pub seen: Seen,
    pub cond: Cond,
    /// Lời gọi macro bọc ngoài, tính trong `Scope::calls` của module.
    pub call: Option<usize>,
    pub what: What,
}

#[derive(Debug, Clone)]
pub enum What {
    /// `mod x { … }`: phạm vi của nó.
    Inline(usize),
    /// `mod x;`: các file mà `#[path]` chỉ tới, và khi nào thì ở chỗ thường lệ.
    File { files: Vec<(String, Cond)>, usual: Cond, uses_macros: bool },
    Use(UsePath),
    /// `struct`, `enum`, `trait`…
    Type,
    /// `fn`, `static`.
    Value,
    /// `const`: đứng trong mẫu thì là chính nó, không phải biến mới.
    Constant,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UsePath {
    pub path: String,
    /// `use ::a::b`.
    pub rooted: bool,
    /// `extern crate a`.
    pub external: bool,
}

#[derive(Debug, Clone)]
pub struct Glob {
    pub target: UsePath,
    pub seen: Seen,
    pub cond: Cond,
    pub call: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub path: String,
    pub scope: usize,
    pub cond: Cond,
    /// Vị trí của ngoặc mở trong dãy token.
    pub open: usize,
    /// Các tên đứng một mình trong tham số.
    pub names: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct Macro {
    pub exported: bool,
    pub cond: Cond,
    pub def: Rc<MacroDef>,
    /// Vị trí khai, và vị trí mà một bản khai khác cùng tên thay nó.
    pub at: usize,
    pub until: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Use,
    Glob,
    Direct,
}

/// Tên cuối của đường dẫn thuộc không gian tên nào.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Space {
    Any,
    /// `a::b(…)`.
    Call,
    /// `a::b!(…)`.
    Macro,
}

#[derive(Debug, Clone)]
pub struct PathRef {
    pub target: UsePath,
    pub written: Written,
    pub line: usize,
    /// Vị trí trong dãy token.
    pub at: usize,
    pub scope: usize,
    pub cond: Cond,
    pub space: Space,
    /// Viết trong thân của macro này.
    pub body_of: Option<Rc<str>>,
}

impl PathRef {
    pub fn new(target: UsePath, written: Written, line: usize, scope: usize, cond: Cond) -> Self {
        PathRef { target, written, line, at: 0, scope, cond, space: Space::Any, body_of: None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Module,
    Function,
    Macro,
    CfgMacro,
    /// Thân `macro_rules!`.
    Rules,
    /// Một nhánh `cfg`.
    Arm,
    /// `extern "C" { … }`: hàm khai trong đó là của module ngoài.
    Extern,
    Other,
}

/// Một `{` đang mở. Mọi thứ tính từ khối ngoài lúc mở, vì mã đối kháng lồng hàng vạn tầng.
#[derive(Clone, Copy)]
struct Open {
    scope: usize,
    kind: Block,
    /// Nơi nhận tên khai ở đây; xem [`Reader::home`].
    home: Home,
}

#[derive(Clone, Copy)]
enum Home {
    /// Ngay trong module.
    Module,
    /// Trong lời gọi macro ngoài cùng của module, cùng chỉ số của nó.
    Macro(Option<usize>),
    /// Trong thân hàm hay khối khác: chỉ khối đó thấy.
    Block,
}

struct Reader<'a> {
    toks: &'a [Token],
    squares: Squares,
    conds: &'a mut Conds,
    package: &'a str,
    out: RustFile,
    open: Vec<Open>,
    /// Điều kiện của các nhánh trước trong cùng chuỗi `if … else if …`, theo phạm vi.
    passed: HashMap<usize, Cond>,
    /// `macro_rules!` đang đọc, và chỗ ngay sau nó.
    rules: Option<(Rc<str>, usize)>,
}

impl RustFile {
    /// Đường dẫn để in ra: tên nhập bằng `use` trong cùng file thì thay bằng đường dẫn đã
    /// nhập, tên không khai trong file thì có `::` dẫn đầu.
    pub fn shown(&self, r: &PathRef) -> String {
        let from_file = |path: &str, scope: usize| {
            let inline: Vec<&str> = self.scopes[scope].inline.iter().map(String::as_str).collect();
            from_file_module(path, &inline)
        };
        let written = from_file(&r.target.path, r.scope);
        let (first, rest) = written.split_once("::").unwrap_or((&written, ""));
        if r.written != Written::Direct || matches!(first, "crate" | "self" | "super") {
            return written;
        }
        let mut at = (!r.target.rooted).then_some(r.scope);
        while let Some(scope) = at {
            let s = &self.scopes[scope];
            let decls = s.decls.get(first).map_or(&[][..], Vec::as_slice);
            // `mod b; use b::b;`: `b::x` đi qua module.
            if decls.iter().any(|d| matches!(d.what, What::Inline(_) | What::File { .. })) {
                return format!("{}::{rest}", from_file(&format!("self::{first}"), scope));
            }
            // `use crate::b::{b, self}`: `b::x` đi qua `crate::b`, còn `crate::b::b` là hàm.
            let used = decls.iter().filter_map(|d| if let What::Use(path) = &d.what { Some(path) } else { None });
            if let Some(path) = used.min_by_key(|p| p.path.len()) {
                return format!("{}::{rest}", from_file(&path.path, scope));
            }
            at = s.outer.filter(|_| !s.module || s.globs.iter().any(|g| g.target.path == "super"));
        }
        format!("::{written}")
    }
}

/// `(tên, đường dẫn)` cho mọi tên mà một câu `use` trong file nhập, sau khi bung ngoặc
/// nhọn, kể cả trong thân hàm hay `mod` lồng.
pub fn uses(toks: &[Token]) -> Vec<(String, String)> {
    let file = read(&join_paths(toks), "", &mut Conds::default(), false);
    let mut out = Vec::new();
    for (name, decls) in file.scopes.into_iter().flat_map(|s| s.decls) {
        for decl in decls {
            if let What::Use(target) = decl.what {
                out.push((name.clone(), target.path));
            }
        }
    }
    out
}

/// Mọi đường dẫn viết trong một file, khi chưa biết các file khác. Đường dẫn viết thẳng
/// thì ghi một lần, ở dòng đầu tiên gặp, và không ghi khi một câu `use` đã nói.
pub fn imports(toks: &[Token]) -> Vec<Import> {
    let file = read(&join_paths(toks), "", &mut Conds::default(), false);
    let bare = |spec: &str| spec.trim_start_matches("::").to_string();
    let mut seen: HashSet<String> =
        file.refs.iter().filter(|r| r.written != Written::Direct).map(|r| bare(&file.shown(r))).collect();
    let types = |r: &PathRef| {
        let first = r.target.path.split("::").next().unwrap_or("");
        let own = |s: &Scope| s.decls.get(first).is_some_and(|all| all.iter().all(|d| matches!(d.what, What::Type)));
        !r.target.rooted && std::iter::successors(Some(r.scope), |s| file.scopes[*s].outer).any(|s| own(&file.scopes[s]))
    };
    let mut out = Vec::new();
    for r in &file.refs {
        let spec = file.shown(r);
        if r.written != Written::Direct || !types(r) && seen.insert(bare(&spec)) {
            out.push(Import { spec, line: r.line, ..Import::default() });
        }
    }
    out
}

/// `block`: đoạn mã đứng trong thân hàm, không phải ở tầng module.
pub fn read(toks: &[Token], package: &str, conds: &mut Conds, block: bool) -> RustFile {
    let root = Scope { module: !block, cond: ALWAYS, ..Scope::default() };
    let out = RustFile { scopes: vec![root], ..RustFile::default() };
    let kind = if block { Block::Function } else { Block::Module };
    let home = if block { Home::Block } else { Home::Module };
    let mut reader = Reader { toks, squares: Squares::new(toks), conds, package, out, open: vec![Open { scope: 0, kind, home }], passed: HashMap::new(), rules: None };
    reader.out.scopes[0].cond = reader.inner_condition(0);
    reader.walk();
    let mut out = reader.out;
    for at in 0..out.scopes.len() {
        let scopes = &out.scopes;
        let file = |d: &Decl| matches!(d.what, What::File { .. });
        if scopes[at].module || !scopes[at].decls.values().flatten().any(file) {
            continue;
        }
        let module = std::iter::successors(Some(at), |s| scopes[*s].outer).find(|s| scopes[*s].module);
        out.blocks.extend(module.map(|m| (at, m)));
    }
    out.blocks.sort_by_key(|b| b.1);
    out.size = toks.len();
    out.calling = out.scopes.iter().filter(|s| !s.calls.is_empty()).count();
    out
}

impl Reader<'_> {
    fn at(&self) -> usize {
        self.open.last().map_or(0, |o| o.scope)
    }

    fn module(&self) -> usize {
        let mut at = self.at();
        while !self.out.scopes[at].module {
            let Some(outer) = self.out.scopes[at].outer else { break };
            at = outer;
        }
        at
    }

    /// Phạm vi nhận tên khai ở đây, và lời gọi macro bọc ngoài nó. `w! { use a::b; }` ở
    /// tầng module đưa `b` vào module; trong thân hàm thì chỉ khối đó thấy.
    fn home(&self) -> (Option<usize>, Option<usize>) {
        match self.open.last().map_or(Home::Module, |o| o.home) {
            Home::Module => (Some(self.module()), None),
            Home::Macro(call) => (Some(self.module()), call),
            Home::Block => (None, None),
        }
    }

    fn enter(&mut self, kind: Block, cond: Cond, name: Option<&str>, call: Option<usize>) {
        let mut at = self.at();
        if self.open.len() < MAX_SCOPES {
            let mut inline = Rc::clone(&self.out.scopes[at].inline);
            if let Some(name) = name {
                Rc::make_mut(&mut inline).push(name.to_string());
            }
            self.out.scopes.push(Scope { outer: Some(at), module: name.is_some(), inline, cond, ..Scope::default() });
            at = self.out.scopes.len() - 1;
        }
        let outer = self.open.last().map_or(Home::Module, |o| o.home);
        let home = match (kind, outer) {
            (Block::Module, _) => Home::Module,
            (Block::Extern, outer) => outer,
            (Block::Macro | Block::CfgMacro, Home::Module) => Home::Macro(call),
            (Block::Macro | Block::CfgMacro | Block::Arm, Home::Macro(call)) => Home::Macro(call),
            _ => Home::Block,
        };
        self.open.push(Open { scope: at, kind, home });
    }

    /// Điều kiện của các `#[cfg(…)]` đứng ngay trước `i`.
    fn condition(&mut self, i: usize) -> Cond {
        let mut all = ALWAYS;
        for a in attributes(self.toks, &self.squares, i) {
            if next_word(a, 0) == Some("cfg") && a.len() > 3 {
                let one = self.conds.read(&a[2..a.len() - 1], self.package);
                all = self.conds.and(all, one);
            } else if a.len() == 1 && matches!(next_word(a, 0), Some("test" | "bench")) && self.starts_function(i) {
                let test = self.conds.atom("test", "");
                all = self.conds.and(all, test);
            }
        }
        all
    }

    /// Item bắt đầu ở `i` là một hàm: `pub(crate) async unsafe extern "C" fn f`.
    fn starts_function(&self, i: usize) -> bool {
        const MAX_BEFORE: usize = 10;
        (i..i + MAX_BEFORE)
            .map_while(|k| self.toks.get(k))
            .take_while(|t| !matches!(t.tok, Tok::Punct('{' | ';' | '=')))
            .any(|t| matches!(&t.tok, Tok::Word(w) if w == "fn"))
    }

    /// Điều kiện của các `#![cfg(…)]` đứng ngay ở `i`.
    fn inner_condition(&mut self, mut i: usize) -> Cond {
        let toks = self.toks;
        let mut all = ALWAYS;
        while is_punct(toks, i, '#') && is_punct(toks, i + 1, '!') && let Some(end) = group_end(toks, i + 2) {
            let a = &toks[i + 3..end - 1];
            if next_word(a, 0) == Some("cfg") && a.len() > 3 {
                let one = self.conds.read(&a[2..a.len() - 1], self.package);
                all = self.conds.and(all, one);
            }
            i = end;
        }
        all
    }

    /// Điều kiện của nhánh mở ở `i`: của chính nó, và mọi nhánh trước đều không đúng.
    fn arm(&mut self, i: usize) -> Cond {
        let toks = self.toks;
        let at = self.at();
        let arrow = i >= 2 && is_punct(toks, i - 1, '>') && is_punct(toks, i - 2, '=');
        let (own, follows) = if arrow {
            let start = (0..i - 2).rev().find(|&k| matches!(toks[k].tok, Tok::Punct('{' | '}' | ';'))).map_or(0, |k| k + 1);
            let pattern = split_commas(&toks[start..i - 2]).last().copied().unwrap_or_default();
            let any = next_word(pattern, 0) == Some("_");
            (if any { ALWAYS } else { self.conds.read(pattern, self.package) }, true)
        } else {
            let attrs = attributes(toks, &self.squares, i);
            // `if` đứng ngay trước `#[…]` đầu tiên.
            let start = i - attrs.iter().map(|a| a.len() + 3).sum::<usize>().min(i);
            let chained = |at: usize| at >= 1 && next_word(toks, at - 1) == Some("else");
            let follows = if attrs.is_empty() {
                chained(i)
            } else {
                start >= 1 && next_word(toks, start - 1) == Some("if") && chained(start - 1)
            };
            (self.condition(i), follows)
        };
        let passed = if follows { self.passed.get(&at).copied().unwrap_or(NEVER) } else { NEVER };
        let rest = self.conds.not(passed);
        let seen = self.conds.or(passed, own);
        self.passed.insert(at, seen);
        self.conds.and(own, rest)
    }

    fn kind(&self, i: usize, closed: Block) -> Block {
        let toks = self.toks;
        let arrow = i >= 2 && is_punct(toks, i - 1, '>') && is_punct(toks, i - 2, '=');
        let inside = self.open.last().map_or(Block::Module, |o| o.kind);
        if i >= 2 && is_punct(toks, i - 1, '!') && let Some(name) = next_word(toks, i - 2) {
            let name = name.rsplit("::").next().unwrap_or(name);
            if name.starts_with("cfg_") { Block::CfgMacro } else { Block::Macro }
        } else if i >= 3 && is_punct(toks, i - 2, '!') && next_word(toks, i - 3) == Some("macro_rules") {
            Block::Rules
        } else if extern_block(toks, i).is_some() {
            Block::Extern
        } else if arrow && inside == Block::CfgMacro
            || i >= 1 && next_word(toks, i - 1) == Some("else") && closed == Block::Arm
            || closes_attribute(toks, &self.squares, i)
        {
            Block::Arm
        } else {
            Block::Other
        }
    }

    fn declare(&mut self, name: &str, seen: Seen, cond: Cond, what: What) {
        if cond == NEVER {
            return;
        }
        let (home, call) = self.home();
        let at = home.unwrap_or_else(|| self.at());
        let decls = self.out.scopes[at].decls.entry(name.to_string()).or_default();
        if decls.len() < MAX_SAME {
            decls.push(Decl { seen, cond, call, what });
        }
    }

    fn walk(&mut self) {
        let toks = self.toks;
        let mut closed = Block::Other;
        let mut enum_end = 0;
        // Đã thấy `fn tên`, chưa tới thân: độ sâu `(`, `[` từ đó, và độ sâu `{` ở đó.
        let mut signature: Option<usize> = None;
        let mut signature_depth = 0;
        // Điều kiện của item đang đọc, và độ sâu `{` ở chỗ khai nó.
        let mut item = (ALWAYS, 0);
        // Số `[` đang mở: `;` trong `[u8; 4]` không kết thúc item.
        let mut square = 0usize;
        let mut macro_end = 0;
        let mut i = 0;
        while i < toks.len() {
            let depth = self.open.len();
            match toks[i].tok {
                Tok::Punct('[') => square += 1,
                Tok::Punct(']') => square = square.saturating_sub(1),
                Tok::Punct('{' | '}') => square = 0,
                _ => {}
            }
            let word = match &toks[i].tok {
                Tok::Punct('{') => {
                    let function = signature == Some(0) && !const_argument(toks, i);
                    if function {
                        signature = None;
                    }
                    let kind = if function { Block::Function } else { self.kind(i, closed) };
                    let mut cond = self.out.scopes[self.at()].cond;
                    if item.1 == depth {
                        cond = self.conds.and(cond, item.0);
                    }
                    let own = match kind {
                        Block::Arm => self.arm(i),
                        Block::Macro | Block::CfgMacro if next_word(toks, i - 2).is_some_and(wraps_test) => {
                            self.conds.atom("test", "")
                        }
                        Block::Extern => extern_block(toks, i).map_or(ALWAYS, |at| self.condition(before_qualifiers(toks, at))),
                        _ => ALWAYS,
                    };
                    let cond = self.conds.and(cond, own);
                    let call = match kind {
                        Block::Macro | Block::CfgMacro => {
                            let calls = &self.out.scopes[self.module()].calls;
                            calls.last().filter(|c| c.open == i).map(|_| calls.len() - 1)
                        }
                        _ => None,
                    };
                    self.enter(kind, cond, None, call);
                    i += 1;
                    continue;
                }
                Tok::Punct('}') => {
                    if depth > 1 {
                        closed = self.open.pop().map_or(Block::Other, |o| o.kind);
                    }
                    if self.open.len() < signature_depth {
                        signature = None;
                    }
                    if self.open.len() <= item.1 {
                        item = (ALWAYS, 0);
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
                    if *c == ';' && square == 0 && item.1 == depth {
                        item = (ALWAYS, 0);
                    }
                    i += 1;
                    continue;
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            let here = self.out.scopes[self.at()].cond;
            if word == "fn" && next_word(toks, i + 1).is_some() {
                signature = Some(0);
                signature_depth = depth;
            }
            if matches!(word, "fn" | "impl" | "trait" | "struct" | "enum" | "union" | "const" | "static" | "type" | "let")
                && item.1 != depth
            {
                let own = self.condition(before_qualifiers(toks, i));
                if own != ALWAYS {
                    item = (own, depth);
                }
            }
            let now = self.conds.and(here, item.0);
            if self.out.turns.last().map_or(ALWAYS, |t| t.1) != now {
                self.out.turns.push((i, now));
            }
            // `fn f<const N: usize>`: tham số, không phải hằng của module.
            let parameter = word == "const" && i > 0 && (is_punct(toks, i - 1, '<') || is_punct(toks, i - 1, ','));
            if let Some(name) = item_name(toks, i, word)
                && !parameter
                && self.home().0.is_some()
            {
                let start = before_qualifiers(toks, i);
                let own = self.condition(start);
                let cond = self.conds.and(here, own);
                self.declare(name, seen(toks, start), cond, if word == "const" { What::Constant } else { What::Value });
            }
            if self.rules.as_ref().is_some_and(|(_, end)| i >= *end) {
                self.rules = None;
            }
            if word == "macro_rules" && self.rules.is_none() && is_punct(toks, i + 1, '!') && let Some(name) = next_word(toks, i + 2) {
                let rules_end = group_end(toks, i + 3).unwrap_or(toks.len());
                self.rules = Some((name.into(), rules_end));
                let exported = has_attribute(toks, &self.squares, i, "macro_export");
                if let Some(body) = toks.get(i + 4..rules_end - 1) {
                    let def = Rc::new(rustmacro::read(body));
                    let at = self.home().0.unwrap_or_else(|| self.at());
                    let own = self.condition(i);
                    let cond = self.conds.and(here, own);
                    let scope = &mut self.out.scopes[at];
                    let all = scope.macros.entry(name.to_string()).or_default();
                    // Bản khai sau thay bản trước, trừ khi nó chỉ có ở một cấu hình.
                    if cond == scope.cond {
                        all.iter_mut().for_each(|m| m.until = m.until.min(i));
                        // Nhiều bản quá thì bỏ bản cũ nhất đã bị thay.
                        if all.len() >= MAX_MACRO_DEFS {
                            all.remove(0);
                            scope.open = true;
                        }
                    }
                    if all.len() < MAX_MACRO_DEFS {
                        all.push(Macro { exported, cond, def, at: i, until: usize::MAX });
                    } else {
                        scope.open = true;
                    }
                }
            }
            if is_punct(toks, i + 1, '!') && matches!(toks.get(i + 2).map(|t| &t.tok), Some(Tok::Punct('(' | '[' | '{'))) {
                self.call(word, i, here, &mut macro_end);
            }
            match word {
                "struct" | "enum" | "union" | "type" | "trait" => {
                    if let Some(name) = next_word(toks, i + 1) {
                        let own = self.condition(before_qualifiers(toks, i));
                        let cond = self.conds.and(here, own);
                        // `gen! { type redis => 1 }` không khai kiểu nào.
                        let (home, call) = self.home();
                        if call.is_none() && home.is_none_or(|h| h == self.at()) || name.starts_with(char::is_uppercase) {
                            self.declare(name, seen(toks, before_qualifiers(toks, i)), cond, What::Type);
                            let at = home.unwrap_or_else(|| self.at());
                            // `struct S(u8);`, `struct S;` là cả một hàm hay một hằng.
                            let body = head(toks, i + 2, &['{', '(', ';']).filter(|k| word == "struct" && !is_punct(toks, *k, '{'));
                            match body {
                                None => _ = self.out.scopes[at].plain.insert(name.to_string()),
                                Some(k) if has_private(toks, k) => _ = self.out.scopes[at].closed.insert(name.to_string()),
                                Some(_) => {}
                            }
                            if word == "enum" && i >= enum_end {
                                let (found, end) = variants(toks, i + 2);
                                enum_end = end;
                                let fielded = found.iter().filter(|(_, fields)| *fields).map(|(name, _)| name.clone());
                                self.out.scopes[at].fielded.extend(fielded);
                                let found = found.into_iter().map(|(name, _)| name);
                                self.out.scopes[at].enums.entry(name.to_string()).or_default().extend(found);
                            }
                        }
                    }
                    i += 1;
                }
                "mod" => i = self.module_item(i, here),
                "use" => i = self.use_item(i, here),
                // `extern crate serde;`, `extern crate foo as bar;`.
                "extern" if next_word(toks, i + 1) == Some("crate") => {
                    if let Some(name) = next_word(toks, i + 2) {
                        let bound = match next_word(toks, i + 3) {
                            Some("as") => next_word(toks, i + 4),
                            _ => Some(name),
                        };
                        let own = self.condition(i);
                        let cond = self.conds.and(here, own);
                        let target = UsePath { path: name.to_string(), rooted: true, external: true };
                        self.push(target.clone(), Written::Use, (i, toks[i].line), cond);
                        if uses_macros(toks, &self.squares, i) {
                            self.out.macro_crates.push((name.to_string(), cond));
                        }
                        if let Some(bound) = bound.filter(|b| *b != "_") {
                            self.declare(bound, seen(toks, i), cond, What::Use(target));
                        }
                    }
                    i += 3;
                }
                _ => {
                    // `::$krate::x` trong thân `macro_rules!`: chưa biết `$krate` là gì.
                    let unknown = word.starts_with('$') && !word.starts_with("$crate");
                    if let Some(rooted) = path_start(toks, &self.squares, i, word).filter(|_| !unknown) {
                        let mut cond = if item.1 == depth { self.conds.and(here, item.0) } else { here };
                        if i > 0 && is_punct(toks, i - 1, ']') {
                            let own = self.condition(i);
                            cond = self.conds.and(cond, own);
                        }
                        let path = word.strip_prefix('$').unwrap_or(word);
                        let rooted = rooted && !matches!(path.split("::").next(), Some("crate" | "self" | "super"));
                        let target = UsePath { path: path.to_string(), rooted, external: false };
                        self.push(target, Written::Direct, (i, toks[i].line), cond);
                    }
                    i += 1;
                }
            }
        }
    }

    fn push(&mut self, target: UsePath, written: Written, (at, line): (usize, usize), cond: Cond) {
        let space = match self.toks.get(at + 1).map(|t| &t.tok) {
            Some(Tok::Punct('(')) if written == Written::Direct => Space::Call,
            Some(Tok::Punct('!')) if matches!(self.toks.get(at + 2).map(|t| &t.tok), Some(Tok::Punct('(' | '[' | '{'))) => Space::Macro,
            _ => Space::Any,
        };
        let body_of = self.rules.as_ref().filter(|(_, end)| at < *end).map(|(name, _)| Rc::clone(name));
        self.out.refs.push(PathRef { at, space, body_of, ..PathRef::new(target, written, line, self.at(), cond) });
    }

    fn call(&mut self, word: &str, i: usize, here: Cond, macro_end: &mut usize) {
        /// Macro của thư viện chuẩn và vài macro quen thuộc không bao giờ sinh module.
        const PLAIN: &[&str] = &["thread_local", "lazy_static", "compile_error", "macro_rules", "include", "bitflags"];
        let last = word.rsplit("::").next().unwrap_or(word);
        let mut call = Call { path: word.to_string(), scope: self.at(), cond: here, open: i + 2, names: HashSet::new() };
        let Some(home) = self.home().0 else {
            if !rustmacro::is_plain(word) && !PLAIN.contains(&last) {
                self.out.calls.push(call);
            }
            return;
        };
        self.out.scopes[home].open |= last == "include";
        if PLAIN.contains(&last) {
            return;
        }
        // Mỗi lời gọi đọc hết phần của nó, nên lồng trong một macro quá dài thì khỏi đọc: các
        // chữ đó đã tính cho macro bọc ngoài.
        if i >= *macro_end || *macro_end - i <= MAX_ARGS / 4 {
            *macro_end = macro_names(self.toks, i + 2, &mut call.names).max(*macro_end);
        }
        let own = self.condition(i);
        call.cond = self.conds.and(here, own);
        if call.cond != NEVER {
            self.out.scopes[home].calls.push(call);
        }
    }

    fn module_item(&mut self, i: usize, here: Cond) -> usize {
        let toks = self.toks;
        let (name, after) = match next_word(toks, i + 1) {
            Some(name) => (name.to_string(), i + 2),
            // `paste! { mod [<redis _pool>] { … } }`.
            None => match rustmacro::pasted(toks, i + 1) {
                Some(found) => found,
                None => return i + 1,
            },
        };
        let own = self.condition(i);
        let cond = self.conds.and(here, own);
        let seen = seen(toks, i);
        if is_punct(toks, after, '{') {
            let inner = self.inner_condition(after + 1);
            let cond = self.conds.and(cond, inner);
            let home = self.home();
            let outer = self.at();
            let path = self.places(i);
            self.enter(Block::Module, cond, Some(&name), None);
            let inside = self.at();
            if inside != outer {
                let scope = &mut self.out.scopes[inside];
                scope.uses_macros |= uses_macros(toks, &self.squares, i);
                scope.path = path;
            }
            if inside != outer && cond != NEVER {
                let at = home.0.unwrap_or(outer);
                let decl = Decl { seen, cond, call: home.1, what: What::Inline(inside) };
                self.out.scopes[at].decls.entry(name).or_default().push(decl);
            }
            return after + 1;
        }
        if is_punct(toks, after, ';') {
            let (files, usual) = self.places(i);
            let uses_macros = uses_macros(toks, &self.squares, i);
            // `mod x;` không khai được trong thân hàm: khối ở đây là macro bọc ngoài.
            self.declare(&name, seen, cond, What::File { files, usual, uses_macros });
        }
        after
    }

    /// Các file mà `#[path]` trước `mod` ở `i` chỉ tới. Có nhiều cái thì cái đầu áp dụng
    /// được là cái có hiệu lực.
    fn places(&mut self, i: usize) -> (Vec<(String, Cond)>, Cond) {
        let mut files = Vec::new();
        let mut rest = ALWAYS;
        for a in attributes(self.toks, &self.squares, i).into_iter().rev() {
            let mut found = Vec::new();
            self.path_attribute(a, ALWAYS, 0, &mut found);
            for (file, cond) in found {
                let when = self.conds.and(rest, cond);
                files.push((file, when));
                let not = self.conds.not(cond);
                rest = self.conds.and(rest, not);
            }
        }
        (files, rest)
    }

    /// `path = "…"`, hay `cfg_attr(…, path = "…")` lồng mấy tầng cũng được.
    fn path_attribute(&mut self, a: &[Token], cond: Cond, depth: usize, out: &mut Vec<(String, Cond)>) {
        const MAX_DEPTH: usize = 8;
        match (next_word(a, 0), a.get(2).map(|t| &t.tok)) {
            (Some("path"), Some(Tok::Str(file))) if is_punct(a, 1, '=') => out.push((file.clone(), cond)),
            (Some("cfg_attr"), _) if a.len() > 3 && depth < MAX_DEPTH => {
                let parts = split_commas(&a[2..a.len() - 1]);
                let Some((first, rest)) = parts.split_first() else { return };
                let own = self.conds.read(first, self.package);
                let cond = self.conds.and(cond, own);
                for part in rest {
                    self.path_attribute(part, cond, depth + 1, out);
                }
            }
            _ => {}
        }
    }

    fn use_item(&mut self, i: usize, here: Cond) -> usize {
        let toks = self.toks;
        let seen = seen(toks, i);
        let rooted = is_punct(toks, i + 1, ':') && is_punct(toks, i + 2, ':');
        let own = self.condition(i);
        let cond = self.conds.and(here, own);
        let head = toks[i + 1..].iter().take(3).find(|t| matches!(t.tok, Tok::Word(_))).map_or(0, |t| t.line);
        let mut leaves = Vec::new();
        let end = tree(toks, i + 1, "", &mut leaves);
        for leaf in leaves.into_iter().filter(|l| !l.path.is_empty()) {
            // Trong phần khai triển của macro, `use $n::{A, B}` tính theo `$n`.
            let line = if leaf.line == 0 { head } else { leaf.line };
            let path = leaf.path.strip_prefix("$crate").map_or(leaf.path.clone(), |rest| format!("crate{rest}"));
            // `use $n::x;` trong thân `macro_rules!`: chưa biết `$n` là gì.
            if path.starts_with('$') {
                continue;
            }
            let target = UsePath { path, rooted, external: false };
            let written = if leaf.glob { Written::Glob } else { Written::Use };
            self.push(target.clone(), written, (i, line), cond);
            if cond == NEVER {
                continue;
            }
            if leaf.glob {
                let (home, call) = self.home();
                let at = home.unwrap_or_else(|| self.at());
                let modules = brings_modules(&target.path);
                let scope = &mut self.out.scopes[at];
                if let Some(modules) = modules {
                    let globs = if modules { &mut scope.globs } else { &mut scope.variants };
                    globs.push(Glob { target, seen: seen.clone(), cond, call });
                }
            } else if let Some(name) = leaf.name {
                self.declare(&name, seen.clone(), cond, What::Use(target));
            }
        }
        end
    }
}

/// `{` ở `i` mở một khối `extern "C" { … }`: trả về chỗ chữ `extern`.
fn extern_block(toks: &[Token], i: usize) -> Option<usize> {
    let at = i.checked_sub(1)?;
    let at = if matches!(toks[at].tok, Tok::Str(_)) { at.checked_sub(1)? } else { at };
    (next_word(toks, at) == Some("extern")).then_some(at)
}

/// Dấu đầu tiên thuộc `stop` sau tên của một kiểu, không kể trong `<…>`; `where` thì coi như
/// không có.
fn head(toks: &[Token], from: usize, stop: &[char]) -> Option<usize> {
    const MAX_HEAD: usize = 1024;
    let mut angle = 0usize;
    let mut k = from;
    for _ in 0..MAX_HEAD {
        match &toks.get(k)?.tok {
            Tok::Punct(c) if angle == 0 && stop.contains(c) => return Some(k),
            Tok::Punct('{' | '(' | '[') => k = rustmacro::group_end(toks, k)?.max(k + 1) - 1,
            Tok::Punct('<') => angle += 1,
            Tok::Punct('>') if !is_punct(toks, k - 1, '-') && !is_punct(toks, k - 1, '=') => angle = angle.saturating_sub(1),
            Tok::Punct(';' | '}') => return None,
            Tok::Word(w) if w == "where" && stop.contains(&'(') => return None,
            _ => {}
        }
        k += 1;
    }
    None
}

/// `(…)` mở ở `open` có trường không viết `pub`.
fn has_private(toks: &[Token], open: usize) -> bool {
    if !is_punct(toks, open, '(') {
        return false;
    }
    const MAX_FIELDS: usize = 1024;
    let (mut angle, mut group) = (0usize, 0usize);
    let mut starts = true;
    for k in open + 1..toks.len().min(open + MAX_FIELDS) {
        match &toks[k].tok {
            // `#[serde(skip)]` trước `pub`.
            Tok::Punct('#') if starts && group == 0 => {}
            Tok::Punct('[') if starts && (group > 0 || is_punct(toks, k - 1, '#')) => group += 1,
            Tok::Punct(')') if group == 0 => return false,
            Tok::Punct('(' | '[' | '{') if group > 0 || !starts => group += 1,
            Tok::Punct(')' | ']' | '}') if group > 0 => group -= 1,
            _ if group > 0 => {}
            Tok::Word(w) if starts && w == "pub" => starts = false,
            _ if starts => return true,
            Tok::Punct('<') => angle += 1,
            Tok::Punct('>') if !is_punct(toks, k - 1, '-') => angle = angle.saturating_sub(1),
            Tok::Punct(',') if angle == 0 => starts = true,
            _ => {}
        }
    }
    false
}

/// Tên các biến thể của `enum E<…> { … }` và nó có viết `{ … }` không, đọc từ sau tên của
/// enum, và chỗ hết.
fn variants(toks: &[Token], from: usize) -> (Vec<(String, bool)>, usize) {
    let mut out = Vec::new();
    let Some(mut k) = head(toks, from, &['{']) else { return (out, from) };
    let mut depth = 0usize;
    while k < toks.len() {
        match &toks[k].tok {
            Tok::Punct('{' | '(' | '[') => depth += 1,
            Tok::Punct('}' | ')' | ']') => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Tok::Word(w) if depth == 1 && [',', '{', ']'].iter().any(|c| is_punct(toks, k - 1, *c)) => out.push((w.clone(), is_punct(toks, k + 1, '{'))),
            _ => {}
        }
        k += 1;
    }
    (out, k)
}

fn uses_macros(toks: &[Token], squares: &Squares, i: usize) -> bool {
    has_attribute(toks, squares, i, "macro_use")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::rust_tokens;

    /// Tên mà mỗi câu `use` ở tầng ngoài cùng đưa vào module của file, theo thứ tự chữ.
    fn names(src: &str) -> Vec<(String, String)> {
        let file = read(&rust_tokens(src), "", &mut Conds::default(), false);
        let mut out = Vec::new();
        for (name, decls) in &file.scopes[0].decls {
            out.extend(decls.iter().filter_map(|d| match &d.what {
                What::Use(p) => Some((name.clone(), p.path.clone())),
                _ => None,
            }));
        }
        out.sort();
        out
    }

    #[test]
    fn ten_duoc_dua_vao_pham_vi() {
        let src = "\
use crate::Error;
pub use self::error::{Error as Failure, Code};
pub use libsqlite3_sys as ffi;
use crate::a::{b::{C, D as Dd}, self};
pub use crate::model::*;
use crate::x as _;
extern crate serde;
";
        let want = [
            ("C", "crate::a::b::C"),
            ("Code", "self::error::Code"),
            ("Dd", "crate::a::b::D"),
            ("Error", "crate::Error"),
            ("Failure", "self::error::Error"),
            ("a", "crate::a"),
            ("ffi", "libsqlite3_sys"),
            ("serde", "serde"),
        ];
        assert_eq!(names(src), want.map(|(n, p)| (n.to_string(), p.to_string())));
        let mut all = uses(&rust_tokens(src));
        all.sort();
        assert_eq!(all, names(src));
    }

    /// Chỉ `use` ở tầng ngoài cùng của file mới đưa tên vào module của file.
    #[test]
    fn ten_trong_ham_hay_mod_long_khong_vao_pham_vi_file() {
        let src = "mod inner { pub use crate::x::Y; }\nfn f() { use a::B; }\npub use c::D;\n";
        assert_eq!(names(src), [("D".to_string(), "c::D".to_string())]);
        assert_eq!(uses(&rust_tokens(src)).len(), 3);
    }
}
