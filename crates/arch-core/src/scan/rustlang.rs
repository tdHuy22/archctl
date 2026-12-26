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
}

pub fn extract(toks: &[Token]) -> Vec<Import> {
    let (leaves, direct) = walk(toks);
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
    walk(toks).0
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
    /// Tên → đường dẫn mà nó đại diện (tên nhập bằng `use`, module con), hay
    /// `None`: kiểu khai tại chỗ.
    names: Vec<HashMap<String, Option<Target>>>,
}

#[derive(Clone)]
struct Target {
    path: String,
    /// Do `use` đưa vào, và câu `use` đó đã là một phụ thuộc.
    used: bool,
}

impl Scopes {
    fn new() -> Self {
        Scopes { outer: vec![None], open: vec![0], names: vec![HashMap::new()] }
    }

    fn current(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    /// Quá [`MAX_SCOPES`] tầng thì dùng chung phạm vi đang mở, để việc tra tên
    /// không dài theo độ lồng của mã đối kháng.
    fn enter(&mut self, module: bool) {
        let mut at = self.current();
        if self.open.len() < MAX_SCOPES {
            self.outer.push((!module).then_some(at));
            self.names.push(HashMap::new());
            at = self.outer.len() - 1;
        }
        self.open.push(at);
    }

    fn leave(&mut self) {
        if self.open.len() > 1 {
            self.open.pop();
        }
    }

    fn declare(&mut self, name: &str, target: Option<Target>) {
        let at = self.current();
        let slot = self.names[at].entry(name.to_string()).or_default();
        if target.is_some() {
            *slot = target;
        }
    }

    fn find(&self, from: usize, name: &str) -> Option<&Option<Target>> {
        let mut at = Some(from);
        while let Some(scope) = at {
            if let Some(found) = self.names[scope].get(name) {
                return Some(found);
            }
            at = self.outer[scope];
        }
        None
    }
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
/// Còn sót một loại không phân biệt được trong một file: tên tới từ `use
/// super::*`. Nên `a::b` được ghi là `::a::b` — "crate `a`" — để bước phân
/// giải đối chiếu với `Cargo.toml` và bỏ khi không có crate nào như vậy.
fn walk(toks: &[Token]) -> (Vec<Leaf>, Vec<Import>) {
    let mut out: Vec<Leaf> = Vec::new();
    let mut direct: Vec<Direct> = Vec::new();
    let mut scopes = Scopes::new();
    let mut depth = 0usize;
    // `mod tên { ... }` đang mở, kèm độ sâu ngoặc ngay bên ngoài nó.
    let mut inline: Vec<(String, usize)> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let word = match &toks[i].tok {
            Tok::Punct('{') => {
                depth += 1;
                scopes.enter(false);
                i += 1;
                continue;
            }
            Tok::Punct('}') => {
                depth = depth.saturating_sub(1);
                scopes.leave();
                if inline.last().is_some_and(|(_, outer)| *outer == depth) {
                    inline.pop();
                }
                i += 1;
                continue;
            }
            Tok::Word(word) => word.as_str(),
            _ => {
                i += 1;
                continue;
            }
        };
        let names: Vec<&str> = inline.iter().map(|(n, _)| n.as_str()).collect();
        let start = out.len();
        match word {
            "struct" | "enum" | "union" | "type" | "trait" => {
                if let Some(name) = next_word(toks, i + 1) {
                    scopes.declare(name, None);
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
                scopes.declare(name, Some(Target { path, used: false }));
                i += 2;
                if is_punct(toks, i, '{') {
                    if inline.len() < MAX_MODS {
                        inline.push((name.to_string(), depth));
                    }
                    scopes.enter(true);
                    depth += 1;
                    i += 1;
                }
                continue;
            }
            "use" => i = tree(toks, i + 1, "", &mut out),
            // `extern crate serde;`, `extern crate foo as bar;` — cách viết cũ,
            // vẫn gặp.
            "extern" if next_word(toks, i + 1) == Some("crate") => {
                if let Some(name) = next_word(toks, i + 2) {
                    let bound = match next_word(toks, i + 3) {
                        Some("as") => next_word(toks, i + 4),
                        _ => Some(name),
                    };
                    out.push(Leaf {
                        path: name.to_string(),
                        name: bound.filter(|b| *b != "_").map(str::to_string),
                        line: toks[i].line,
                        top: false,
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
        for leaf in &mut out[start..] {
            leaf.path = from_file_module(&leaf.path, &names);
            leaf.top = depth == 0;
            if let Some(name) = &leaf.name {
                scopes.declare(name, Some(Target { path: leaf.path.clone(), used: true }));
            }
        }
    }
    // Tra tên sau khi đọc hết file: item trong Rust dùng được trước chỗ khai.
    let direct = direct.into_iter().filter_map(|d| d.import(&scopes)).collect();
    (out, direct)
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
    fn import(self, scopes: &Scopes) -> Option<Import> {
        let (first, rest) = self.path.split_once("::").unwrap_or((&self.path, ""));
        if matches!(first, "crate" | "self" | "super") {
            return Some(Import::local(self.path, self.line));
        }
        let found = if self.rooted { None } else { scopes.find(self.scope, first) };
        match found {
            None => Some(Import::local(format!("::{}", self.path), self.line)),
            Some(None) => None,
            Some(Some(target)) => {
                let mut import = Import::local(format!("{}::{rest}", target.path), self.line);
                import.via = target.used.then(|| target.path.clone());
                Some(import)
            }
        }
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
    for i in (at.saturating_sub(MAX_BACK)..=at).rev() {
        if is_punct(toks, i, '>') && !arrow(i) {
            level += 1;
        } else if is_punct(toks, i, '<') {
            level -= 1;
            if level == 0 {
                return !(i > 0 && matches!(next_word(toks, i - 1), Some("impl" | "for")));
            }
        }
    }
    true
}

/// Trần cho mã đối kháng; mã thật chỉ vài tầng, vài đoạn. Quá trần thì `mod`
/// lồng thêm được coi như không có, và các đoạn cuối đường dẫn bị cắt.
const MAX_MODS: usize = 64;
const MAX_SEGMENTS: usize = 64;
const MAX_SCOPES: usize = 256;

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
                out.push(Leaf { path, name: None, line, top: false });
                return i + 4;
            }
            _ => {}
        }
    }
    if next_word(toks, i + 1) == Some("as") {
        let alias = next_word(toks, i + 2);
        out.push(Leaf { path, name: alias.filter(|a| *a != "_").map(str::to_string), line, top: false });
        return i + 3;
    }
    let name = path.rsplit("::").next().filter(|n| !n.is_empty()).map(str::to_string);
    out.push(Leaf { path, name, line, top: false });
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
