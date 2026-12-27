//! Khai triển `macro_rules!`, vừa đủ để biết một lời gọi ở tầng module sinh ra
//! những module và `use` nào.
//!
//! `gen! { redis }` có thể là `mod redis { … }`, và khi đó `redis::get()` không
//! phải crate `redis`; cũng có thể chỉ là một cái tên. Chỉ định nghĩa của `gen!`
//! nói được, nên đọc định nghĩa thay vì đoán theo hình dạng lời gọi.
//!
//! Không khớp được, hay hết [`FUEL`], thì trả `None`: người gọi coi là không
//! biết.

use super::lexer::{Tok, Token};
use std::collections::HashMap;

/// Số bước cho một lời gọi. Macro thật dùng vài trăm; trần này chặn đệ quy và
/// lặp lồng nhau.
const FUEL: usize = 50_000;
/// Ngoặc lồng sâu hơn thế này thì không đọc.
const MAX_DEPTH: usize = 48;

/// Các nhánh của một `macro_rules!`: `(mẫu) => { thân }`.
#[derive(Debug, Clone, Default)]
pub struct MacroDef {
    rules: Vec<(Vec<Node>, Vec<Node>)>,
}

#[derive(Debug, Clone)]
enum Node {
    Token(Token),
    /// `$n:ident` trong mẫu; trong thân thì loại để trống.
    Var(String, String),
    Group(char, Vec<Node>),
    /// `$( … ),*`.
    Repeat(Vec<Node>, Option<Tok>, char),
}

#[derive(Debug, Clone)]
enum Bound {
    One(Vec<Token>),
    Many(Vec<Bound>),
}

type Bindings = HashMap<String, Bound>;

/// Mọi `macro_rules!` trong file. Một tên khai nhiều lần khi có `#[cfg]`.
pub fn definitions(toks: &[Token]) -> HashMap<String, Vec<MacroDef>> {
    let mut out: HashMap<String, Vec<MacroDef>> = HashMap::new();
    let mut i = 0;
    while i + 3 < toks.len() {
        let name = match (&toks[i].tok, &toks[i + 1].tok, &toks[i + 2].tok) {
            (Tok::Word(w), Tok::Punct('!'), Tok::Word(name)) if w == "macro_rules" => name,
            _ => {
                i += 1;
                continue;
            }
        };
        let end = group_end(toks, i + 3).unwrap_or(toks.len());
        if let Some(def) = toks.get(i + 4..end.saturating_sub(1)).and_then(definition) {
            out.entry(name.clone()).or_default().push(def);
        } else {
            // Có khai mà không đọc được: ghi lại để không tưởng là macro lạ
            // của crate ngoài, nhưng mọi lời gọi đều không khớp.
            out.entry(name.clone()).or_default().push(MacroDef::default());
        }
        i = end.max(i + 3);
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
    Some(MacroDef { rules })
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
fn group_end(toks: &[Token], open: usize) -> Option<usize> {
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
                if let Some(c) = op(end) {
                    out.push(Node::Repeat(inner, None, c));
                    i = end + 1;
                } else {
                    out.push(Node::Repeat(inner, Some(toks.get(end)?.tok.clone()), op(end + 1)?));
                    i = end + 2;
                }
            }
            Tok::Word(w) if matcher && w.starts_with('$') && w != "$crate" => {
                let (Tok::Punct(':'), Tok::Word(kind)) = (&toks.get(i + 1)?.tok, &toks.get(i + 2)?.tok) else {
                    return None;
                };
                out.push(Node::Var(w.clone(), kind.clone()));
                i += 3;
            }
            Tok::Word(w) if w.starts_with('$') && !w.starts_with("$crate") => {
                // `$n::x`: lexer gộp thành một từ.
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

impl MacroDef {
    /// Token mà `tên! { args }` sinh ra.
    pub fn expand(&self, args: &[Token]) -> Option<Vec<Token>> {
        let mut fuel = FUEL;
        for (matcher, body) in &self.rules {
            let mut bound = Bindings::new();
            if matches(matcher, args, &mut bound, &mut fuel) == Some(args.len()) {
                let mut out = Vec::new();
                transcribe(body, &bound, &mut out, &mut fuel)?;
                return Some(out);
            }
        }
        None
    }
}

fn spend(fuel: &mut usize, n: usize) -> Option<()> {
    *fuel = fuel.checked_sub(n)?;
    Some(())
}

/// Khớp `nodes` vào đầu `args`; trả số token đã dùng.
fn matches(nodes: &[Node], args: &[Token], bound: &mut Bindings, fuel: &mut usize) -> Option<usize> {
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
                let end = group_end(args, at)?;
                spend(fuel, end - at)?;
                if matches(inner, &args[at + 1..end - 1], bound, fuel)? != end - at - 2 {
                    return None;
                }
                at = end;
            }
            Node::Var(name, kind) => {
                let until = match nodes.get(k + 1) {
                    Some(Node::Token(t)) => Some(&t.tok),
                    _ => None,
                };
                let len = fragment(kind, &args[at..], until)?;
                spend(fuel, len)?;
                bound.insert(name.clone(), Bound::One(args[at..at + len].to_vec()));
                at += len;
            }
            Node::Repeat(inner, separator, op) => {
                let mut rounds: Vec<Bindings> = Vec::new();
                loop {
                    let mut start = at;
                    if let (Some(s), false) = (separator, rounds.is_empty()) {
                        if args.get(at).is_none_or(|t| t.tok != *s) {
                            break;
                        }
                        start += 1;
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
                if *op == '+' && rounds.is_empty() {
                    return None;
                }
                for name in variables(inner) {
                    let all = rounds.iter_mut().filter_map(|r| r.remove(name)).collect();
                    bound.insert(name.to_string(), Bound::Many(all));
                }
            }
        }
    }
    Some(at)
}

fn variables(nodes: &[Node]) -> Vec<&str> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Var(name, _) => out.push(name.split("::").next().unwrap_or(name)),
            Node::Group(_, inner) | Node::Repeat(inner, ..) => out.extend(variables(inner)),
            Node::Token(_) => {}
        }
    }
    out
}

