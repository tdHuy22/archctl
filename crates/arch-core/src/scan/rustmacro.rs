//! Khai triển `macro_rules!`, vừa đủ để biết một lời gọi ở tầng module sinh ra
//! những module và `use` nào.
//!
//! `gen! { redis }` có thể là `mod redis { … }`, và khi đó `redis::get()` không
//! phải crate `redis`; cũng có thể chỉ là một cái tên. Chỉ định nghĩa của `gen!`
//! nói được, nên đọc định nghĩa thay vì đoán theo hình dạng lời gọi.
//!
//! Không khớp được, hay hết số bước, thì trả `None`: người gọi coi là không
//! biết.

use super::lexer::{Tok, Token};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Số bước cho mọi lời gọi macro trong một file có `toks` token. Mỗi token đọc hay sinh ra
/// là một bước. Tính theo cỡ file để kết quả không tùy file nào được đọc trước, mà nghìn
/// file nhỏ cố tình cũng không kéo dài việc quét.
///
/// Đo trên 87 crate: so với cỡ file thì tốn nhất là 1,5 triệu bước cho 3 KB (`libc`). Chỉ
/// `portable-atomic/src/lib.rs` chạm trần, và thêm bước cũng không ra thêm phụ thuộc nào.
pub fn file_fuel(toks: usize) -> usize {
    const MOST: usize = 3_000_000;
    (20_000 + toks.saturating_mul(2_500)).min(MOST)
}

/// Cho cả repo; `libc` dùng 22 triệu. Hết thì mọi chữ trong lời gọi macro còn lại được báo
/// là không chắc.
pub const REPO_FUEL: usize = 200_000_000;
/// Số bước tối thiểu của một lời gọi, kể cả phần đọc lại kết quả.
const CALL_COST: usize = 16;
/// Ngoặc lồng sâu hơn thế này thì không đọc.
const MAX_DEPTH: usize = 48;
/// `..=`.
const MAX_SEPARATOR: usize = 3;

/// Các nhánh của một `macro_rules!`: `(mẫu) => { thân }`.
#[derive(Debug, Clone, Default)]
pub struct MacroDef {
    rules: Vec<(Vec<Node>, Vec<Node>)>,
    /// Có thể ghép một tham số thành đầu một đường dẫn, hay một `use`.
    pub glues: bool,
    /// Thân viết `super::…` hay `self::…`: tính từ chỗ gọi, không phải từ chỗ khai.
    pub relative: bool,
    /// Đường dẫn viết ngay trước một tham số: `$crate::api` của `$crate::api::$n::f()`.
    pub prefixes: Vec<String>,
    /// Của từng luật: tham số được thân dùng làm tên biến (`let $n = …`); `true`: thân còn đọc
    /// tên đó trước khi đặt, như `let $n = $n()`.
    binds: Vec<Vec<(String, bool)>>,
}

#[derive(Debug, Clone)]
enum Node {
    Token(Token),
    /// `$n:ident` trong mẫu; trong thân thì loại để trống.
    Var(String, String),
    Group(char, Vec<Node>),
    Repeat(Repeat),
}

/// `$( … ),*`.
#[derive(Debug, Clone)]
struct Repeat {
    inner: Vec<Node>,
    /// Có thể là vài token: `$( … )::*`.
    separator: Vec<Tok>,
    op: char,
    /// Mọi biến trong `inner`, mỗi biến một lần.
    variables: Vec<String>,
}

