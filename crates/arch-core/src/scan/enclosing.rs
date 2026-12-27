//! Một dòng nằm trong hàm nào.
//!
//! `rg` cho biết dòng, `ctags` cho biết hàm; ghép hai thứ phải cài thêm công cụ
//! và đọc lại file. Dòng token của [`super::lexer`] đã bỏ chuỗi, chú thích, nên
//! theo dấu ngoặc trên đó là đủ để biết thân hàm mở và đóng ở đâu.
//!
//! Chỉ để người đọc báo cáo tìm chỗ nhanh hơn, không quyết định vi phạm nào.
//! Không chắc thì không nói: thà thiếu tên hơn là sai tên.

use super::lexer::{Tok, Token};
use super::{Lang, source_view};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// `total`, hay `Order::total`, `Order.total` khi nằm thẳng trong một kiểu.
    pub name: String,
    /// Dòng có tên hàm, và dòng đóng thân. Tính cả hai đầu.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Default)]
pub struct Functions(Vec<Function>);

impl Functions {
    pub fn of(path: &str, src: &str) -> Functions {
        let Some(lang) = Lang::for_path(path) else { return Functions::default() };
        let view = source_view(path, src);
        let toks = lang.tokens_of(path, &view);
        Functions(match lang {
            Lang::Python => python(&view, &toks),
            _ => braces(lang, &toks),
        })
    }

    /// Hàm trong cùng chứa dòng này.
    pub fn at(&self, line: usize) -> Option<&str> {
        self.0
            .iter()
            .filter(|f| f.start <= line && line <= f.end)
            .min_by_key(|f| (f.end - f.start, std::cmp::Reverse(f.start)))
            .map(|f| f.name.as_str())
    }

    pub fn all(&self) -> &[Function] {
        &self.0
    }
}

/// Tra hàm chứa một dòng của các file trong dự án, mỗi file đọc một lần.
pub struct Finder<'a> {
    root: &'a Path,
    files: RefCell<HashMap<String, Functions>>,
}

impl<'a> Finder<'a> {
    pub fn new(root: &'a Path) -> Self {
        Finder { root, files: RefCell::new(HashMap::new()) }
    }

    pub fn at(&self, file: &str, line: usize) -> Option<String> {
        let mut files = self.files.borrow_mut();
        if !files.contains_key(file) {
            let src = match Lang::for_path(file) {
                Some(_) => crate::base::read_config(&self.root.join(file)).unwrap_or_default(),
                None => String::new(),
            };
            files.insert(file.to_string(), Functions::of(file, crate::base::strip_bom(&src)));
        }
        files.get(file)?.at(line).map(str::to_string)
    }
}

/// Số token tối đa lùi lại từ một dấu `{` để tìm tên. Chữ ký thật ngắn hơn
/// nhiều; trần giữ cho mã đối kháng không làm chậm theo bậc hai.
const MAX_BACK: usize = 512;

/// Một cặp `{ }` đang mở.
enum Open {
    /// Thân hàm, `(tên, dòng bắt đầu)`.
    Function(String, usize),
    /// Thân của một kiểu: hàm nằm thẳng trong đó mang tên kiểu.
    Type(String),
    /// Không gian tên, `extern "C"`: với C/C++ thì hàm vẫn khai được bên trong.
    Namespace,
    /// `x{1}` trong danh sách khởi tạo của hàm dựng C++: câu chưa hết.
    Init,
    Other,
}

