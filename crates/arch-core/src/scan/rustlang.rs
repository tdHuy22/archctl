//! Rust.
//!
//! Khó hơn các ngôn ngữ còn lại vì `use crate::a::b::c` là đường dẫn **logic**
//! trong cây module, không phải đường dẫn file. Phần đoán xem đoạn nào là
//! module và đoạn nào là tên item thuộc về `rustmap.rs`; ở đây là các mảnh cú pháp
//! mà `rustitems.rs` dùng.
//!
//! Lexer đã gộp `a::b::c` thành một từ nhờ `path_separator`, và dừng trước
//! `::{` và `::*`. Phần còn lại của một câu `use` là một cây: ngoặc nhọn lồng
//! nhau, `self`, `*`, `as`. Đọc nó như một cây, không phải một danh sách từ —
//! bản đọc theo danh sách từng coi tên sau `as` là một thành viên, và quên tiền
//! tố của ngoặc lồng.

use super::rustitems::Seen;
use super::lexer::{Tok, Token};
use std::borrow::Cow;
use std::collections::HashSet;

/// Một lá của cây `use`: đường dẫn tới thứ được nhập, và tên nó mang trong phạm
/// vi. `None` khi là `*` hoặc `as _` — không đưa tên nào vào.
pub(super) struct Leaf {
    pub path: String,
    pub name: Option<String>,
    pub line: usize,
    /// `use a::*`.
    pub glob: bool,
}

/// Kiểu có sẵn cũng viết được `u32::MAX`, `str::from_utf8`.
const PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
    "f16", "f32", "f64", "f128",
];

/// `#[rustfmt::skip]`, `#[allow(clippy::all)]`: tên công cụ, không phải crate.
const TOOLS: &[&str] = &["rustfmt", "clippy", "rustdoc", "miri", "diagnostic"];