/// Dùng chung chứ không chép: một biến có thể xuất hiện hàng nghìn lần.
#[derive(Debug, Clone)]
enum Bound<'a> {
    One(&'a [Token]),
    Many(Rc<Vec<Bound<'a>>>),
}

type Bindings<'a> = HashMap<&'a str, Bound<'a>>;

/// Đọc thân của `macro_rules! tên { … }`. Không đọc được thì định nghĩa không có
/// nhánh nào, và mọi lời gọi đều không khớp.
pub fn read(body: &[Token]) -> MacroDef {
    definition(&split_paths(body)).unwrap_or_default()
}

/// `crate::m::$n` là một từ của lexer, nhưng macro khớp và thay từng đoạn. Lúc đọc
/// lại phần khai triển, bộ quét tự ghép chúng thành một đường dẫn.
fn split_paths(toks: &[Token]) -> Vec<Token> {
    let mut out = Vec::with_capacity(toks.len());
    for t in toks {
        match &t.tok {
            Tok::Word(w) if w.contains("::") => {
                for (k, part) in w.split("::").enumerate() {
                    if k > 0 {
                        out.extend([Tok::Punct(':'), Tok::Punct(':')].map(|tok| Token { tok, line: t.line }));
                    }
                    if !part.is_empty() {
                        out.push(Token { tok: Tok::Word(part.to_string()), line: t.line });
                    }
                }
            }
            _ => out.push(t.clone()),
        }
    }
    out
}

fn definition(toks: &[Token]) -> Option<MacroDef> {
    let mut rules = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let matcher = group_end(toks, i)?;
        if !matches!((&toks.get(matcher)?.tok, &toks.get(matcher + 1)?.tok), (Tok::Punct('='), Tok::Punct('>'))) {
            return None;
        }
        let body = group_end(toks, matcher + 2)?;
        rules.push((
            parse(&toks[i + 1..matcher - 1], true, 0)?,
            parse(&toks[matcher + 3..body - 1], false, 0)?,
        ));
        i = body + usize::from(toks.get(body).is_some_and(|t| t.tok == Tok::Punct(';')));
    }
    let glues = rules.iter().any(|(matcher, body)| glues(body, &opaque(matcher)));
    let relative = rules.iter().any(|(_, body)| relative(body));
    let mut prefixes = Vec::new();
    rules.iter().for_each(|(_, body)| self::prefixes(body, &mut prefixes));
    let binds = rules.iter().map(|(_, body)| binds(body)).collect();
    Some(MacroDef { rules, glues, relative, prefixes, binds })
}