fn braces(lang: Lang, toks: &[Token]) -> Vec<Function> {
    let sep = if matches!(lang, Lang::Rust | Lang::C) { "::" } else { "." };
    let mut out = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    // Hàm hay kiểu đã thấy tên mà chưa tới `{`, và số `(`, `[` và số `{`
    // đang mở khi đó.
    let mut pending: Option<(Open, usize, usize)> = None;
    let mut parens = 0usize;
    // Token đầu của câu hiện tại, chỉ dùng cho C/C++.
    let mut stmt = 0;
    for (i, t) in toks.iter().enumerate() {
        match &t.tok {
            Tok::Punct('(' | '[') => parens += 1,
            Tok::Punct(')' | ']') => parens = parens.saturating_sub(1),
            Tok::Punct(';') => {
                if pending.as_ref().is_some_and(|(_, p, b)| *p >= parens && *b >= open.len()) {
                    pending = None;
                }
                stmt = i + 1;
            }
            Tok::Punct('{') => {
                // `interface{}` của Go, `: { a: T }` của TypeScript: một kiểu trong
                // chữ ký, không phải thân.
                let anonymous = match lang {
                    Lang::Go => matches!(word(toks, i.wrapping_sub(1)), Some("interface" | "struct")),
                    Lang::TypeScript => in_type(toks, i.wrapping_sub(1)),
                    _ => false,
                };
                let mut found = match pending.take() {
                    Some((o, p, b)) if p == parens && b == open.len() && !anonymous => o,
                    kept => {
                        pending = kept;
                        match lang {
                            Lang::Java | Lang::TypeScript => {
                                before_brace(lang, toks, i, matches!(open.last(), Some(Open::Type(_))))
                            }
                            Lang::C if open.iter().all(|o| matches!(o, Open::Type(_) | Open::Namespace)) => {
                                let from = stmt.max(i.saturating_sub(MAX_BACK));
                                c_statement(&toks[from..i])
                            }
                            _ => Open::Other,
                        }
                    }
                };
                if let (Open::Function(name, _), Some(Open::Type(ty))) = (&mut found, open.last())
                    && !name.contains(sep)
                {
                    *name = format!("{ty}{sep}{name}");
                }
                if !matches!(found, Open::Init) {
                    stmt = i + 1;
                }
                open.push(found);
            }
            Tok::Punct('}') => {
                let closed = open.pop();
                if pending.as_ref().is_some_and(|(_, _, b)| *b > open.len()) {
                    pending = None;
                }
                if !matches!(closed, Some(Open::Init)) {
                    stmt = i + 1;
                }
                if let Some(Open::Function(name, start)) = closed {
                    out.push(Function { name, start, end: t.line });
                }
            }
            Tok::Word(w) => {
                // `function f(a: T): U` không thân, không `;`: câu mới bắt đầu.
                if lang == Lang::TypeScript
                    && matches!(pending, Some((Open::Function(..), p, b)) if p == parens && b == open.len())
                    && starts_statement(w)
                    && !is(toks, i.wrapping_sub(1), '<')
                    && !is(toks, i.wrapping_sub(1), ',')
                {
                    pending = None;
                }
                if let Some(o) = declaration(lang, toks, i, w, pending.is_some()) {
                    pending = Some((o, parens, open.len()));
                }
            }
            _ => {}
        }
    }
    out
}

fn starts_statement(w: &str) -> bool {
    matches!(
        w,
        "if" | "for" | "while" | "switch" | "do" | "try" | "throw" | "return" | "const" | "let" | "var" | "export" | "class"
    )
}

/// Từ khoá ở `i` có mở một hàm hay một kiểu mà thân sẽ tới sau không.
fn declaration(lang: Lang, toks: &[Token], i: usize, w: &str, waiting: bool) -> Option<Open> {
    let line = toks[i].line;
    let next = word(toks, i + 1);
    match (lang, w) {
        (Lang::Rust, "fn") => Some(Open::Function(next?.to_string(), line)),
        // `x: impl Tr`, `-> impl Tr` nằm trong chữ ký của một hàm đang chờ thân.
        (Lang::Rust, "impl") if !waiting => Some(Open::Type(impl_type(toks, i + 1)?)),
        (Lang::Rust, "trait") if !waiting => Some(Open::Type(next?.to_string())),
        (Lang::Go, "func") => {
            let (receiver, at) = if is(toks, i + 1, '(') {
                let close = matching(toks, i + 1)?;
                // `(r *Repo[T])`: tên kiểu là từ cuối trước `[`.
                let stop = (i + 2..close).find(|&k| is(toks, k, '[')).unwrap_or(close);
                ((i + 2..stop).rev().find_map(|k| word(toks, k)), close + 1)
            } else {
                (None, i + 1)
            };
            let name = word(toks, at)?;
            // `func(x int) string {`: sau ngoặc là kiểu trả về, không phải tên.
            if !is(toks, at + 1, '(') && !is(toks, at + 1, '[') {
                return None;
            }
            Some(Open::Function(receiver.map_or(name.to_string(), |r| format!("{r}.{name}")), line))
        }
        (Lang::Java, "class" | "interface" | "enum" | "record") | (Lang::TypeScript, "class") => {
            // `X.class`, `{ class: … }`, `class extends Base {`.
            let name = next.filter(|n| !matches!(*n, "extends" | "implements"))?;
            Some(Open::Type(name.to_string()))
        }
        (Lang::TypeScript, "function") if word(toks, i.wrapping_sub(1)) != Some("declare") => {
            let at = if is(toks, i + 1, '*') { i + 2 } else { i + 1 };
            Some(Open::Function(word(toks, at)?.to_string(), line))
        }
        _ => None,
    }
}