/// Độ dài của mảnh loại `kind` ở đầu `args`. `until`: token đứng sau nó trong
/// mẫu.
fn fragment(kind: &str, args: &[Token], until: Option<&Tok>) -> Option<usize> {
    let word = |i: usize| match args.get(i).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    };
    let punct = |i: usize, c: char| args.get(i).is_some_and(|t| t.tok == Tok::Punct(c));
    let one = |i: usize| group_end(args, i).unwrap_or(i + 1);
    Some(match kind {
        "vis" => match word(0) {
            Some("pub") if punct(1, '(') => group_end(args, 1)?,
            Some("pub") => 1,
            _ => 0,
        },
        "ident" => {
            word(0).filter(|w| !w.contains("::"))?;
            1
        }
        "tt" => {
            args.first()?;
            one(0)
        }
        "literal" | "lifetime" => {
            args.first()?;
            1 + usize::from(punct(0, '-'))
        }
        "block" if punct(0, '{') => group_end(args, 0)?,
        "block" => return None,
        "item" => {
            let mut i = 0;
            loop {
                args.get(i)?;
                let body = punct(i, '{');
                let end = punct(i, ';');
                i = one(i);
                if body || end {
                    break i;
                }
            }
        }
        _ => {
            let mut i = 0;
            while let Some(t) = args.get(i) {
                let arrow = punct(i, '=') && punct(i + 1, '>');
                if arrow || punct(i, ',') || punct(i, ';') || i > 0 && Some(&t.tok) == until {
                    break;
                }
                i = one(i);
            }
            (i > 0).then_some(i)?
        }
    })
}

fn transcribe(nodes: &[Node], bound: &Bindings, out: &mut Vec<Token>, fuel: &mut usize) -> Option<()> {
    for node in nodes {
        spend(fuel, 1)?;
        match node {
            Node::Token(t) => out.push(t.clone()),
            Node::Group(open, inner) => {
                let line = out.last().map_or(1, |t| t.line);
                out.push(Token { tok: Tok::Punct(*open), line });
                transcribe(inner, bound, out, fuel)?;
                out.push(Token { tok: Tok::Punct(closing(*open)?), line });
            }
            Node::Var(name, _) => {
                let (var, rest) = name.split_once("::").map_or((name.as_str(), None), |(v, r)| (v, Some(r)));
                let Some(Bound::One(value)) = bound.get(var) else {
                    // `$x` của một `macro_rules!` viết trong thân.
                    out.push(Token { tok: Tok::Word(name.clone()), line: 1 });
                    continue;
                };
                spend(fuel, value.len())?;
                out.extend(value.iter().cloned());
                if let (Some(rest), Some(Token { tok: Tok::Word(w), .. })) = (rest, out.last_mut()) {
                    w.push_str("::");
                    w.push_str(rest);
                }
            }
            Node::Repeat(inner, separator, _) => {
                let used = variables(inner);
                spend(fuel, used.len())?;
                let rounds = used
                    .iter()
                    .filter_map(|v| if let Some(Bound::Many(all)) = bound.get(*v) { Some(all.len()) } else { None })
                    .max()?;
                for round in 0..rounds {
                    spend(fuel, used.len())?;
                    let mut here = Bindings::new();
                    for v in &used {
                        let value = match bound.get(*v) {
                            Some(Bound::Many(all)) => all.get(round),
                            other => other,
                        };
                        if let Some(value) = value {
                            if let Bound::One(toks) = value {
                                spend(fuel, toks.len())?;
                            }
                            here.insert((*v).to_string(), value.clone());
                        }
                    }
                    if let (Some(tok), true) = (separator, round > 0) {
                        out.push(Token { tok: tok.clone(), line: 1 });
                    }
                    transcribe(inner, &here, out, fuel)?;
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