fn closing(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

/// Ngay sau dấu đóng của ngoặc mở ở `open`.
pub fn group_end(toks: &[Token], open: usize) -> Option<usize> {
    if !matches!(toks.get(open)?.tok, Tok::Punct('(' | '[' | '{')) {
        return None;
    }
    let mut level = 0usize;
    for (i, t) in toks.iter().enumerate().skip(open) {
        match t.tok {
            Tok::Punct('(' | '[' | '{') => level += 1,
            Tok::Punct(')' | ']' | '}') => {
                level -= 1;
                if level == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse(toks: &[Token], matcher: bool, depth: usize) -> Option<Vec<Node>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(t) = toks.get(i) {
        match &t.tok {
            Tok::Word(w) if w == "$" && matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Punct('('))) => {
                let end = group_end(toks, i + 1)?;
                let inner = parse(&toks[i + 2..end - 1], matcher, depth + 1)?;
                let op = |at: usize| match toks.get(at).map(|t| &t.tok) {
                    Some(Tok::Punct(c @ ('*' | '+' | '?'))) => Some(*c),
                    _ => None,
                };
                let at = (end..=end + MAX_SEPARATOR).find(|at| op(*at).is_some())?;
                let separator = toks[end..at].iter().map(|t| t.tok.clone()).collect();
                let mut seen = HashSet::new();
                let variables =
                    variables(&inner).into_iter().filter(|v| seen.insert(*v)).map(str::to_string).collect();
                out.push(Node::Repeat(Repeat { inner, separator, op: op(at)?, variables }));
                i = at + 1;
            }
            Tok::Word(w) if matcher && w.starts_with('$') && w != "$crate" => {
                let (Tok::Punct(':'), Tok::Word(kind)) = (&toks.get(i + 1)?.tok, &toks.get(i + 2)?.tok) else {
                    return None;
                };
                out.push(Node::Var(w.clone(), kind.clone()));
                i += 3;
            }
            Tok::Word(w) if w.len() > 1 && w.starts_with('$') && w != "$crate" => {
                out.push(Node::Var(w.clone(), String::new()));
                i += 1;
            }
            Tok::Punct(open @ ('(' | '[' | '{')) => {
                let end = group_end(toks, i)?;
                out.push(Node::Group(*open, parse(&toks[i + 1..end - 1], matcher, depth + 1)?));
                i = end;
            }
            _ => {
                out.push(Node::Token(t.clone()));
                i += 1;
            }
        }
    }
    Some(out)
}

/// Macro không ghép tham số thành đường dẫn phụ thuộc: `println!("{}", redis)`.
pub fn is_plain(name: &str) -> bool {
    const PLAIN: &[&str] = &[
        "assert", "assert_eq", "assert_ne", "cfg", "column", "compile_error", "concat", "dbg", "debug_assert",
        "debug_assert_eq", "debug_assert_ne", "env", "eprint", "eprintln", "file", "format", "format_args", "include",
        "include_bytes", "include_str", "line", "macro_rules", "matches", "module_path", "option_env", "panic", "print",
        "println", "stringify", "todo", "unimplemented", "unreachable", "vec", "write", "writeln",
    ];
    PLAIN.contains(&name)
}

fn is_punct(node: Option<&Node>, c: char) -> bool {
    matches!(node, Some(Node::Token(t)) if t.tok == Tok::Punct(c))
}

/// Có chỗ nào viết `$x::…`, hay đưa `$x` cho một macro khác không. `opaque`: các biến mà
/// rustc coi là một khối kín, không ghép được với `::` cũng không so được với chữ nào.
fn glues(nodes: &[Node], opaque: &HashSet<&str>) -> bool {
    let open = |name: &str| !opaque.contains(name);
    nodes.iter().enumerate().any(|(i, node)| match node {
        Node::Token(_) => false,
        Node::Var(name, _) => {
            // `$crate::$n()`: `$n` là tên ở gốc crate, do nơi gọi chọn.
            let base = |k: usize| matches!(nodes.get(k), Some(Node::Token(Token { tok: Tok::Word(w), .. })) if matches!(w.as_str(), "$crate" | "crate" | "self" | "super"));
            let bare = |k: usize| k < 1 || !is_punct(nodes.get(k - 1), ':');
            let after = i >= 3 && is_punct(nodes.get(i - 1), ':') && is_punct(nodes.get(i - 2), ':') && base(i - 3) && bare(i - 3);
            open(name) && (after || is_punct(nodes.get(i + 1), ':') && is_punct(nodes.get(i + 2), ':'))
        }
        Node::Group(_, inner) => {
            let called = i >= 2 && is_punct(nodes.get(i - 1), '!');
            let named = matches!(nodes.get(i.wrapping_sub(2)), Some(Node::Token(Token { tok: Tok::Word(w), .. })) if !is_plain(w));
            called && named && variables(inner).into_iter().any(open) || glues(inner, opaque)
        }
        Node::Repeat(r) => {
            let any = r.variables.iter().any(|v| open(v));
            any && (r.separator.contains(&Tok::Punct(':')) || is_punct(nodes.get(i + 1), ':')) || glues(&r.inner, opaque)
        }
    })
}

/// Xem [`MacroDef::binds`]. `let` trong một khối của thân thì chỗ gọi không thấy biến đó.
fn binds(body: &[Node]) -> Vec<(String, bool)> {
    fn lets<'a>(nodes: &'a [Node], read: &mut HashSet<&'a str>, out: &mut Vec<(String, bool)>) {
        let word = |i: usize, w: &str| matches!(nodes.get(i), Some(Node::Token(t)) if t.tok == Tok::Word(w.into()));
        for (i, node) in nodes.iter().enumerate() {
            match node {
                Node::Var(name, _) if i >= 1 && (word(i - 1, "let") || i >= 2 && word(i - 1, "mut") && word(i - 2, "let")) => {
                    let end = nodes[i..].iter().position(|n| is_punct(Some(n), ';')).map_or(nodes.len(), |n| i + n);
                    let again = read.contains(name.as_str()) || variables(&nodes[i + 1..end]).contains(&name.as_str());
                    out.push((name.clone(), again));
                }
                Node::Repeat(r) => lets(&r.inner, read, out),
                _ => read.extend(variables(std::slice::from_ref(node))),
            }
        }
    }
    let mut out = Vec::new();
    lets(body, &mut HashSet::new(), &mut out);
    out
}

fn relative(nodes: &[Node]) -> bool {
    nodes.iter().enumerate().any(|(i, node)| match node {
        Node::Token(Token { tok: Tok::Word(w), .. }) => {
            let (first, joined) = w.split_once("::").map_or((w.as_str(), false), |(first, _)| (first, true));
            matches!(first, "super" | "self") && (joined || is_punct(nodes.get(i + 1), ':') && is_punct(nodes.get(i + 2), ':'))
        }
        Node::Group(_, inner) => relative(inner),
        Node::Repeat(r) => relative(&r.inner),
        _ => false,
    })
}

fn prefixes(nodes: &[Node], out: &mut Vec<String>) {
    let word = |i: usize| match nodes.get(i) {
        Some(Node::Token(Token { tok: Tok::Word(w), .. })) => Some(w.as_str()),
        _ => None,
    };
    for (i, node) in nodes.iter().enumerate() {
        match node {
            Node::Var(..) => {
                let mut at = i;
                let mut parts = Vec::new();
                while at >= 3 && is_punct(nodes.get(at - 1), ':') && is_punct(nodes.get(at - 2), ':') {
                    let Some(w) = word(at - 3) else { break };
                    parts.push(w);
                    at -= 3;
                }
                parts.reverse();
                let path = parts.join("::");
                if !path.is_empty() && !out.contains(&path) {
                    out.push(path);
                }
            }
            Node::Group(_, inner) => prefixes(inner, out),
            Node::Repeat(r) => prefixes(&r.inner, out),
            Node::Token(_) => {}
        }
    }
}

/// Các biến `$x:expr`, `$x:ty`… của một mẫu.
fn opaque(nodes: &[Node]) -> HashSet<&str> {
    let mut out = HashSet::new();
    let mut todo = vec![nodes];
    while let Some(nodes) = todo.pop() {
        for node in nodes {
            match node {
                Node::Var(name, kind) if !matches!(kind.as_str(), "ident" | "tt") => drop(out.insert(name.as_str())),
                Node::Group(_, inner) => todo.push(inner),
                Node::Repeat(r) => todo.push(&r.inner),
                _ => {}
            }
        }
    }
    out
}

impl MacroDef {
    pub fn sets_variables(&self) -> bool {
        self.binds.iter().any(|b| !b.is_empty())
    }

    /// Token nào của `args` là tên biến mà lời gọi đặt ra ở chỗ gọi, xem [`MacroDef::binds`].
    pub fn variables_set(&self, args: &[Token], fuel: &mut usize) -> Option<Vec<(usize, bool)>> {
        fn collect<'a>(bound: &Bound<'a>, name: &str, out: &mut Vec<&'a [Token]>) {
            match bound {
                Bound::One(toks) => out.push(toks),
                Bound::Many(rounds) => rounds.iter().for_each(|b| collect(b, name, out)),
            }
        }
        spend(fuel, CALL_COST + args.len())?;
        let mut origin = Vec::new();
        let mut toks = Vec::new();
        for (i, t) in args.iter().enumerate() {
            toks.extend(split_paths(std::slice::from_ref(t)));
            origin.resize(toks.len(), i);
        }
        for ((matcher, _), binds) in self.rules.iter().zip(&self.binds) {
            let mut bound = Bindings::new();
            if matches(matcher, &toks, &mut bound, fuel) != Some(toks.len()) {
                continue;
            }
            let mut out = Vec::new();
            for (name, again) in binds {
                let mut found = Vec::new();
                if let Some(b) = bound.get(name.as_str()) {
                    collect(b, name, &mut found);
                }
                for part in found.into_iter().filter(|p| p.len() == 1) {
                    let at = (part.as_ptr() as usize - toks.as_ptr() as usize) / size_of::<Token>();
                    out.push((origin[at], *again));
                }
            }
            return Some(out);
        }
        None
    }

    /// Token mà `tên! { args }` sinh ra.
    ///
    /// `own`: tên của crate khai macro, thay cho `$crate`. Token lấy từ `args` giữ dòng
    /// của nó; token của thân macro có dòng 0, vì chúng nằm ở chỗ khai.
    pub fn expand(&self, args: &[Token], own: &str, fuel: &mut usize) -> Option<Vec<Token>> {
        spend(fuel, CALL_COST + args.len())?;
        let args = &split_paths(args)[..];
        spend(fuel, args.len())?;
        for (matcher, body) in &self.rules {
            spend(fuel, 1)?;
            let mut bound = Bindings::new();
            if matches(matcher, args, &mut bound, fuel) == Some(args.len()) {
                let mut out = Vec::new();
                transcribe(body, &bound, own, &mut out, fuel)?;
                return Some(out);
            }
        }
        None
    }
}