/// `use a::*` này có thể đưa vào một tên module hay crate không; `use Kind::*` chỉ đưa
/// vào biến thể. `None`: thư viện chuẩn, không có gì trùng tên crate ngoài.
pub(super) fn brings_modules(glob: &str) -> Option<bool> {
    let first = glob.split("::").next().unwrap_or_default();
    let last = glob.rsplit("::").next().unwrap_or_default();
    (!matches!(first, "std" | "core" | "alloc")).then(|| !last.starts_with(char::is_uppercase))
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
            && let Some(Token { tok: Tok::Word(word), line }) = out.last_mut()
        {
            word.push_str("::");
            word.push_str(next);
            // `crate::$m::go`: chữ của thân macro không có dòng, chữ của lời gọi thì có.
            if *line == 0 {
                *line = toks[i + 2].line;
            }
            i += 3;
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    Cow::Owned(out)
}

/// `#[serde(default = "crate::a::f")]`: chuỗi là một đường dẫn hay một kiểu, macro đọc nó như
/// mã. Đổi chuỗi đó thành token của nó.
pub(crate) fn open_strings(toks: Vec<Token>, lex: impl Fn(&str) -> Vec<Token>) -> Vec<Token> {
    const ATTRIBUTES: &[&str] =
        &["serde", "schemars", "serde_as", "derivative", "educe", "prost", "darling", "builder", "validate"];
    const KEYS: &[&str] = &[
        "as", "bound", "compare_with", "crate", "custom", "default", "deserialize_as", "deserialize_with", "enumeration",
        "format_with", "from", "function", "getter", "hash_with", "into", "oneof", "remote", "schema_with", "serialize_as",
        "serialize_with", "skip_serializing_if", "try_from", "with",
    ];
    // Khóa mà ở thuộc tính nào cũng là mã.
    const CODE: &[&str] = &[
        "compare_with", "custom", "deserialize_with", "format_with", "function", "getter", "hash_with", "schema_with",
        "serialize_with", "skip_serializing_if", "with",
    ];
    // Chỗ mà chuỗi là chữ, dù trông như đường dẫn.
    const TEXT: &[&str] = &[
        "about", "alias", "all", "any", "case", "cfg", "code", "content", "debug", "default_value", "deprecated", "description",
        "display", "doc", "error", "expect", "expected", "expecting", "export_name", "feature", "fields", "help", "input", "label",
        "link", "long_about", "message", "module", "name", "namespace", "not", "note", "parameterized", "reason", "rename",
        "rename_all", "serialize", "signature", "summary", "tag", "target", "test_case", "test_matrix", "text_signature", "title",
        "to_string", "url", "value_name", "values", "version",
    ];
    // `#[x(f = "crate::a::f")]`: thuộc tính lạ, mà chuỗi là trọn một đường dẫn từ gốc crate.
    let rooted = |text: &str| {
        let name = |s: &str| s.starts_with(|c: char| c == '_' || c.is_alphabetic()) && s.chars().all(|c| c == '_' || c.is_alphanumeric());
        let mut parts = text.split("::");
        matches!(parts.next(), Some("crate" | "self" | "super")) && text.contains("::") && parts.all(name)
    };
    if !toks.iter().any(|t| matches!(t.tok, Tok::Punct('#'))) {
        return toks;
    }
    let code = |found: &[Token]| {
        let mut open = Vec::new();
        found.iter().any(|t| matches!(t.tok, Tok::Word(_)))
            && found.iter().all(|t| match &t.tok {
                Tok::Punct(c @ ('(' | '[')) => {
                    open.push(*c);
                    true
                }
                Tok::Punct(')') => open.pop() == Some('('),
                Tok::Punct(']') => open.pop() == Some('['),
                Tok::Punct(c) => ":<>,&+=-?*".contains(*c),
                Tok::Word(_) | Tok::Quote(_) => true,
                _ => false,
            })
            && open.is_empty()
    };
    // Tùy chọn mà ngoặc đang mở ở cuối thuộc về.
    fn within(out: &[Token]) -> Option<&str> {
        const MAX_BACK: usize = 256;
        let mut closed = 0usize;
        for k in (1..out.len()).rev().take(MAX_BACK) {
            match out[k].tok {
                Tok::Punct(')') => closed += 1,
                Tok::Punct('(') if closed == 0 => return next_word(out, k - 1),
                Tok::Punct('(') => closed -= 1,
                _ => {}
            }
        }
        None
    }
    let mut out: Vec<Token> = Vec::with_capacity(toks.len());
    // Số `[` đang mở kể từ `#[`, và thuộc tính đang đọc.
    let mut depth = 0usize;
    let mut of: Option<String> = None;
    for t in toks {
        let n = out.len();
        match &t.tok {
            Tok::Punct('[') if depth > 0 => depth += 1,
            Tok::Punct('[') if n > 0 && is_punct(&out, n - 1, '#') || n > 1 && is_punct(&out, n - 1, '!') && is_punct(&out, n - 2, '#') => {
                depth = 1;
                of = None;
            }
            Tok::Punct(']') => depth = depth.saturating_sub(1),
            Tok::Word(w) if depth > 0 && ATTRIBUTES.contains(&w.as_str()) => of = Some(w.clone()),
            Tok::Str(text) if depth > 0 && n > 1 && (rooted(text) || is_punct(&out, n - 1, '=')) => {
                let of = of.as_deref().unwrap_or_default();
                let named = next_word(&out, n - 2).filter(|_| is_punct(&out, n - 1, '='));
                let key = named.filter(|k| match *k {
                    // `bound(serialize = "T: X")`; trong `rename(…)` thì là chữ.
                    "serialize" | "deserialize" => within(&out) == Some("bound"),
                    "map" | "and_then" => of == "darling",
                    // Trường kiểu chuỗi có mặc định là chữ.
                    "default" if of == "prost" => text.contains("::"),
                    k if of.is_empty() => CODE.contains(&k) || KEYS.contains(&k) && text.contains("::"),
                    k => KEYS.contains(&k),
                });
                let key = key.or_else(|| {
                    let inside = within(&out).filter(|w| !w.split("::").any(|w| TEXT.contains(&w)))?;
                    (rooted(text) && named.is_none_or(|k| !TEXT.contains(&k))).then_some(inside)
                });
                let mut found = if key.is_some() { lex(text) } else { Vec::new() };
                if code(&found) {
                    // `with = "m"` gọi `m::serialize`.
                    if named == Some("with") && of == "serde"
                        && let [Token { tok: Tok::Word(w), .. }] = &mut found[..]
                        && !w.contains("::")
                    {
                        w.push_str("::serialize");
                    }
                    out.extend(found.into_iter().map(|f| Token { line: t.line, ..f }));
                    continue;
                }
            }
            _ => {}
        }
        out.push(t);
    }
    out
}

/// Ngoặc vuông nào đi với ngoặc nào, và các `#[…]`, `#![…]` nằm ở đâu. Nhờ vậy thuộc tính
/// dài bao nhiêu cũng tìm được đầu mà không phải lùi từng token.
pub(super) struct Squares {
    /// `(chỗ của `]`, chỗ của `[` đi với nó)`, theo thứ tự.
    pairs: Vec<(u32, u32)>,
    /// Trong ngoặc của mỗi thuộc tính ngoài cùng: `(sau `[`, chỗ của `]`)`, theo thứ tự.
    attributes: Vec<(u32, u32)>,
}

impl Squares {
    pub fn new(toks: &[Token]) -> Self {
        let mut out = Squares { pairs: Vec::new(), attributes: Vec::new() };
        let mut open: Vec<u32> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            match t.tok {
                Tok::Punct('[') => open.push(i as u32),
                Tok::Punct(']') => {
                    let Some(from) = open.pop() else { continue };
                    out.pairs.push((i as u32, from));
                    let at = from as usize;
                    let at = if at > 0 && is_punct(toks, at - 1, '!') { at - 1 } else { at };
                    if at > 0 && is_punct(toks, at - 1, '#') {
                        // Thuộc tính nằm trong nó thì thôi.
                        while out.attributes.last().is_some_and(|(start, _)| *start > from) {
                            out.attributes.pop();
                        }
                        out.attributes.push((from + 1, i as u32));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// `[` đi với `]` ở `i`.
    fn open(&self, i: usize) -> Option<usize> {
        let at = self.pairs.binary_search_by_key(&(i as u32), |p| p.0).ok()?;
        Some(self.pairs[at].1 as usize)
    }

    /// Token ở `i` nằm trong `#[…]`: `#[allow(clippy::x)]`. Ngoài đó thì `clippy::x` là đường dẫn.
    fn in_attribute(&self, i: usize) -> bool {
        let next = self.attributes.partition_point(|a| a.0 as usize <= i);
        next > 0 && i < self.attributes[next - 1].1 as usize
    }
}

/// Ngay trước `i` là một `#[…]`: `if #[cfg(unix)] {`.
pub(super) fn closes_attribute(toks: &[Token], squares: &Squares, i: usize) -> bool {
    i > 0 && squares.open(i - 1).is_some_and(|open| open > 0 && is_punct(toks, open - 1, '#'))
}

/// Kể cả khi nó nằm trong `cfg_attr(…, name)`.
pub(super) fn has_attribute(toks: &[Token], squares: &Squares, i: usize, name: &str) -> bool {
    attributes(toks, squares, i).iter().any(|a| match next_word(a, 0) {
        Some("cfg_attr") => a.iter().any(|t| matches!(&t.tok, Tok::Word(w) if w == name)),
        word => word == Some(name),
    })
}

/// Phần trong ngoặc vuông của các `#[…]` đứng ngay trước item ở `i`.
pub(super) fn attributes<'a>(toks: &'a [Token], squares: &Squares, i: usize) -> Vec<&'a [Token]> {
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
    while end >= 1
        && let Some(open) = squares.open(end - 1)
        && open > 0
        && is_punct(toks, open - 1, '#')
    {
        out.push(&toks[open + 1..end - 1]);
        end = open - 1;
    }
    out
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

/// Tên mà `fn`, `const`, `static` (`static ref` của `lazy_static!`) ở `i` khai.
pub(super) fn item_name<'a>(toks: &'a [Token], i: usize, word: &str) -> Option<&'a str> {
    let name = match word {
        "fn" => next_word(toks, i + 1)?,
        "const" | "static" => {
            let at = i + 1 + usize::from(matches!(next_word(toks, i + 1), Some("mut" | "ref")));
            next_word(toks, at).filter(|_| is_punct(toks, at + 1, ':'))?
        }
        _ => return None,
    };
    (name != "_").then_some(name)
}

/// Vị trí của từ khoá đầu tiên trong `const unsafe extern "C" fn`.
pub(super) fn before_qualifiers(toks: &[Token], mut i: usize) -> usize {
    /// `const async unsafe extern "C"`.
    const MAX_QUALIFIERS: usize = 8;
    let first = i.saturating_sub(MAX_QUALIFIERS);
    while i > first
        && (matches!(next_word(toks, i - 1), Some("const" | "async" | "unsafe" | "safe" | "extern"))
            || matches!(toks[i - 1].tok, Tok::Str(_)) && i > 1 && next_word(toks, i - 2) == Some("extern"))
    {
        i -= 1;
    }
    i
}

/// Ai thấy được thứ khai ở `i` (`use`, `mod`), theo `pub` hay `pub(…)` đứng trước.
pub(super) fn seen(toks: &[Token], i: usize) -> Seen {
    if i >= 1 && next_word(toks, i - 1) == Some("pub") {
        return Seen::All;
    }
    let open = (2..=5).find(|&n| i > n && is_punct(toks, i - n, '(') && next_word(toks, i - n - 1) == Some("pub"));
    let Some(open) = open.filter(|_| is_punct(toks, i - 1, ')')).map(|n| i - n) else { return Seen::Here };
    match next_word(toks, open + 1) {
        Some("self") => Seen::Here,
        Some("super") => Seen::Parent,
        Some("in") => Seen::In(next_word(toks, open + 2).unwrap_or_default().to_string()),
        _ => Seen::Crate,
    }
}

/// Từ ở `i` có mở đầu một đường dẫn phụ thuộc không; nếu có thì gốc của nó đã
/// rõ chưa (`::a`, `crate::a`).
pub(super) fn path_start(toks: &[Token], squares: &Squares, i: usize, word: &str) -> Option<bool> {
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
    (crate_like && !PRIMITIVES.contains(&first) && !(TOOLS.contains(&first) && squares.in_attribute(i))).then_some(false)
}

/// `]` ở `at` đóng một thuộc tính `#[…]`, `#![…]`.
fn attribute_ends(toks: &[Token], at: usize) -> bool {
    const MAX_BACK: usize = 256;
    let mut depth = 0usize;
    for i in (at.saturating_sub(MAX_BACK)..=at).rev() {
        if is_punct(toks, i, ']') {
            depth += 1;
        } else if is_punct(toks, i, '[') {
            depth -= 1;
            if depth == 0 {
                return i > 0 && (is_punct(toks, i - 1, '#') || i > 1 && is_punct(toks, i - 1, '!') && is_punct(toks, i - 2, '#'));
            }
        }
    }
    false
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
    // Token này kết thúc một biểu thức, không phải `mut` trong `&mut &&T`.
    let ends_value = |i: usize| match &toks[i].tok {
        Tok::Word(w) => !matches!(w.as_str(), "mut" | "const" | "dyn" | "as" | "impl" | "return" | "break" | "yield" | "move" | "where" | "in" | "if" | "while" | "match" | "else" | "for" | "unsafe"),
        Tok::Punct(')' | '?') => true,
        Tok::Punct(c) if c.is_ascii_digit() => true,
        // `#[allow(x)] <T as Q>::f()`.
        Tok::Punct(']') => !attribute_ends(toks, i),
        Tok::Punct(_) => false,
        Tok::Quote(q) => q.len() > 1 && q.ends_with('\''),
        _ => true,
    };
    let joins = |i: usize| {
        is_punct(toks, i, '|') && is_punct(toks, i + 1, '|')
            || is_punct(toks, i, '&') && is_punct(toks, i + 1, '&') && i > 0 && ends_value(i - 1)
    };
    // `N < 16`, `$a < 10, …`: mỗi chữ số là một dấu. `T<1>` thì sau số là `>`.
    let number_after = |i: usize| {
        let digits = toks[i + 1..].iter().take_while(|t| matches!(t.tok, Tok::Punct(c) if c.is_ascii_digit())).count();
        digits > 0 && !is_punct(toks, i + 1 + digits, '>')
    };
    // `a < 10`: tên viết thường hay một giá trị đứng ngay trước, không phải `Vec<T>`, `$t<T>`.
    let compares = |i: usize| match i.checked_sub(1).map(|k| &toks[k].tok) {
        Some(Tok::Word(w)) => {
            let name = w.rsplit("::").next().unwrap_or(w);
            let quoted = w.starts_with('$') || i > 1 && (is_punct(toks, i - 2, '$') || is_punct(toks, i - 2, '#'));
            let capital = name.starts_with(char::is_uppercase);
            // `LIMIT < a`; `T<u8>` thì là kiểu.
            let constant = !name.contains(char::is_lowercase);
            let sure = !quoted && (!capital || constant && name.len() > 1);
            ends_value(i - 1) && (sure || (quoted || constant) && number_after(i))
        }
        Some(_) => ends_value(i - 1),
        None => false,
    };
    let mut level = 0usize;
    // Ruột của `[…]`, `{…}` thì bỏ qua.
    let mut inner = 0usize;
    let mut parens = 0usize;
    for i in (at.saturating_sub(MAX_BACK)..=at).rev() {
        match toks[i].tok {
            Tok::Punct(']' | '}') => inner += 1,
            Tok::Punct('[' | '{') if inner == 0 => return false,
            Tok::Punct(open @ ('[' | '{')) => {
                inner -= 1;
                // Một khối sau một giá trị là thân của câu: `if N < a { return } c > ::d::f()`; `Foo<{ N }>` thì khối đứng sau `<`, `,`.
                if inner == 0 && open == '{' && i > 0 && ends_value(i - 1) {
                    return false;
                }
            }
            _ if inner > 0 => {}
            // Hết câu mà không có `<`: `x > ::b::C` là phép so sánh.
            Tok::Punct(';') => return false,
            Tok::Punct(')') => parens += 1,
            // `x < y; f(a > ::b::C)`: `<` nằm ngoài ngoặc này.
            Tok::Punct('(') if parens == 0 => return false,
            Tok::Punct('(') => parens -= 1,
            // `a < b && c > ::d::E`: hai phép so.
            _ if parens == 0 && joins(i) => return false,
            Tok::Punct('>') if !arrow(i) => level += 1,
            Tok::Punct('<') => {
                level = level.saturating_sub(1);
                if level == 0 {
                    return !compares(i) && !(i > 0 && matches!(next_word(toks, i - 1), Some("impl" | "for")));
                }
            }
            _ => {}
        }
    }
    at > MAX_BACK
}

const MAX_SEGMENTS: usize = 64;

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
            out.push(Leaf { path: prefix.to_string(), name: None, line: tok.line, glob: true });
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
                out.push(Leaf { path, name: None, line, glob: true });
                return i + 4;
            }
            _ => {}
        }
    }
    if next_word(toks, i + 1) == Some("as") {
        let alias = next_word(toks, i + 2);
        out.push(Leaf { path, name: alias.filter(|a| *a != "_").map(str::to_string), line, glob: false });
        return i + 3;
    }
    let name = path.rsplit("::").next().filter(|n| !n.is_empty()).map(str::to_string);
    out.push(Leaf { path, name, line, glob: false });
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