/// Kiểu mà `impl<T> Tr<T> for a::Kiểu<T>` cài đặt.
fn impl_type(toks: &[Token], from: usize) -> Option<String> {
    let mut angle = 0usize;
    let mut name = None;
    let mut tr = None;
    for i in from..toks.len().min(from + MAX_BACK) {
        match &toks[i].tok {
            Tok::Punct('<') => angle += 1,
            // Không tính `->` trong `Fn() -> T`.
            Tok::Punct('>') if !is(toks, i - 1, '-') => angle = angle.saturating_sub(1),
            Tok::Punct('{' | ';') => break,
            // `for (A, B)`, `for [T]`: kiểu không có tên, gọi theo trait.
            Tok::Punct('(' | '[') if angle == 0 && name.is_none() => break,
            Tok::Word(w) if angle == 0 => match w.as_str() {
                "fn" => break,
                "for" => tr = name.take(),
                "where" => break,
                "dyn" | "mut" | "const" | "unsafe" => {}
                _ if name.is_none() => name = w.rsplit("::").next(),
                _ => {}
            },
            _ => {}
        }
    }
    name.or(tr).map(str::to_string)
}

/// Java, JS/TS: hàm không có từ khoá riêng, nên nhìn lùi từ `{`.
///
/// `member`: nằm thẳng trong thân một kiểu.
fn before_brace(lang: Lang, toks: &[Token], brace: usize, member: bool) -> Open {
    // JS không dấu `;`: `setup(x)` rồi một khối `{` đứng riêng ở dòng sau.
    if lang == Lang::TypeScript
        && !member
        && brace > 0
        && is(toks, brace - 1, ')')
        && toks[brace - 1].line != toks[brace].line
        && !opening(toks, brace - 1, brace.saturating_sub(MAX_BACK))
            .is_some_and(|p| (p.saturating_sub(2)..p).any(|k| word(toks, k) == Some("function")))
    {
        return Open::Other;
    }
    named_before(lang, toks, brace).map_or(Open::Other, |(n, l)| Open::Function(n, l))
}

fn named_before(lang: Lang, toks: &[Token], brace: usize) -> Option<(String, usize)> {
    let floor = brace.saturating_sub(MAX_BACK);
    let prev = brace.checked_sub(1)?;
    if lang == Lang::TypeScript && is(toks, prev, '>') && prev > 0 && is(toks, prev - 1, '=') {
        return arrow_name(toks, prev - 1, floor);
    }
    let close = if is(toks, prev, ')') {
        prev
    } else {
        // `throws A, B` của Java; `: Promise<T>` của TypeScript.
        let mut at = prev;
        loop {
            match &toks[at].tok {
                Tok::Punct(')') => break at,
                Tok::Punct('}') => at = opening(toks, at, floor)?.checked_sub(1).filter(|a| *a >= floor)?,
                Tok::Punct(';' | '{' | '=') => return None,
                _ => at = at.checked_sub(1).filter(|a| *a >= floor)?,
            }
        }
    };
    let after = &toks[close + 1..brace];
    let fits = after.is_empty()
        || match lang {
            Lang::Java => after[0].tok == Tok::Word("throws".into()),
            _ => after[0].tok == Tok::Punct(':') && !in_type(toks, prev),
        };
    if !fits {
        return None;
    }
    let at = opening(toks, close, floor)?.checked_sub(1)?;
    // `name<T>(…)`.
    let at = if lang == Lang::TypeScript && is(toks, at, '>') { before_angle(toks, at, floor)? } else { at };
    let name = word(toks, at)?;
    // `f = function () {`, `f: async function () {`.
    if lang == Lang::TypeScript && name == "function" {
        return arrow_name(toks, at, floor);
    }
    if matches!(name, "if" | "for" | "while" | "switch" | "catch" | "synchronized" | "try" | "with" | "super" | "this" | "return" | "await")
        || name.contains('.')
        || matches!(word(toks, at.wrapping_sub(1)), Some("new" | "function" | "await"))
        || is(toks, at.wrapping_sub(1), '.')
    {
        return None;
    }
    Some((name.to_string(), toks[at].line))
}

/// Token ở `at` đứng ngay trước một kiểu, nên `{` sau nó mở một kiểu.
fn in_type(toks: &[Token], at: usize) -> bool {
    matches!(toks.get(at).map(|t| &t.tok), Some(Tok::Punct(':' | '<' | '|' | '&' | ',' | '=')))
        || word(toks, at) == Some("extends")
}