/// Hết thì giữ ở 0: lần gọi sau cũng dừng ngay.
fn spend(fuel: &mut usize, n: usize) -> Option<()> {
    let left = fuel.checked_sub(n);
    *fuel = left.unwrap_or(0);
    left.map(|_| ())
}

/// Phần giá thêm khi chép một token dài: một chuỗi 100 KB chép hàng nghìn lần.
fn weight(t: &Token) -> usize {
    match &t.tok {
        Tok::Word(s) | Tok::Str(s) | Tok::Quote(s) => s.len() / 64,
        _ => 0,
    }
}

/// Khớp `nodes` vào đầu `args`; trả số token đã dùng.
fn matches<'a>(nodes: &'a [Node], args: &'a [Token], bound: &mut Bindings<'a>, fuel: &mut usize) -> Option<usize> {
    let mut at = 0;
    for (k, node) in nodes.iter().enumerate() {
        spend(fuel, 1)?;
        match node {
            Node::Token(t) => {
                if args.get(at)?.tok != t.tok {
                    return None;
                }
                at += 1;
            }
            Node::Group(open, inner) => {
                if args.get(at)?.tok != Tok::Punct(*open) {
                    return None;
                }
                let end = after(args, at, fuel)?;
                if end == at + 1 {
                    return None;
                }
                if matches(inner, &args[at + 1..end - 1], bound, fuel)? != end - at - 2 {
                    return None;
                }
                at = end;
            }
            Node::Var(name, kind) => {
                let len = fragment(kind, &args[at..], &followers(&nodes[k + 1..]), fuel).filter(|n| *n <= args.len() - at)?;
                spend(fuel, len)?;
                bound.insert(name, Bound::One(&args[at..at + len]));
                at += len;
            }
            Node::Repeat(Repeat { inner, separator, op, variables }) => {
                let mut rounds: Vec<Bindings> = Vec::new();
                loop {
                    let mut start = at;
                    if !rounds.is_empty() {
                        start += separator.len();
                        let found = args.get(at..start).is_some_and(|a| a.iter().map(|t| &t.tok).eq(separator));
                        if !found {
                            break;
                        }
                    }
                    let mut round = Bindings::new();
                    match matches(inner, &args[start..], &mut round, fuel) {
                        Some(n) if start + n > at => at = start + n,
                        _ => break,
                    }
                    rounds.push(round);
                    if *op == '?' {
                        break;
                    }
                }
                // `$(#[$m:meta])+` nhận cả `/// …`, mà lexer đã bỏ chú thích.
                let docs = matches!(&inner[..], [Node::Token(t), Node::Group('[', _), ..] if t.tok == Tok::Punct('#'));
                if *op == '+' && rounds.is_empty() && !docs {
                    return None;
                }
                spend(fuel, variables.len() * (1 + rounds.len()))?;
                for name in variables {
                    let all = rounds.iter_mut().filter_map(|r| r.remove(name.as_str())).collect();
                    bound.insert(name, Bound::Many(Rc::new(all)));
                }
            }
        }
    }
    Some(at)
}

