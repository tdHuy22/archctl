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

use super::Import;
use super::lexer::{Tok, Token};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

/// Một lá của cây `use`: đường dẫn tới thứ được nhập, và tên nó mang trong phạm
/// vi. `None` khi là `*` hoặc `as _` — không đưa tên nào vào.
struct Leaf {
    path: String,
    name: Option<String>,
    line: usize,
    /// Nằm ở tầng ngoài cùng của file, không trong thân hàm hay `mod` lồng nào.
    /// Chỉ những tên này vào phạm vi của module file.
    top: bool,
    /// `use a::*`.
    glob: bool,
}

pub fn extract(toks: &[Token]) -> Vec<Import> {
    let Walked { leaves, direct, .. } = walk(toks);
    let mut out: Vec<Import> =
        leaves.into_iter().filter(|l| !l.path.is_empty()).map(|l| Import::local(l.path, l.line)).collect();
    let mut seen: HashSet<String> = out.iter().map(|i| i.spec.clone()).collect();
    for import in direct {
        // `use a::b` đã nói thì `::a::b()` viết thẳng không nói thêm gì.
        if !seen.contains(import.spec.trim_start_matches(':')) && seen.insert(import.spec.clone()) {
            out.push(import);
        }
    }
    // Sắp ổn định: các lá của cùng một `use` giữ thứ tự viết.
    out.sort_by_key(|i| i.line);
    out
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
/// `extern crate`.
pub fn bindings(toks: &[Token]) -> Vec<(String, String)> {
    leaves(toks).into_iter().filter(|l| l.top).filter_map(|l| Some((l.name?, l.path))).collect()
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
    /// Xem [`Target::conditional`].
    pub conditional: bool,
}

/// Tên của một module có thân nằm trong file.
#[derive(Debug, Default)]
pub struct Module {
    pub names: HashMap<String, ModuleName>,
    /// `(module, có pub)` của mỗi `use …::*`.
    pub globs: Vec<(String, bool)>,
}

#[derive(Debug, Default)]
pub struct ModuleNames {
    /// `self` là module của chính file; `self::a::b` là `mod` viết lồng. Đường
    /// dẫn bên trong đều đã đổi về module của file.
    pub modules: HashMap<String, Module>,
    /// `(tên mới, crate)` của `extern crate a as b;` ở tầng ngoài cùng. Trong
    /// file gốc thì tên mới dùng được ở cả crate.
    pub renamed_crates: Vec<(String, String)>,
    /// Tên mà một macro trong file có thể sinh ra module: `gen! { redis }`.
    pub generated: HashSet<String>,
}

/// Glob không biết đưa vào tên gì. Có nó thì bước phân giải không được kết luận
/// rằng một tên lạ là crate.
pub const UNKNOWN_GLOB: &str = "*";

pub fn module_names(toks: &[Token]) -> ModuleNames {
    let Walked { mut scopes, renamed_crates, .. } = walk(toks);
    let modules = std::mem::take(&mut scopes.modules)
        .into_iter()
        .map(|(path, at)| {
            let names = std::mem::take(&mut scopes.names[at])
                .into_iter()
                .map(|(name, e)| {
                    let conditional = e.target.as_ref().is_some_and(|t| t.conditional);
                    (name, ModuleName { path: e.target.map(|t| t.path), public: e.public, conditional })
                })
                .collect();
            (path, Module { names, globs: std::mem::take(&mut scopes.globs[at]) })
        })
        .collect();
    ModuleNames { modules, renamed_crates, generated: scopes.generated }
}

struct Walked {
    leaves: Vec<Leaf>,
    direct: Vec<Import>,
    scopes: Scopes,
    renamed_crates: Vec<(String, String)>,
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
    /// `(module, có pub)` của mỗi `use …::*` trong phạm vi đó.
    globs: Vec<Vec<(String, bool)>>,
    /// Đường dẫn của mỗi module có thân nằm trong file này → phạm vi của nó.
    modules: HashMap<String, usize>,
    kinds: Vec<Block>,
    /// Tên mà macro có thể sinh ra module: `gen! { redis }`, hay `mod redis { }`
    /// trong `macro_rules!`. Không biết chắc, nên tên này không chắc là crate.
    generated: HashSet<String>,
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

#[derive(Default)]
struct Reach {
    /// Phạm vi đó, rồi các module trong file.
    inside: Vec<usize>,
    /// Glob ra ngoài file.
    outside: Vec<String>,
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
    Name(&'a Target),
    /// Kiểu khai tại chỗ.
    Local,
    /// Không có trong file; có thể tới từ các glob này.
    Outside(Vec<String>),
}

#[derive(Clone)]
struct Target {
    path: String,
    /// Do `use` đưa vào, và câu `use` đó đã là một phụ thuộc.
    used: bool,
    /// `use` nằm trong macro bọc ngoài: có thể chỉ đúng ở một cấu hình.
    conditional: bool,
}

impl Scopes {
    fn new() -> Self {
        Scopes {
            outer: vec![None],
            open: vec![0],
            names: vec![HashMap::new()],
            globs: vec![Vec::new()],
            modules: HashMap::from([("self".to_string(), 0)]),
            kinds: vec![Block::Module],
            generated: HashSet::new(),
            reach: vec![OnceCell::new()],
        }
    }

    fn current(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    /// Quá [`MAX_SCOPES`] tầng thì dùng chung phạm vi đang mở, để việc tra tên
    /// không dài theo độ lồng của mã đối kháng.
    fn enter(&mut self, kind: Block) {
        let mut at = self.current();
        if self.open.len() < MAX_SCOPES {
            self.outer.push((kind != Block::Module).then_some(at));
            self.kinds.push(kind);
            self.names.push(HashMap::new());
            self.globs.push(Vec::new());
            self.reach.push(OnceCell::new());
            at = self.outer.len() - 1;
        }
        self.open.push(at);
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
            let keep = slot.target.as_ref().is_some_and(|old| {
                new.used && (!old.used || new.path.strip_prefix(&old.path).is_some_and(|r| r.starts_with("::")))
            });
            if !keep {
                slot.target = Some(new);
            }
        }
    }

    /// `mod x;` nằm trong một khối thì khối đó là macro (`cfg_if!`), vì trong
    /// thân hàm không khai được module có file riêng: tên thuộc về module.
    fn declare_in_module(&mut self, name: &str, public: bool, target: Option<Target>) {
        let at = self.module();
        self.names[at].entry(name.to_string()).and_modify(|e| e.public |= public).or_insert(Entry { target, public });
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
        let mut outside: Vec<String> = Vec::new();
        while let Some(scope) = at {
            at = self.outer[scope];
            // Phần lớn khối không khai gì.
            if self.names[scope].is_empty() && self.globs[scope].is_empty() {
                continue;
            }
            let reach = self.reach[scope].get_or_init(|| self.reach_of(scope));
            if let Some(e) = reach.inside.iter().find_map(|m| self.names[*m].get(name)) {
                return e.target.as_ref().map_or(Found::Local, Found::Name);
            }
            for glob in &reach.outside {
                if outside.len() < MAX_GLOBS && !outside.contains(glob) {
                    outside.push(glob.clone());
                }
            }
        }
        if self.generated.contains(name) || outside.len() == MAX_GLOBS {
            outside.push(UNKNOWN_GLOB.to_string());
        }
        Found::Outside(outside)
    }

    fn reach_of(&self, scope: usize) -> Reach {
        let mut reach = Reach { inside: vec![scope], outside: Vec::new() };
        let mut steps = 0;
        let mut at = 0;
        while let Some(&scope) = reach.inside.get(at) {
            at += 1;
            for (glob, _) in &self.globs[scope] {
                steps += 1;
                let full = match self.modules.get(glob) {
                    Some(m) if reach.inside.contains(m) => false,
                    Some(m) => {
                        reach.inside.push(*m);
                        reach.inside.len() > MAX_GLOBS
                    }
                    None if reach.outside.contains(glob) => false,
                    None => {
                        reach.outside.push(glob.clone());
                        reach.outside.len() >= MAX_GLOBS
                    }
                };
                if full || steps >= MAX_GLOB_STEPS {
                    reach.outside.truncate(MAX_GLOBS - 1);
                    reach.outside.push(UNKNOWN_GLOB.to_string());
                    return reach;
                }
            }
        }
        reach
    }
}

/// `use a::*` này có thể đưa vào một tên module hay crate không. Thư viện chuẩn
/// không có gì trùng tên crate ngoài; `use Kind::*` chỉ đưa vào biến thể.
fn brings_modules(glob: &str) -> bool {
    let first = glob.split("::").next().unwrap_or_default();
    let last = glob.rsplit("::").next().unwrap_or_default();
    !matches!(first, "std" | "core" | "alloc") && !last.starts_with(char::is_uppercase)
}

/// Gộp đường dẫn viết rời: `crate :: b`, `crate::/* c */b`. Lexer chỉ gộp khi
/// các ký tự liền nhau.
fn join_paths(toks: &[Token]) -> Cow<'_, [Token]> {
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
fn closes_attribute(toks: &[Token], i: usize) -> bool {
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

/// Dấu `{` ở `i` trong khai báo hàm là tham số hằng (`Foo<{ N }>`), không phải
/// thân hàm.
fn const_argument(toks: &[Token], i: usize) -> bool {
    const MAX_LEN: usize = 16;
    let Some(close) = (i + 1..i + MAX_LEN).find(|&k| is_punct(toks, k, '}')) else { return false };
    let after = |c| is_punct(toks, close + 1, c);
    after('>') || after(',') && i > 0 && (is_punct(toks, i - 1, '<') || is_punct(toks, i - 1, ','))
}

/// Các tên đứng riêng trong ngoặc mở ở `open`, như `redis` trong `gen! { redis,
/// pub kafka => "x" }`, và vị trí ngoặc đóng. Thân hàm trong đó thì bỏ qua: biến
/// không phải tên module.
fn macro_names(toks: &[Token], open: usize, out: &mut HashSet<String>) -> usize {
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

/// Câu ở `i` (`use`, `mod`) có `pub` hay `pub(…)` đứng trước không.
fn is_public(toks: &[Token], i: usize) -> bool {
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
    let toks = &join_paths(toks);
    let mut out: Vec<Leaf> = Vec::new();
    let mut direct: Vec<Direct> = Vec::new();
    let mut uses: Vec<Direct> = Vec::new();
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
    let mut i = 0;
    while i < toks.len() {
        let word = match &toks[i].tok {
            Tok::Punct('{') => {
                depth += 1;
                let function = signature == Some(0) && !const_argument(toks, i);
                if function {
                    signature = None;
                }
                scopes.enter(if function { Block::Function } else { block_kind(toks, i, closed, scopes.kinds[scopes.current()]) });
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
        if i >= macro_end
            && is_punct(toks, i + 1, '!')
            && ['{', '(', '['].iter().any(|c| is_punct(toks, i + 2, *c))
            && scopes.home() == Home::Module
        {
            macro_end = macro_names(toks, i + 2, &mut scopes.generated);
        }
        let names: Vec<&str> = inline.iter().map(|(n, _)| n.as_str()).collect();
        let start = out.len();
        let mut public = false;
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
                let Some(name) = next_word(toks, i + 1) else {
                    i += 1;
                    continue;
                };
                let path = from_file_module(&format!("self::{name}"), &names);
                let target = Target { path: path.clone(), used: false, conditional: false };
                let public = is_public(toks, i);
                scopes.declare(name, public, Some(target.clone()));
                i += 2;
                if scopes.in_block() {
                    if is_punct(toks, i, ';') {
                        scopes.declare_in_module(name, public, Some(target));
                    } else {
                        match scopes.home() {
                            Home::Module => scopes.declare_in_module(name, public, Some(target)),
                            Home::Unknown => {
                                scopes.generated.insert(name.to_string());
                            }
                            Home::Block => {}
                        }
                    }
                }
                if is_punct(toks, i, '{') {
                    if inline.len() < MAX_MODS {
                        inline.push((name.to_string(), depth));
                    }
                    scopes.enter(Block::Module);
                    scopes.modules.insert(path, scopes.current());
                    depth += 1;
                    i += 1;
                }
                continue;
            }
            "use" => {
                public = is_public(toks, i);
                i = tree(toks, i + 1, "", &mut out);
            }
            // `extern crate serde;`, `extern crate foo as bar;` — cách viết cũ,
            // vẫn gặp.
            "extern" if next_word(toks, i + 1) == Some("crate") => {
                if let Some(name) = next_word(toks, i + 2) {
                    let bound = match next_word(toks, i + 3) {
                        Some("as") => next_word(toks, i + 4),
                        _ => Some(name),
                    };
                    if let Some(new) = bound.filter(|b| depth == 0 && *b != name) {
                        renamed_crates.push((new.to_string(), name.to_string()));
                    }
                    out.push(Leaf {
                        path: name.to_string(),
                        name: bound.filter(|b| *b != "_").map(str::to_string),
                        line: toks[i].line,
                        top: false,
                        glob: false,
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
        let wrapped = scopes.wrapped();
        for leaf in &mut out[start..] {
            leaf.path = from_file_module(&leaf.path, &names);
            leaf.top = depth == 0;
            if let Some(name) = &leaf.name {
                let target = Target { path: leaf.path.clone(), used: true, conditional: false };
                if wrapped {
                    scopes.declare_in_module(name, public, Some(Target { conditional: true, ..target.clone() }));
                }
                scopes.declare(name, public, Some(target));
            }
            if leaf.glob && brings_modules(&leaf.path) {
                let at = scopes.current();
                scopes.globs[at].push((leaf.path.clone(), public));
                if wrapped {
                    let at = scopes.module();
                    scopes.globs[at].push((leaf.path.clone(), public));
                }
            }
            // `use net::http` sau `use crate::net`, hay sau `mod net;`.
            if leaf.path.contains("::") && !leaf.path.starts_with(char::is_uppercase) {
                uses.push(Direct { path: leaf.path.clone(), line: leaf.line, rooted: false, scope: scopes.current() });
            }
        }
    }
    // Tra tên sau khi đọc hết file: item trong Rust dùng được trước chỗ khai.
    let direct = uses
        .into_iter()
        .filter_map(|u| u.through_name(&scopes))
        .chain(direct.into_iter().flat_map(|d| d.imports(&scopes)))
        .collect();
    Walked { leaves: out, direct, scopes, renamed_crates }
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
        let found = if self.rooted { Found::Outside(Vec::new()) } else { scopes.find(self.scope, first) };
        match found {
            Found::Outside(globs) => {
                vec![Import { globs, ..Import::local(format!("::{}", self.path), self.line) }]
            }
            Found::Local => Vec::new(),
            Found::Name(target) => {
                let via = target.used.then(|| target.path.clone());
                let mut out = vec![Import { via, ..Import::local(format!("{}::{rest}", target.path), self.line) }];
                // `cfg_if! { if #[cfg(test)] { use crate::mock::redis; } }`: ở
                // cấu hình kia `redis` vẫn là crate, nếu `Cargo.toml` khai nó.
                if target.conditional && target.path.split("::").next() != Some(first) {
                    let globs = vec![UNKNOWN_GLOB.to_string()];
                    out.push(Import { globs, ..Import::local(format!("::{}", self.path), self.line) });
                }
                out
            }
        }
    }

    /// Đường dẫn của một câu `use` mở đầu bằng tên đã có trong phạm vi. `via`
    /// là chính câu đó như nó được viết, để không báo hai lần cùng một đích.
    fn through_name(self, scopes: &Scopes) -> Option<Import> {
        let (first, rest) = self.path.split_once("::")?;
        if matches!(first, "crate" | "self" | "super") {
            return None;
        }
        let Found::Name(target) = scopes.find(self.scope, first) else { return None };
        // `use log::log;` tự đặt tên `log`: đoạn đầu vẫn là crate.
        if target.path == self.path || target.path == first {
            return None;
        }
        let spec = format!("{}::{rest}", target.path);
        Some(Import { via: Some(self.path), ..Import::local(spec, self.line) })
    }
}

/// Từ ở `i` có mở đầu một đường dẫn phụ thuộc không; nếu có thì gốc của nó đã
/// rõ chưa (xem [`Direct::rooted`]).
fn path_start(toks: &[Token], i: usize, word: &str) -> Option<bool> {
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
const MAX_GLOBS: usize = 16;
/// Số câu `use …::*` đọc cho một phạm vi.
const MAX_GLOB_STEPS: usize = 128;

/// Đường dẫn viết bên trong các `mod` lồng `inline`, đổi về đường dẫn tính từ
/// module của chính file.
///
/// Mỗi `super` đi ra một tầng lồng trước, hết tầng lồng mới tới module cha của
/// file. `self` là tầng lồng trong cùng — không có file riêng, nên về sau nó
/// phân giải ra chính file này.
fn from_file_module(path: &str, inline: &[&str]) -> String {
    let path = match path.match_indices("::").nth(MAX_SEGMENTS - 1) {
        Some((end, _)) => &path[..end],
        None => path,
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
fn tree(toks: &[Token], i: usize, prefix: &str, out: &mut Vec<Leaf>) -> usize {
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
            out.push(Leaf { path: prefix.to_string(), name: None, line: tok.line, top: false, glob: true });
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
                out.push(Leaf { path, name: None, line, top: false, glob: true });
                return i + 4;
            }
            _ => {}
        }
    }
    if next_word(toks, i + 1) == Some("as") {
        let alias = next_word(toks, i + 2);
        out.push(Leaf { path, name: alias.filter(|a| *a != "_").map(str::to_string), line, top: false, glob: false });
        return i + 3;
    }
    let name = path.rsplit("::").next().filter(|n| !n.is_empty()).map(str::to_string);
    out.push(Leaf { path, name, line, top: false, glob: false });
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

fn is_punct(toks: &[Token], at: usize, c: char) -> bool {
    toks.get(at).map(|t| &t.tok) == Some(&Tok::Punct(c))
}

fn next_word(toks: &[Token], at: usize) -> Option<&str> {
    match toks.get(at).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    }
}