/// `const f = async (a: T): U => {`, `f: x => {`, `f = <T>(a) => {`. `arrow` là
/// dấu `=` của `=>`.
fn arrow_name(toks: &[Token], arrow: usize, floor: usize) -> Option<(String, usize)> {
    // Lùi tới dấu gán ở cùng mức ngoặc; gặp `(`, `,`, `{` trước thì là đối số
    // của một lời gọi, không có tên.
    let mut at = arrow;
    let mut assign = None;
    while let Some(p) = at.checked_sub(1).filter(|p| *p >= floor) {
        at = p;
        match &toks[at].tok {
            Tok::Punct(')' | ']') => at = opening(toks, at, floor)?,
            Tok::Punct('=') if !is(toks, at + 1, '>') => {
                assign = Some(at);
                break;
            }
            Tok::Punct('(' | '[' | ',' | '{' | '}' | ';') => break,
            _ => {}
        }
    }
    let end = match assign {
        Some(eq) => eq,
        // `{ f: (a) => {`: tên ngay sau `{` hay `,`.
        None => {
            let name = at + 1;
            return (matches!(toks[at].tok, Tok::Punct('{' | ',')) && is(toks, name + 1, ':'))
                .then(|| word(toks, name).map(|w| (w.to_string(), toks[name].line)))
                .flatten();
        }
    };
    // Từ đầu tiên của phần được gán: `const f: T`, `this.f`, `static f`.
    let mut at = end;
    while let Some(p) = at.checked_sub(1).filter(|p| *p >= floor) {
        // `const f: (a: T) => void = …`: kiểu của biến cũng có ngoặc.
        if is(toks, p, ')') {
            at = opening(toks, p, floor)?;
            continue;
        }
        if matches!(toks[p].tok, Tok::Punct(';' | '{' | '}' | '(' | ',')) || toks[p].line != toks[end].line {
            break;
        }
        at = p;
    }
    let colon = (at..end).find(|&k| is(toks, k, ':')).unwrap_or(end);
    let name = colon.checked_sub(1)?;
    word(toks, name).map(|w| (w.to_string(), toks[name].line))
}

/// C/C++: câu đứng trước `{` ở ngoài mọi hàm.
fn c_statement(stmt: &[Token]) -> Open {
    let mut i = 0;
    let mut name: Option<(String, usize)> = None;
    let mut ty = None;
    while i < stmt.len() {
        match &stmt[i].tok {
            Tok::Punct('=') if !operator_before(stmt, i) => return Open::Other,
            Tok::Str(_) if name.is_none() && i > 0 && word(stmt, i - 1) == Some("extern") => return Open::Namespace,
            Tok::Word(w) if name.is_none() => match w.as_str() {
                "namespace" => return Open::Namespace,
                // `template <class T>`: không phải khai báo.
                "class" | "struct" | "union" if !is(stmt, i.wrapping_sub(1), '<') && !is(stmt, i.wrapping_sub(1), ',') => {
                    ty = Some(i + 1);
                }
                _ => {}
            },
            // Danh sách khởi tạo của hàm dựng: `A::A() : x(1), y(2) {`.
            Tok::Punct(':') if name.is_some() && !is(stmt, i + 1, ':') && !is(stmt, i.wrapping_sub(1), ':') => {
                if matches!(stmt.last().map(|t| &t.tok), Some(Tok::Word(_) | Tok::Punct('>'))) {
                    return Open::Init;
                }
                break;
            }
            Tok::Punct('(') => {
                let close = matching(stmt, i);
                let before = i.checked_sub(1).and_then(|p| c_name(stmt, p));
                if let Some((n, _)) = &before
                    && !matches!(
                        n.as_str(),
                        "__attribute__" | "__declspec" | "alignas" | "decltype" | "noexcept" | "throw" | "requires" | "explicit"
                    )
                {
                    name = before;
                }
                match close {
                    Some(c) => i = c,
                    None => return Open::Other,
                }
            }
            _ => {}
        }
        i += 1;
    }
    match (name, ty) {
        (Some((n, line)), _) => Open::Function(n, line),
        (None, Some(at)) => {
            // `class EXPORT Tên final : public Cha`: từ cuối trước `:`.
            let end = (at..stmt.len()).find(|&k| is(stmt, k, ':') || is(stmt, k, '<')).unwrap_or(stmt.len());
            (at..end)
                .rev()
                .find_map(|k| word(stmt, k).filter(|w| *w != "final"))
                .map_or(Open::Namespace, |w| Open::Type(w.to_string()))
        }
        _ => Open::Other,
    }
}

fn operator_before(stmt: &[Token], i: usize) -> bool {
    (i.saturating_sub(2)..i).any(|k| word(stmt, k) == Some("operator"))
}