/// Các token có thể đứng ngay sau một mảnh: `$t:ty $(as $n:ident)? = …` thì là `as` và `=`.
fn followers(nodes: &[Node]) -> Vec<&Tok> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Token(t) => out.push(&t.tok),
            Node::Repeat(r) => {
                if let Some(Node::Token(t)) = r.inner.first() {
                    out.push(&t.tok);
                }
                if r.op != '+' {
                    continue;
                }
            }
            _ => {}
        }
        break;
    }
    out
}

fn variables(nodes: &[Node]) -> Vec<&str> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Var(name, _) => out.push(name.as_str()),
            Node::Group(_, inner) => out.extend(variables(inner)),
            Node::Repeat(r) => out.extend(r.variables.iter().map(String::as_str)),
            Node::Token(_) => {}
        }
    }
    out
}

/// Ngay sau token ở `i`, hay sau cả ngoặc mở ở đó. Tính bước theo số token đọc.
fn after(args: &[Token], i: usize, fuel: &mut usize) -> Option<usize> {
    if !matches!(args.get(i).map(|t| &t.tok), Some(Tok::Punct('(' | '[' | '{'))) {
        spend(fuel, 1)?;
        return Some(i + 1);
    }
    let end = group_end(args, i);
    spend(fuel, end.unwrap_or(args.len()) - i)?;
    Some(end.unwrap_or(i + 1))
}

/// Độ dài của mảnh loại `kind` ở đầu `args`. `until`: các token có thể đứng sau nó
/// theo mẫu.
fn fragment(kind: &str, args: &[Token], until: &[&Tok], fuel: &mut usize) -> Option<usize> {
    let word = |i: usize| match args.get(i).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    };
    let punct = |i: usize, c: char| args.get(i).is_some_and(|t| t.tok == Tok::Punct(c));
    let mut one = |i: usize| after(args, i, fuel);
    Some(match kind {
        "vis" => match word(0) {
            Some("pub") if punct(1, '(') => one(1)?,
            Some("pub") => 1,
            _ => 0,
        },
        "ident" => word(0).filter(|w| *w != "_").map(|_| 1)?,
        "tt" => match args.first()?.tok {
            Tok::Punct('0'..='9') => literal(args)?,
            Tok::Punct(_) => operator(args).map_or_else(|| one(0), Some)?,
            _ if matches!(word(0), Some("b" | "c" | "br" | "cr")) => literal(args).unwrap_or(1),
            _ => 1,
        },
        "literal" => literal(args)?,
        "lifetime" => matches!(&args.first()?.tok, Tok::Quote(q) if q.len() == 1 || !q.ends_with('\'')).then_some(1)?,
        "block" if punct(0, '{') => one(0)?,
        "block" => return None,
        "item" => {
            let mut i = 0;
            loop {
                args.get(i)?;
                let body = punct(i, '{');
                let end = punct(i, ';');
                i = one(i)?;
                if body || end {
                    break i;
                }
            }
        }
        "ty" | "path" if punct(0, '#') || punct(0, '@') => return None,
        // `a::b`, `a::b(…)`, `a::b = "x"`.
        "meta" => {
            let mut i = word(0).map(|_| 1)?;
            while punct(i, ':') && punct(i + 1, ':') && word(i + 2).is_some() {
                i += 3;
            }
            if punct(i, '(') || punct(i, '[') || punct(i, '{') {
                one(i)?
            } else if punct(i, '=') && !punct(i + 1, '>') {
                i += 1;
                while args.get(i).is_some() && !(punct(i, ',') || punct(i, ';') || punct(i, '=') && punct(i + 1, '>')) {
                    i = one(i)?;
                }
                i
            } else {
                i
            }
        }
        _ => {
            let mut i = 0;
            // `Map<A, B>`; trong biểu thức thì `<` là so sánh.
            let mut angle = 0usize;
            while let Some(t) = args.get(i) {
                if punct(i, ':') && punct(i + 1, ':') {
                    i += 2;
                    // `Map::<A, B>::new()`.
                    if !matches!(kind, "ty" | "path") && punct(i, '<') {
                        i = angles(args, i).unwrap_or(i);
                    }
                    continue;
                }
                // `|a, b| a + b`, không phải `a | b`.
                if kind.starts_with("expr") && punct(i, '|') {
                    // `||` hoặc là phép toán, hoặc là closure không tham số.
                    if punct(i + 1, '|') {
                        i += 2;
                    } else if opens(args, i) {
                        i = closure(args, i, &mut one)?;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if matches!(kind, "ty" | "path") {
                    let arrow = i > 0 && (punct(i - 1, '-') || punct(i - 1, '='));
                    if punct(i, '<') {
                        angle += 1;
                    } else if punct(i, '>') && !arrow && angle > 0 {
                        angle -= 1;
                        i += 1;
                        continue;
                    }
                    if angle > 0 {
                        i = one(i)?;
                        continue;
                    }
                    // `Vec<u8> { … }`, `u8 [ … ]`; còn `&mut [u8]` vẫn là kiểu.
                    if i > 0 && (punct(i, '{') || punct(i, '[') && !takes_type(args, i)) {
                        break;
                    }
                }
                let arrow = punct(i, '=') && punct(i + 1, '>');
                if arrow || punct(i, ',') || punct(i, ';') || i > 0 && until.contains(&&t.tok) {
                    break;
                }
                i = one(i)?;
            }
            (i > 0).then_some(i)?
        }
    })
}

/// Số token của dấu nhiều ký tự ở đầu `args`: với `tt` thì `+=` là một.
fn operator(args: &[Token]) -> Option<usize> {
    const JOINED: &[&str] = &[
        "<<=", ">>=", "...", "..=", "&&", "||", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "==", "!=",
        "<=", ">=", "->", "=>", "::", "..",
    ];
    let is = |text: &str| text.chars().enumerate().all(|(i, c)| args.get(i).is_some_and(|t| t.tok == Tok::Punct(c)));
    JOINED.iter().find(|text| is(text)).map(|text| text.len())
}

/// Ngay trước `i` là chỗ còn chờ một kiểu: `&`, `&'a mut`, `*const`, `->`.
fn takes_type(args: &[Token], i: usize) -> bool {
    match &args[i - 1].tok {
        Tok::Word(w) => matches!(w.as_str(), "mut" | "const"),
        Tok::Punct('>') => i > 1 && args[i - 2].tok == Tok::Punct('-'),
        Tok::Punct(c) => *c == '&',
        Tok::Quote(_) => true,
        _ => false,
    }
}

/// Chỗ này bắt đầu một biểu thức, không phải nối tiếp một biểu thức.
fn opens(args: &[Token], i: usize) -> bool {
    match i.checked_sub(1).map(|k| &args[k].tok) {
        None => true,
        Some(Tok::Word(w)) => matches!(w.as_str(), "move" | "return" | "break" | "in" | "else" | "async" | "static"),
        Some(Tok::Punct(c)) => !matches!(c, ')' | ']' | '}' | '?' | '0'..='9'),
        Some(_) => false,
    }
}

/// Ngay sau `|a, b: [u8; 2]|` ở `i`. Không đóng thì coi `|` là một phép toán.
fn closure(args: &[Token], i: usize, one: &mut impl FnMut(usize) -> Option<usize>) -> Option<usize> {
    let mut at = i + 1;
    while let Some(t) = args.get(at) {
        match t.tok {
            Tok::Punct('|') => return Some(at + 1),
            Tok::Punct(';') => break,
            _ => at = one(at)?,
        }
    }
    Some(i + 1)
}

/// Ngay sau `>` đóng dấu `<` ở `i`.
fn angles(args: &[Token], i: usize) -> Option<usize> {
    // Mỗi `::<` không đóng chỉ đọc ngần này.
    const MAX_LEN: usize = 256;

    let mut depth = 0usize;
    for (k, t) in args.iter().enumerate().skip(i).take(MAX_LEN) {
        match t.tok {
            Tok::Punct('<') => depth += 1,
            Tok::Punct('>') if !matches!(args[k - 1].tok, Tok::Punct('-' | '=')) => depth -= 1,
            Tok::Punct(';') => return None,
            _ => {}
        }
        if depth == 0 {
            return Some(k + 1);
        }
    }
    None
}

/// `-1.5e3f64`, `"x"`, `'x'`, `b"x"`, `true`. Lexer tách số thành từng chữ số.
fn literal(args: &[Token]) -> Option<usize> {
    let digit = |i: usize| matches!(args.get(i).map(|t| &t.tok), Some(Tok::Punct('0'..='9')));
    let mut i = usize::from(matches!(args.first()?.tok, Tok::Punct('-')));
    match &args.get(i)?.tok {
        Tok::Str(_) => return Some(i + 1),
        Tok::Quote(q) => return (q.len() > 1 && q.ends_with('\'')).then_some(i + 1),
        Tok::Word(w) if matches!(w.as_str(), "true" | "false") => return Some(i + 1),
        Tok::Word(w) if matches!(w.as_str(), "b" | "c" | "br" | "cr") => {
            return matches!(args.get(i + 1)?.tok, Tok::Str(_) | Tok::Quote(_)).then_some(i + 2);
        }
        Tok::Punct('0'..='9') => {}
        _ => return None,
    }
    while let Some(t) = args.get(i) {
        let part = match &t.tok {
            Tok::Punct('0'..='9') => true,
            Tok::Punct('.') => digit(i + 1),
            // Hậu tố, số mũ, `0xff`, `1_000`.
            Tok::Word(w) => {
                w.starts_with('_')
                    || matches!(w.as_str(), "usize" | "isize")
                    || w.strip_prefix(['u', 'i', 'f', 'e', 'E', 'x', 'o', 'b'])
                        .is_some_and(|r| r.chars().all(|c| c.is_ascii_hexdigit() || c == '_'))
            }
            _ => false,
        };
        if !part {
            break;
        }
        i += 1;
    }
    Some(i)
}

fn transcribe<'a>(nodes: &'a [Node], bound: &Bindings<'a>, own: &str, out: &mut Vec<Token>, fuel: &mut usize) -> Option<()> {
    for node in nodes {
        spend(fuel, 1)?;
        match node {
            Node::Token(t) if matches!(&t.tok, Tok::Word(w) if w == "$crate") => {
                out.push(Token { tok: Tok::Word(own.to_string()), line: 0 });
            }
            Node::Token(t) => {
                spend(fuel, weight(t))?;
                out.push(Token { tok: t.tok.clone(), line: 0 });
            }
            Node::Group(open, inner) => {
                out.push(Token { tok: Tok::Punct(*open), line: 0 });
                transcribe(inner, bound, own, out, fuel)?;
                out.push(Token { tok: Tok::Punct(closing(*open)?), line: 0 });
            }
            Node::Var(name, _) => match bound.get(name.as_str()) {
                Some(Bound::One(value)) => {
                    spend(fuel, value.iter().map(|t| 1 + weight(t)).sum())?;
                    out.extend(value.iter().cloned());
                }
                // `$x` của một `macro_rules!` viết trong thân.
                _ => out.push(Token { tok: Tok::Word(name.clone()), line: 0 }),
            },
            Node::Repeat(Repeat { inner, separator, variables: used, .. }) => {
                spend(fuel, used.len())?;
                let rounds = used
                    .iter()
                    .filter_map(|v| if let Some(Bound::Many(all)) = bound.get(v.as_str()) { Some(all.len()) } else { None })
                    .max()?;
                for round in 0..rounds {
                    spend(fuel, used.len())?;
                    let mut here = Bindings::new();
                    for v in used {
                        let value = match bound.get(v.as_str()) {
                            Some(Bound::Many(all)) => all.get(round),
                            other => other,
                        };
                        if let Some(value) = value {
                            here.insert(v, value.clone());
                        }
                    }
                    if round > 0 {
                        out.extend(separator.iter().map(|tok| Token { tok: tok.clone(), line: 0 }));
                    }
                    transcribe(inner, &here, own, out, fuel)?;
                }
            }
        }
    }
    Some(())
}