/// Tên kết thúc ở `at`, kèm phần `A::B::` đứng trước, `~`, và `operator+`.
fn c_name(stmt: &[Token], at: usize) -> Option<(String, usize)> {
    let mut first = at;
    let mut name = if let Some(op) = (at.saturating_sub(2)..at).find(|&k| word(stmt, k) == Some("operator")) {
        first = op;
        let mut n = "operator".to_string();
        for t in &stmt[op + 1..=at] {
            match &t.tok {
                Tok::Punct(c) => n.push(*c),
                Tok::Word(w) => {
                    n.push(' ');
                    n.push_str(w);
                }
                _ => return None,
            }
        }
        n
    } else {
        word(stmt, at)?.to_string()
    };
    if first > 0 && is(stmt, first - 1, '~') {
        name.insert(0, '~');
        first -= 1;
    }
    while first >= 3
        && is(stmt, first - 1, ':')
        && is(stmt, first - 2, ':')
        && let Some(owner) = word(stmt, first - 3)
    {
        name = format!("{owner}::{name}");
        first -= 3;
    }
    Some((name, stmt[at].line))
}

/// Python: thân hàm là phần thụt vào sâu hơn `def`.
fn python(src: &str, toks: &[Token]) -> Vec<Function> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    // `(cột, tên, dòng đầu, là hàm)`.
    let mut open: Vec<(usize, String, usize, bool)> = Vec::new();
    let mut depth = 0usize;
    let mut last = 0;
    // Dòng mã cuối cùng trước dòng `at`. Không lấy dòng của token cuối: chuỗi
    // ba nháy là một token ở dòng đầu của nó.
    let mut code = vec![0; lines.len() + 1];
    for (i, t) in lines.iter().enumerate() {
        let t = t.trim_start();
        code[i + 1] = if t.is_empty() || t.starts_with('#') { code[i] } else { i + 1 };
    }
    let end = |at: usize, start: usize| code[at.saturating_sub(1).min(lines.len())].max(start);
    for (i, t) in toks.iter().enumerate() {
        if t.line != last && depth == 0 {
            let text = lines.get(t.line - 1).copied().unwrap_or_default();
            let body = text.trim_start();
            // Token đầu dòng thật sự mở đầu dòng đó: sau một chuỗi ba nháy, dòng
            // có thể mở đầu bằng phần cuối của chuỗi.
            let leads = match &t.tok {
                Tok::Word(w) => body.starts_with(w.split('.').next().unwrap_or_default()),
                Tok::Punct(c) => body.starts_with(*c),
                _ => true,
            };
            if leads {
                let indent = text.len() - body.len();
                while let Some((_, name, start, function)) = open.pop_if(|o| o.0 >= indent) {
                    if function {
                        out.push(Function { end: end(t.line, start), name, start });
                    }
                }
                let at = if word(toks, i) == Some("async") { i + 1 } else { i };
                if let (Some(kind @ ("def" | "class")), Some(name)) = (word(toks, at), word(toks, at + 1)) {
                    let function = kind == "def";
                    let name = match open.last() {
                        Some((_, ty, _, false)) if function => format!("{ty}.{name}"),
                        _ => name.to_string(),
                    };
                    open.push((indent, name, t.line, function));
                }
            }
        }
        match t.tok {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        last = t.line;
    }
    for (_, name, start, function) in open {
        if function {
            out.push(Function { end: end(usize::MAX, start), name, start });
        }
    }
    out
}

fn word(toks: &[Token], at: usize) -> Option<&str> {
    match toks.get(at).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    }
}

fn is(toks: &[Token], at: usize, c: char) -> bool {
    toks.get(at).is_some_and(|t| t.tok == Tok::Punct(c))
}

/// Dấu đóng khớp với dấu mở ở `at`.
fn matching(toks: &[Token], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate().skip(at).take(MAX_BACK) {
        match t.tok {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Dấu mở khớp với dấu đóng ở `at`, không lùi quá `floor`.
fn opening(toks: &[Token], at: usize, floor: usize) -> Option<usize> {
    let mut depth = 0usize;
    for i in (floor..=at).rev() {
        match toks[i].tok {
            Tok::Punct(')' | ']' | '}') => depth += 1,
            Tok::Punct('(' | '[' | '{') => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Token ngay trước `<` khớp với `>` ở `at`.
fn before_angle(toks: &[Token], at: usize, floor: usize) -> Option<usize> {
    let mut depth = 0usize;
    for i in (floor..=at).rev() {
        if is(toks, i, '>') && !(i > 0 && is(toks, i - 1, '=')) {
            depth += 1;
        } else if is(toks, i, '<') {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return i.checked_sub(1);
            }
        }
    }
    None
}