/// Tên mà `paste!` ghép từ `[< a _ b >]` mở ở `open`, và chỗ ngay sau `]`.
pub fn pasted(toks: &[Token], open: usize) -> Option<(String, usize)> {
    const MAX_PIECES: usize = 64;

    let tok = |i: usize| toks.get(i).map(|t| &t.tok);
    if tok(open) != Some(&Tok::Punct('[')) || tok(open + 1) != Some(&Tok::Punct('<')) {
        return None;
    }
    let mut out = String::new();
    let mut i = open + 2;
    while i < open + MAX_PIECES {
        let mut piece = match tok(i)? {
            Tok::Punct('>') => return (tok(i + 1) == Some(&Tok::Punct(']')) && !out.is_empty()).then_some((out, i + 2)),
            Tok::Word(w) | Tok::Str(w) if !w.starts_with('$') => w.clone(),
            _ => return None,
        };
        i += 1;
        while let (Some(Tok::Punct(':')), Some(Tok::Word(how))) = (tok(i), tok(i + 1)) {
            piece = match how.as_str() {
                "lower" => piece.to_lowercase(),
                "upper" => piece.to_uppercase(),
                "snake" => snake(&piece),
                // `camel` cho tên kiểu, không phải module.
                _ => return None,
            };
            i += 2;
        }
        out.push_str(&piece);
    }
    None
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in name.chars() {
        if c.is_uppercase() && lower {
            out.push('_');
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
        out.extend(c.to_lowercase());
    }
    out
}
