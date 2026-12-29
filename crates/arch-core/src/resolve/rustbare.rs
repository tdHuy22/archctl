//! Tên đứng một mình trong mã Rust mà có thể tới từ một `use …::*`: `T::new()`, `x: T`,
//! `open()`, `map(open)`. Chỉ đọc cách viết; tên có thật ở module kia không thì `rustmap` tra.

use crate::scan::lexer::{Tok, Token};
use crate::scan::rustitems::MAX_ARGS;
use crate::scan::rustmacro::MacroDef;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct Bare<'a> {
    /// Token thứ mấy.
    pub at: usize,
    pub name: &'a str,
    pub line: usize,
    /// Module viết ở file mà nó đứng trong: chỉ số vào [`Names::modules`].
    pub module: usize,
    pub kind: Kind,
    /// Tên này bị che ở khối ngoài, nhưng khối mở ở đây có `use …::*` của riêng nó: chỉ glob
    /// từ khối đó trở vào mới cho được tên.
    pub only: Option<usize>,
}

/// Cách viết cho biết tên đó là gì.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `T::new()`.
    Type,
    /// `Conn { a: 1 }`: kiểu, biến thể, hay thành phần của macro giao diện; không phải module.
    Literal,
    /// Như `Type`, mà file tự có hằng cùng tên ở đó (`Buf<LEN>`): chỉ còn có thể là kiểu.
    Unvalued,
    /// `open(…)`, `"{LIMIT}"`.
    Value,
    Either,
    /// Như trên, mà file tự có kiểu cùng tên ở đó: chỉ còn có thể là hàm, hằng.
    Untyped,
    /// `match a { low => … }`: chỉ là một tên có sẵn khi `low` là hằng.
    Constant,
    /// `mac!()`.
    Macro,
    /// `#[derive(D)]`, `#[att]`.
    Attribute,
}

#[derive(Default)]
pub struct Names<'a> {
    /// Theo thứ tự trong file.
    pub all: Vec<Bare<'a>>,
    /// Các `mod x { … }` bọc ngoài của từng module.
    pub modules: Vec<Rc<Vec<String>>>,
    /// Câu `use` trong thân hàm, theo chỗ chữ `use`: khối chứa nó.
    pub blocks: HashMap<usize, (usize, usize)>,
    /// Kiểu khai ở tầng module mà tên không phải là một giá trị: `struct S { … }`, `enum`, `type`.
    pub types: HashSet<(usize, &'a str)>,
}

/// Rust để kiểu, giá trị và macro ở ba không gian tên: `mod open;` không che hàm `open`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Space {
    Type,
    Value,
    /// Chỉ hàm, hằng khai trong khối: biến cùng tên không che được hằng ở trong mẫu.
    Fixed,
    Macro,
}
use Space::{Type, Value};

/// Một thứ đứng được ở chỗ của kiểu không, của giá trị không.
pub type Spaces = (bool, bool);

impl Kind {
    /// Viết theo cách này thì gọi được thứ ở `spaces`.
    pub fn meets(self, spaces: Spaces) -> bool {
        match self {
            Kind::Type | Kind::Unvalued | Kind::Literal => spaces.0,
            Kind::Value | Kind::Untyped | Kind::Constant => spaces.1,
            _ => spaces.0 || spaces.1,
        }
    }

    /// Thứ khai ở `own` che thứ cùng tên ở `other`.
    pub fn covered(self, other: Spaces, own: Spaces) -> bool {
        match self {
            // Chỗ của kiểu đã nhận ra riêng, nên phần còn lại gần như luôn là giá trị.
            Kind::Either => own.1 || !other.1 && own.0,
            _ if self.meets(other) => self.meets(own),
            _ => self.meets(own) || own.0 && other.0 || own.1 && other.1,
        }
    }

    fn spaces(self) -> &'static [Space] {
        match self {
            Kind::Type | Kind::Unvalued | Kind::Literal => &[Type],
            // Chỗ của kiểu đã nhận ra riêng, nên biến cùng tên là đủ để che.
            Kind::Value | Kind::Either | Kind::Untyped => &[Value],
            Kind::Macro => &[Space::Macro],
            Kind::Constant => &[Space::Fixed],
            Kind::Attribute => &[],
        }
    }
}

/// Tên các trường, theo chỗ `{` của struct.
type Fields<'a> = HashMap<usize, HashSet<&'a str>>;
type Ranges = Vec<(usize, usize)>;

/// Chỗ mà một tên do chính file đặt ra che tên cùng chữ tới từ glob.
#[derive(Default)]
struct Shadows<'a> {
    /// Theo tên, module và không gian tên.
    at: HashMap<(&'a str, usize, Space), Ranges>,
    /// Như trên, trước khi gộp.
    raw: HashMap<(&'a str, usize, Space), Ranges>,
    count: usize,
    /// Mã đối kháng lồng mẫu trong mẫu thì mỗi tên được đặt lại hàng nghìn lần.
    limit: usize,
}

impl<'a> Shadows<'a> {
    fn add(&mut self, name: &'a str, module: usize, spaces: &[Space], (from, to): (usize, usize)) {
        self.count += spaces.len();
        if self.count > self.limit {
            return;
        }
        for &space in spaces {
            self.at.entry((name, module, space)).or_default().push((from, to));
        }
    }

    /// Gộp các khoảng chồng nhau, để tra bằng tìm nhị phân.
    fn close(&mut self) {
        self.at.values_mut().for_each(|all| all.sort_unstable());
        self.raw = self.at.clone();
        for all in self.at.values_mut() {
            let mut out: Vec<(usize, usize)> = Vec::new();
            for &(from, to) in all.iter() {
                match out.last_mut() {
                    Some(last) if from <= last.1 => last.1 = last.1.max(to),
                    _ => out.push((from, to)),
                }
            }
            *all = out;
        }
    }

    /// Có bị che bởi một tên đặt sau token `since` không. Hết bước thì coi là có.
    fn hides_since(&self, b: &Bare, spaces: &[Space], since: usize, steps: &mut usize) -> bool {
        spaces.iter().filter_map(|&space| self.raw.get(&(b.name, b.module, space))).any(|all| {
            let near = &all[all.partition_point(|r| r.0 <= since)..all.partition_point(|r| r.0 <= b.at)];
            *steps = steps.saturating_sub(near.len());
            *steps == 0 || near.iter().any(|r| b.at < r.1)
        })
    }

    fn hides(&self, name: &str, module: usize, spaces: &[Space], at: usize) -> bool {
        spaces.iter().any(|&space| {
            let Some(all) = self.at.get(&(name, module, space)) else { return false };
            let k = all.partition_point(|(from, _)| *from <= at);
            k > 0 && at < all[k - 1].1
        })
    }
}

const KEYWORDS: &[&str] = &[
    "Self", "if", "while", "match", "return", "in", "for", "loop", "pub", "fn", "as", "else", "break", "move", "unsafe",
    "where", "yield", "dyn", "impl", "extern", "let", "mut", "ref", "crate", "self", "super", "await", "async", "const",
    "static", "struct", "enum", "union", "trait", "type", "mod", "use", "continue", "true", "false", "_",
];

/// Thuộc tính có sẵn của Rust.
const BUILTIN: &[&str] = &[
    "allow", "automatically_derived", "bench", "cfg", "cfg_attr", "cold", "default", "deny", "deprecated", "derive", "doc",
    "expect", "export_name", "forbid", "global_allocator", "ignore", "inline", "link", "link_name", "link_section",
    "macro_export", "macro_use", "must_use", "no_mangle", "non_exhaustive", "panic_handler", "path", "proc_macro",
    "proc_macro_attribute", "proc_macro_derive", "repr", "should_panic", "target_feature", "test", "track_caller", "unsafe",
    "used", "warn",
];

/// Thuộc tính quen của các gói phổ biến: tên trần trong ngoặc là tùy chọn, không phải hàm.
const OPTIONS: &[&str] = &[
    "arg", "args", "async_trait", "backtrace", "br", "brw", "builder", "bw", "clap", "command", "darling", "debug", "derivative",
    "diagnostic", "diesel", "display", "educe", "error", "from", "garde", "getset", "graphql", "group", "instrument", "kube",
    "napi", "num_enum", "path", "prost", "pyclass", "pyfunction", "pymethods", "pyo3", "rkyv", "schema", "schemars", "sea_orm", "serde",
    "serde_as", "snafu", "source", "sqlx", "structopt", "strum", "tabled", "tokio", "tracing", "utoipa", "validate", "value",
    "wasm_bindgen", "zeroize",
];

/// `derive` của std: không kèm thuộc tính phụ nào ngoài `#[default]`.
const DERIVES: &[&str] = &["Clone", "Copy", "Debug", "Default", "Eq", "Hash", "Ord", "PartialEq", "PartialOrd"];

/// Mẫu, danh sách tham số dài hơn thế này thì thôi đọc: mã thật không tới.
const MAX_PATTERN: usize = 1024;
/// Token trước chữ `fn`: `pub(in crate::a) const unsafe extern "C"`.
const MAX_QUALIFIERS: usize = 10;
/// Tìm chỗ hết của một biểu thức, quá thì lấy hết ngoặc bọc ngoài.
const MAX_BODY: usize = 1024;
/// Bước cho việc khớp lời gọi macro với luật của nó, cả file.
const MACRO_FUEL: usize = 4_000_000;

struct Code<'a> {
    toks: &'a [Token],
    /// Ngoặc mở: chỗ ngoặc đóng của nó, hay hết file. Token khác: 0.
    ends: Vec<usize>,
}

impl<'a> Code<'a> {
    fn new(toks: &'a [Token]) -> Self {
        let mut ends = vec![0; toks.len()];
        let mut open: Vec<usize> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            match t.tok {
                Tok::Punct('(' | '[' | '{') => {
                    ends[i] = toks.len();
                    open.push(i);
                }
                Tok::Punct(')' | ']' | '}') => {
                    if let Some(at) = open.pop() {
                        ends[at] = i;
                    }
                }
                _ => {}
            }
        }
        Code { toks, ends }
    }

    fn word(&self, i: usize) -> Option<&'a str> {
        match self.toks.get(i).map(|t| &t.tok) {
            Some(Tok::Word(w)) => Some(w.as_str()),
            _ => None,
        }
    }

    /// Từ đứng trước `i` đúng `n` token.
    fn word_before(&self, i: usize, n: usize) -> Option<&'a str> {
        i.checked_sub(n).and_then(|k| self.word(k))
    }

    fn is(&self, i: usize, c: char) -> bool {
        self.toks.get(i).is_some_and(|t| t.tok == Tok::Punct(c))
    }

    fn before(&self, i: usize, n: usize, c: char) -> bool {
        i.checked_sub(n).is_some_and(|k| self.is(k, c))
    }

    /// Từ ở `i` là một tên. `r#type` còn nguyên `r#` nên không lẫn với từ khóa; `union` và
    /// `async` thì phải xem chỗ đứng. `dyn (A)` lọt qua cũng không sao: không hàm nào tên vậy.
    fn plain(&self, i: usize) -> bool {
        let Some(w) = self.word(i).map(|w| w.split_once("::").map_or(w, |(first, _)| first)) else { return false };
        match w {
            "async" | "dyn" | "await" => self.is(i + 1, '('),
            "union" => match self.word(i + 1) {
                Some(next) => matches!(next, "as" | "in" | "if"),
                None => self.is(i + 1, '(') || [')', ',', ';', '}', '.', '?'].iter().any(|c| self.is(i + 1, *c)),
            },
            _ => !KEYWORDS.contains(&w),
        }
    }

    /// `:` không thuộc `::`.
    fn colon(&self, i: usize) -> bool {
        self.is(i, ':') && !self.is(i + 1, ':') && !self.before(i, 1, ':')
    }

    /// `=` không thuộc `==`, `=>`, `<=`…
    fn assigns(&self, i: usize) -> bool {
        self.is(i, '=') && !self.is(i + 1, '=') && !self.is(i + 1, '>') && !['=', '<', '>', '!'].iter().any(|c| self.before(i, 1, *c))
    }

    /// Đi từ `i`, bỏ qua ruột của các ngoặc, tới token đầu tiên hợp `stop`.
    fn seek(&self, i: usize, limit: usize, stop: impl Fn(usize) -> bool) -> Option<usize> {
        let mut k = i;
        for _ in 0..limit {
            if k >= self.toks.len() {
                return None;
            }
            if stop(k) {
                return Some(k);
            }
            k = self.ends[k].max(k) + 1;
        }
        None
    }

    /// Chuỗi ở `i` là chuỗi định dạng của lời gọi macro `call!(…)` có ngoặc mở ở `open`.
    fn format_at(&self, call: &str, open: usize, i: usize) -> bool {
        let before = match call.rsplit("::").next().unwrap_or(call) {
            "vec" | "concat" | "matches" | "stringify" | "include_str" | "include" | "env" | "option_env" | "cfg" => return false,
            "write" | "writeln" | "assert" | "debug_assert" | "ensure" => 1,
            "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
            _ => 0,
        };
        // Tham số đầu tiên từ đó là một chuỗi đứng riêng; `target: "net", "{x}"` thì là chuỗi sau.
        let mut commas = 0;
        let mut k = open + 1;
        for _ in 0..MAX_PATTERN {
            let alone = self.is(k - 1, ',') || k == open + 1;
            if k >= i || commas >= before && alone && matches!(self.toks.get(k).map(|t| &t.tok), Some(Tok::Str(_))) {
                return k == i && commas >= before && alone;
            }
            commas += usize::from(self.is(k, ','));
            k = self.ends[k].max(k) + 1;
        }
        false
    }

    /// Chỗ hết của biểu thức bắt đầu ở `i`, nằm trong ngoặc đóng ở `close`. Dấu phẩy trong
    /// `f::<A, B>()` hay `|a, b| a` không kết thúc nó.
    fn expression(&self, i: usize, close: usize) -> usize {
        let (mut angle, mut piped) = (0usize, false);
        let mut k = i;
        for _ in 0..MAX_BODY {
            if k >= close || self.is(k, ';') || self.is(k, ',') && angle == 0 && !piped {
                return k.min(close);
            }
            if self.is(k, '<') && (angle > 0 || self.before(k, 1, ':')) {
                angle += 1;
            } else if self.is(k, '>') && !self.before(k, 1, '-') {
                angle = angle.saturating_sub(1);
            } else if self.is(k, '|') && angle == 0 {
                piped = !piped && self.closure(k) && !self.is(k + 1, '|') && !(k > i && self.before(k, 1, '|'));
            }
            k = self.ends[k].max(k) + 1;
        }
        close
    }

    /// Chỗ `>` đóng `<` ở `i`.
    fn angles(&self, i: usize) -> usize {
        let mut angle = 0usize;
        let mut k = i;
        for _ in 0..MAX_PATTERN {
            if self.is(k, '<') {
                angle += 1;
            } else if self.is(k, '>') && !self.before(k, 1, '-') {
                angle -= 1;
                if angle == 0 {
                    return k;
                }
            }
            k = self.ends.get(k).copied().unwrap_or(0).max(k) + 1;
        }
        i + 1
    }

    /// `,` ở `i` nằm trong một `<…>` còn mở.
    fn in_angles(&self, i: usize) -> bool {
        const MAX_BACK: usize = 128;
        let (mut angle, mut group) = (0usize, 0usize);
        for k in (i.saturating_sub(MAX_BACK)..i).rev() {
            match self.toks[k].tok {
                Tok::Punct(')' | ']' | '}') => group += 1,
                Tok::Punct('(' | '[' | '{') if group == 0 => return false,
                Tok::Punct('(' | '[' | '{') => group -= 1,
                _ if group > 0 => {}
                Tok::Punct(';') => return false,
                Tok::Punct('>') if !self.before(k, 1, '-') && !self.before(k, 1, '=') => angle += 1,
                Tok::Punct('<') if angle == 0 => return true,
                Tok::Punct('<') => angle -= 1,
                _ if self.word(k) == Some("where") => return false,
                _ => {}
            }
        }
        false
    }

    /// Tên ở `i` là kiểu trong `<T as Trait>::…`, `<&'a T as Trait>::…`, `<[T] as Trait>::…`;
    /// không phải phép so `a < b as u8`.
    fn qualified(&self, i: usize) -> bool {
        const MAX_PREFIX: usize = 16;
        let open = (i.saturating_sub(MAX_PREFIX)..i).rev().find(|&k| match &self.toks[k].tok {
            Tok::Punct('&' | '*' | '(' | '[') | Tok::Quote(_) => false,
            Tok::Word(w) => !matches!(w.as_str(), "mut" | "const" | "dyn"),
            _ => true,
        });
        let Some(open) = open.filter(|k| self.is(*k, '<')) else { return false };
        let close = self.angles(open);
        // `a < Red as u8 && b > ::c()` là hai phép so.
        let joined = |k: usize| {
            self.is(k, '|') && self.is(k + 1, '|')
                || self.is(k, '&') && self.is(k + 1, '&') && (self.word_before(k, 1).is_some() || self.before(k, 1, ')'))
        };
        self.is(close + 1, ':') && !(i..close).any(joined)
    }

    /// `Conn { a }`, `Conn { .. }` ở `i` là một struct; `if x == LIMIT { a }` thì không.
    fn shorthand(&self, i: usize) -> bool {
        let first = (i + 2..i + 4).find(|k| !matches!(self.word(*k), Some("ref" | "mut"))).unwrap_or(i + 4);
        let one = self.word(first).is_some() && self.is(first + 1, '}') || self.is(i + 2, '.') && self.is(i + 3, '.') || self.is(i + 2, '}');
        if !self.is(i + 1, '{') || !one {
            return false;
        }
        const MAX_PREFIX: usize = 8;
        let before = (i.saturating_sub(MAX_PREFIX)..i).rev().find(|&k| !self.is(k, '&') && self.word(k) != Some("mut"));
        before.is_some_and(|k| match &self.toks[k].tok {
            Tok::Punct('(' | '[' | '{' | '}' | ',' | ';') => true,
            Tok::Punct('=') => self.assigns(k) && !self.tests(k),
            Tok::Punct('>') => self.before(k, 1, '='),
            Tok::Punct('|') => self.closes_closure(k),
            Tok::Word(w) => matches!(w.as_str(), "return" | "break" | "let" | "else"),
            _ => false,
        })
    }

    /// `=` ở `i` là của `if let`, `while let`: `{` sau vế phải mở thân của nó.
    fn tests(&self, i: usize) -> bool {
        const MAX_BACK: usize = 64;
        let mut group = 0usize;
        for k in (i.saturating_sub(MAX_BACK)..i).rev() {
            match self.toks[k].tok {
                Tok::Punct(')' | ']' | '}') => group += 1,
                // `if let Some(r) = o { c = Conn { r } }`: `let` đó ở ngoài khối này.
                Tok::Punct('(' | '[' | '{') if group == 0 => return false,
                Tok::Punct('(' | '[' | '{') => group -= 1,
                Tok::Punct(';') if group == 0 => return false,
                _ if group == 0 && self.word(k) == Some("let") => {
                    return matches!(self.word_before(k, 1), Some("if" | "while")) || self.before(k, 1, '&') || self.before(k, 1, '|');
                }
                _ => {}
            }
        }
        false
    }

    /// `|` ở `i` đóng danh sách tham số của một closure: `|r| Conn { r }`.
    fn closes_closure(&self, i: usize) -> bool {
        const MAX_BACK: usize = 64;
        let mut group = 0usize;
        for k in (i.saturating_sub(MAX_BACK)..i).rev() {
            match self.toks[k].tok {
                Tok::Punct(')' | ']' | '}') => group += 1,
                Tok::Punct('(' | '[' | '{') if group == 0 => return false,
                Tok::Punct('(' | '[' | '{') => group -= 1,
                Tok::Punct('|') if group == 0 => return self.closure(k),
                _ => {}
            }
        }
        false
    }

    /// Chỗ hết phần đầu của item mở ở `i`, và chỗ hết cả item. `{` trong `impl S<{ N }>` không
    /// phải thân.
    fn item(&self, i: usize) -> (usize, usize) {
        let k = self.head_end(i, usize::MAX).unwrap_or(self.toks.len());
        (k, if self.is(k, '{') { self.ends[k] + 1 } else { k })
    }

    fn head_end(&self, i: usize, limit: usize) -> Option<usize> {
        let mut angle = 0usize;
        let mut k = i;
        let mut steps = 0;
        while k < self.toks.len() && !self.is(k, ';') && !self.is(k, '}') && !(self.is(k, '{') && angle == 0) {
            steps += 1;
            if steps > limit {
                return None;
            }
            if self.is(k, '<') {
                angle += 1;
            } else if self.is(k, '>') && !self.before(k, 1, '-') {
                angle = angle.saturating_sub(1);
            }
            k = self.ends[k].max(k) + 1;
        }
        Some(k.min(self.toks.len()))
    }

    /// Tên mà mẫu ở `from..to` đặt ra, kèm chỗ của nó: `(a, Some(b))`, `S { x: c, d }`.
    fn pattern(&self, from: usize, to: usize) -> Vec<(usize, &'a str)> {
        let named = |k: &usize| {
            let field = self.colon(k + 1) && k + 1 != to;
            // `let stat { a, b } = …`.
            let whole = k + 1 < to && self.is(k + 1, '{');
            !field && !whole && !self.is(k + 1, '(') && !self.is(k + 1, '!') && !self.before(*k, 1, '.')
        };
        let words = (from..to.min(from + MAX_PATTERN)).filter(named).filter_map(|k| Some((k, self.word(k)?)));
        let raw = |k: usize, w: &str| self.plain(k) || k + 1 == to && w == "union";
        words.filter(|(k, w)| !w.contains("::") && w.starts_with(lower) && raw(*k, w)).collect()
    }

    /// Bỏ những tên của mẫu ở `from..` chắc chắn không phải một hằng có sẵn: `ref x`, `x @ …`,
    /// và trường viết tắt `S { x }`.
    fn constants(&self, from: usize, mut found: Vec<(usize, &'a str)>) -> Vec<(usize, &'a str)> {
        let mut open: Vec<usize> = Vec::new();
        let mut at = from;
        found.retain(|(k, _)| {
            while at < *k {
                if self.ends[at] > 0 {
                    open.push(at);
                }
                at += 1;
            }
            while open.last().is_some_and(|b| self.ends[*b] < *k) {
                open.pop();
            }
            let short = open.last().is_some_and(|b| self.is(*b, '{')) && !self.colon(k.wrapping_sub(1));
            !short && !self.is(k + 1, '@') && !matches!(self.word_before(*k, 1), Some("ref" | "mut"))
        });
        found
    }

    /// Mẫu của từng tham số trong `fn f<…>(…)`, `i` là chữ `fn`.
    fn parameters(&self, i: usize) -> Vec<(usize, &'a str)> {
        let mut depth = 0usize;
        let mut k = i + 2;
        for _ in 0..MAX_PATTERN {
            if depth == 0 && self.is(k, '(') {
                break;
            }
            if self.is(k, '<') {
                depth += 1;
            } else if self.is(k, '>') && !self.before(k, 1, '-') {
                depth = depth.saturating_sub(1);
            }
            k = self.ends.get(k).copied().unwrap_or(0).max(k) + 1;
        }
        let mut out = Vec::new();
        if !self.is(k, '(') {
            return out;
        }
        let (mut at, close) = (k + 1, self.ends[k].min(self.toks.len()));
        while at < close {
            // `#[case] user: User`.
            while self.is(at, '#') && self.is(at + 1, '[') {
                at = self.ends[at + 1] + 1;
            }
            let Some(end) = self.seek(at, MAX_PATTERN, |k| k >= close || self.colon(k) || self.is(k, ',')) else { break };
            out.extend(self.pattern(at, end));
            // Kiểu có dấu phẩy trong `<…>`: phần sau dấu phẩy không có `:` nên không phải mẫu.
            let mut depth = 0usize;
            let mut k = end;
            while k < close && (depth > 0 || !self.is(k, ',')) {
                if self.is(k, '<') {
                    depth += 1;
                } else if self.is(k, '>') && !self.before(k, 1, '-') {
                    depth = depth.saturating_sub(1);
                }
                k = self.ends[k].max(k) + 1;
            }
            at = k + 1;
        }
        out
    }

    /// Chỗ thân của `if let`, `while let`, `for … in` mở ra, kể từ `i`: `{` đầu tiên không phải
    /// của `unsafe { … }`, `match v { … }` hay closure nằm trong biểu thức. Gặp `;` hay `=>` thì dừng.
    fn body(&self, i: usize, close: usize) -> Option<usize> {
        let mut inner = 0usize;
        let mut k = i;
        for _ in 0..MAX_BODY {
            if k >= close || self.is(k, ';') || self.is(k, '=') && self.is(k + 1, '>') {
                return Some(k).filter(|k| *k < close);
            }
            match self.word(k) {
                Some("unsafe" | "loop" | "else" | "match" | "if" | "while" | "for" | "const" | "async") => inner += 1,
                _ if self.is(k, '{') && !self.before(k, 1, '|') => {
                    if inner == 0 {
                        return Some(k);
                    }
                    inner -= 1;
                }
                _ => {}
            }
            k = self.ends[k].max(k) + 1;
        }
        None
    }

    /// Tên trường của `struct`, hay biến thể của `enum`, khai ở `i`, sau các thuộc tính khác.
    fn fields_after(&self, i: usize) -> Option<usize> {
        let stops = |k: usize| ['{', ';', ',', '}'].iter().any(|c| self.is(k, *c));
        let open = self.seek(i, MAX_PATTERN, |k| stops(k) || matches!(self.word(k), Some("struct" | "enum" | "union" | "fn")));
        // `struct S<K, V>`: dấu phẩy chưa phải là hết.
        let open = open.filter(|k| self.word(*k) != Some("fn")).and_then(|k| if stops(k) { Some(k) } else { self.head_end(k, MAX_PATTERN) });
        open.filter(|k| self.is(*k, '{'))
    }

    /// Tên các trường trong `{ … }` mở ở `open`.
    fn fields(&self, open: usize) -> HashSet<&'a str> {
        let mut k = open + 1;
        let mut out = HashSet::new();
        while k < self.ends[open].min(self.toks.len()) {
            if self.colon(k + 1) {
                out.extend(self.word(k));
            }
            k = self.ends[k].max(k) + 1;
        }
        out
    }

    /// Chỗ hết thân của nhánh `match` bắt đầu ở `i`: khối `{ … }`, `if … { … }` thì không cần `,`.
    fn arm_end(&self, i: usize, close: usize) -> usize {
        // `'a: { … }`.
        let labelled = matches!(self.toks.get(i).map(|t| &t.tok), Some(Tok::Quote(_))) && self.is(i + 1, ':');
        let mut k = if labelled { i + 2 } else { i };
        for _ in 0..MAX_PATTERN {
            if self.is(k, '{') {
                return self.ends[k] + 1;
            }
            if !matches!(self.word(k), Some("if" | "match" | "while" | "for" | "loop" | "unsafe" | "const" | "async")) {
                break;
            }
            let Some(open) = self.body(k + 1, close).filter(|k| self.is(*k, '{')) else { break };
            k = self.ends[open] + 1;
            if self.word(k) != Some("else") {
                // `if a { b } else { c } + 1` không có trong thực tế.
                return if self.is(k, '.') || self.is(k, '?') { self.expression(k, close) } else { k };
            }
            k += 1;
        }
        self.expression(i, close)
    }

    /// `|` ở `i` mở một closure, không phải phép hoặc.
    fn closure(&self, i: usize) -> bool {
        match i.checked_sub(1).map(|k| &self.toks[k].tok) {
            None => true,
            Some(Tok::Punct('>')) => self.before(i, 2, '='),
            Some(Tok::Punct(c)) => matches!(c, '(' | ',' | '=' | '{' | '}' | ';' | '[' | ':' | '&'),
            Some(Tok::Word(w)) => matches!(w.as_str(), "move" | "return" | "else" | "in" | "async" | "static" | "break"),
            _ => false,
        }
    }
}

fn lower(c: char) -> bool {
    c == '_' || c.is_alphabetic() && !c.is_uppercase()
}

#[derive(Clone, Copy, PartialEq)]
enum Block {
    Plain,
    /// Thân của `mod x { … }`, hay cả file.
    Module,
    /// `impl`, `trait`: `fn open(&self)` trong đó chỉ gọi được qua `self.` hay `Self::`.
    Members,
    /// `extern "C" { }`: hàm khai trong đó là của khối ngoài.
    Extern,
    Enum,
    /// `struct S { … }`.
    Fields,
}

/// `{LIMIT}`, `{:>width$}` trong chuỗi định dạng.
fn formatted(text: &str) -> Vec<&str> {
    let name = |s: &str| s.starts_with(|c: char| c == '_' || c.is_alphabetic()) && s.chars().all(|c| c == '_' || c.is_alphanumeric());
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        rest = &rest[at + 1..];
        // `\u{feff}`.
        if text[..text.len() - rest.len() - 1].ends_with("\\u") {
            continue;
        }
        if let Some(after) = rest.strip_prefix('{') {
            rest = after;
            continue;
        }
        let Some(end) = rest.find('}') else { break };
        let (arg, spec) = rest[..end].split_once(':').unwrap_or((&rest[..end], ""));
        let sizes = spec.split('$').rev().skip(1).filter_map(|s| s.rsplit(|c: char| c != '_' && !c.is_alphanumeric()).next());
        // `{:0W$}`: số 0 là cờ đệm.
        let sizes = sizes.map(|s| s.trim_start_matches(|c: char| c.is_ascii_digit()));
        out.extend(std::iter::once(arg.trim()).chain(sizes).filter(|s| name(s)));
        rest = &rest[end + 1..];
    }
    out
}

/// Tên mà thuộc tính ở `from..to` dùng: macro trong `derive(…)` ở mọi độ sâu, và chính nó, trừ
/// khi nó là thuộc tính phụ của một `derive` (`#[error("…")]`).
///
/// `parameter`: nó đứng trước tham số của một hàm. Kèm các tên trong giá trị của tham số:
/// `#[arg(default_value_t = PORT)]`.
///
/// `around`: `{` của struct hay biến thể mà trường mang thuộc tính này nằm trong.
fn attribute<'a>(code: &Code<'a>, (from, to): (usize, usize), helper: bool, parameter: bool, around: Option<usize>, known: &mut Fields<'a>) -> Vec<(usize, &'a str, Kind)> {
    let mut out = Vec::new();
    // Phần sau điều kiện của `cfg_attr(x, a, b)` cũng là thuộc tính.
    let mut heads = vec![from];
    if code.word(from) == Some("cfg_attr") {
        let mut k = from + 2;
        while let Some(comma) = code.seek(k, MAX_PATTERN, |k| k + 1 >= to || code.is(k, ',')).filter(|k| code.is(*k, ',')) {
            heads.push(comma + 1);
            k = comma + 1;
        }
    }
    let mut derived = 0;
    for k in from..to.min(from + MAX_PATTERN) {
        let Some(w) = code.word(k).filter(|w| !w.contains("::")) else { continue };
        if w == "derive" && code.is(k + 1, '(') {
            derived = code.ends[k + 1];
        } else if (k < derived || !helper && heads.contains(&k)) && !BUILTIN.contains(&w) && !code.before(k, 1, ':') && !code.is(k + 1, ':') {
            out.push((k, w, Kind::Attribute));
        }
    }
    for &head in &heads {
        if code.word(head).is_none_or(|w| BUILTIN.contains(&w)) {
            continue;
        }
        let end = code.seek(head, MAX_PATTERN, |k| k >= to || head > from && code.is(k, ',')).unwrap_or(to);
        // Tham số của các thuộc tính này toàn là biểu thức, còn của `wasm_bindgen` thì là nhãn.
        // `case::ten(…)` là một `case` có tên.
        let of = |names: &[&str]| code.word(head).is_some_and(|w| w.split("::").any(|s| names.contains(&s)));
        let cases = of(&["case", "values", "test_case"]);
        let labels = of(&["wasm_bindgen"]);
        // `#[arg(long)]` là tùy chọn. Thuộc tính lạ thì không biết: `#[x(open)]` cứ tính là tên,
        // vì tên đó còn phải có thật ở gốc crate mới thành phụ thuộc.
        let options = of(OPTIONS) && !(parameter && of(&["from"]));
        let mut value = if options { 0 } else { end };
        // Trường của `struct S { … }` hay biến thể ngay sau: `#[display("{}", name)]` nói tới nó.
        let mut owner: Option<Option<usize>> = None;
        let mut field = |name: &str| {
            let open = *owner.get_or_insert_with(|| around.or_else(|| code.fields_after(to + 1)));
            open.is_some_and(|open| known.entry(open).or_insert_with(|| code.fields(open)).contains(name))
        };
        let mut texts = (0, 0);
        let mut params = (0, 0);
        // Biến của closure, và chỗ hết closure đó.
        let mut own: HashSet<&str> = HashSet::new();
        let mut closed = 0;
        let mut calls = 0;
        for k in head..end.min(head + MAX_PATTERN) {
            if code.assigns(k) && k >= value {
                value = code.expression(k + 1, end);
            }
            if k >= closed {
                own.clear();
            }
            if code.is(k, '|') && k >= params.1 && code.closure(k) {
                params = (k, code.seek(k + 1, MAX_PATTERN, |k| k >= end || code.is(k, '|')).unwrap_or(end));
                closed = closed.max(code.expression(params.1 + 1, end));
                own.extend(code.pattern(k + 1, params.1).into_iter().map(|p| p.1));
            }
            let Some(w) = code.word(k).filter(|w| !own.contains(w)) else { continue };
            if k == head && !matches!(w, "error" | "display" | "debug") {
                continue;
            }
            if labels && code.word_before(k, 2) != Some("extends") {
                continue;
            }
            let first = w.split("::").next().unwrap_or(w);
            let upper = first.starts_with(char::is_uppercase);
            // `#[error("{}", name(.0))]`, `#[snafu(display("{}", name(id)))]`: sau chuỗi là biểu thức.
            let text = matches!(code.toks.get(k + 2).map(|t| &t.tok), Some(Tok::Str(_))) && (code.is(k + 3, ',') || code.is(k + 3, ')'));
            if text && code.is(k + 1, '(') && matches!(w, "error" | "display" | "debug") {
                texts = (k + 2, code.ends[k + 1].min(end));
                if let Tok::Str(text) = &code.toks[k + 2].tok {
                    // `{x}` là trường, tham số `x = …`, hay hằng có sẵn.
                    let given: HashSet<&str> = (k + 3..texts.1).filter(|&k| code.assigns(k + 1)).filter_map(|k| code.word(k)).collect();
                    for name in formatted(text).into_iter().filter(|n| !KEYWORDS.contains(n)) {
                        if !given.contains(name) && !field(name) {
                            out.push((k + 2, name, Kind::Value));
                        }
                    }
                }
                value = value.max(texts.1);
                continue;
            }
            if matches!(w, "value_parser" | "custom" | "method" | "assert" | "map" | "try_map") && code.is(k + 1, '(')
                // `source(from(Conn, open))`.
                || w == "from" && code.is(k + 1, '(') && code.seek(k + 2, MAX_PATTERN, |k| k >= end || code.is(k, ',') || code.is(k, ')')).is_some_and(|k| code.is(k, ','))
            {
                value = value.max(code.ends[k + 1].min(end));
                continue;
            }
            // `make()`: tùy chọn của thuộc tính thì không viết ngoặc rỗng. Trong `br(if(…))`,
            // `br(args(…))` thì là biểu thức.
            let call = code.is(k + 1, '(') && (code.is(k + 2, ')') || k < calls);
            if matches!(w, "if" | "args" | "calc" | "pre_assert") && code.is(k + 1, '(') {
                calls = calls.max(code.ends[k + 1].min(end));
            }
            if w == first && code.is(k + 1, '!') && !code.is(k + 2, '=') {
                out.push((k, w, Kind::Macro));
                continue;
            }
            let named = (k < value || call) && w == first && !code.assigns(k + 1) && !code.is(k + 1, '!') && !code.colon(k + 1);
            if (upper && !code.assigns(k + 1) || named && !KEYWORDS.contains(&w)) && k >= params.1 && !code.before(k, 1, '.') && !(code.before(k, 1, ':') && code.before(k, 2, ':')) {
                let inside = texts.0 < k && k < texts.1 && !code.is(k + 1, '(');
                if inside && field(first) {
                    continue;
                }
                // Tham số của hàm ngay sau che được `x = user`, không che được `user()` hay `case(user)`.
                let kind = match () {
                    _ if w != first => Kind::Type,
                    _ if cases || code.is(k + 1, '(') => Kind::Value,
                    _ => Kind::Either,
                };
                out.push((k, first, kind));
            }
        }
    }
    out
}

/// Các tên trần của file, trừ chỗ mà tên là của chính file: item và `use` trong thân hàm, tham số
/// kiểu, biến, tham số của hàm. Item và `use` ở tầng module thì không xét ở đây, vì chúng còn tùy
/// `cfg` và macro.
///
/// `binds`: macro đặt tên biến theo tham số, xem [`MacroDef::variables_set`].
pub fn bare_names<'a>(toks: &'a [Token], binds: &HashMap<String, Vec<Rc<MacroDef>>>) -> Names<'a> {
    /// Module lồng sâu hơn thế này thì tính là của module ở tầng này; rustc cũng dừng ở 128.
    const MAX_DEPTH: usize = 128;
    let code = Code::new(toks);
    let whole = (0, toks.len());
    let mut names = Names { modules: vec![Rc::default()], ..Names::default() };
    // Khối đang mở: chỗ mở, chỗ hết, loại, và nó có phải thân của một module không.
    let mut blocks: Vec<(usize, usize, Block)> = vec![(0, toks.len(), Block::Module)];
    // Mọi loại ngoặc đang mở.
    let mut groups: Vec<(usize, usize)> = vec![whole];
    // Module đang đứng: số thứ tự, chỗ hết.
    let mut modules: Vec<(usize, usize)> = vec![whole];
    let mut found: Vec<Bare> = Vec::new();
    let mut hidden = Shadows { limit: toks.len().saturating_mul(8), ..Shadows::default() };
    // Chỗ mà một mẫu đặt tên mới: không phải chỗ dùng.
    let mut binders: HashSet<usize> = HashSet::new();
    let constant = |at: usize, name: &'a str, module| Bare { at, name, line: toks[at].line, module, kind: Kind::Constant, only: None };
    // Mẫu lồng trong mẫu: mỗi chỗ chỉ xét một lần.
    let mut tried: HashSet<usize> = HashSet::new();
    let mut fields: Fields = HashMap::new();
    // Ngoặc nhọn của `fn f<…>`, `impl<…>`, `for<…>`: tên đầu mỗi mục là tham số. Kèm số ngoặc
    // khác đang mở, vì dấu phẩy trong `Fn(u8, T)` không ngăn hai tham số.
    let mut generics = (0usize, 0usize);
    let mut head = (0, 0);
    let mut head_start = 0;
    let mut kind = Block::Plain;
    // Nhánh `match` gần nhất của mỗi ngoặc: chỗ hết của nó.
    let mut arms: HashMap<usize, usize> = HashMap::new();
    // Ngay sau các thuộc tính có `derive`.
    let mut derived = usize::MAX;
    // Tới token này thì là chỗ của kiểu: sau `:` của `let`, `const`, tham số closure.
    let mut typed = (0, 0);
    // Ngoặc bọc câu `let` đang đọc.
    let mut valued = usize::MAX;
    let mut closure_types: Vec<(usize, usize)> = Vec::new();
    // Loạt thuộc tính liền nhau gần nhất: chỗ đầu, ngay sau chỗ cuối.
    let mut attributes = (0, 0);
    // Trong `f::<…>`.
    let mut turbo = (0, 0);
    // `[` đang mở mà đã qua dấu `;`: `[u8; N]`.
    let mut sized: HashSet<usize> = HashSet::new();
    let mut fuel = MACRO_FUEL;
    // Khối trong thân hàm có `use …::*`.
    let mut globbed: Vec<(usize, usize)> = Vec::new();
    let mut skip = 0;
    for i in 0..toks.len() {
        while blocks.last().is_some_and(|b| i >= b.1) && blocks.len() > 1 {
            blocks.pop();
        }
        while groups.last().is_some_and(|g| i >= g.1) && groups.len() > 1 {
            groups.pop();
        }
        while modules.last().is_some_and(|m| i >= m.1) && modules.len() > 1 {
            modules.pop();
        }
        if i < skip {
            continue;
        }
        let module = modules.last().map_or(0, |m| m.0);
        let (from, to, block) = blocks.last().copied().unwrap_or((0, toks.len(), Block::Module));
        let group = groups.last().copied().unwrap_or(whole);
        if code.is(i, '#') && (code.is(i + 1, '[') || code.is(i + 1, '!') && code.is(i + 2, '[')) {
            let open = if code.is(i + 1, '[') { i + 1 } else { i + 2 };
            // Trường và biến thể không nhận macro thuộc tính. Sau `derive` của gói ngoài thì
            // `#[error("…")]` coi là của nó, còn `#[deco]` thì không.
            let after = i == derived;
            let inner = open + 1..code.ends[open].min(open + MAX_PATTERN);
            let foreign = |k: usize| code.word(k).is_some_and(|w| w.contains("::") || w != "derive" && !DERIVES.contains(&w));
            let derives = inner.clone().any(|k| {
                code.word(k) == Some("derive") && code.is(k + 1, '(') && (k + 2..code.ends[k + 1].min(k + MAX_PATTERN)).any(foreign)
            });
            if after || derives {
                derived = code.ends[open] + 1;
            }
            if i != attributes.1 {
                attributes.0 = i;
            }
            attributes.1 = code.ends[open] + 1;
            let helper = matches!(block, Block::Enum | Block::Fields) || i < head.0 || after && inner.len() > 1;
            let around = Some(group.0).filter(|k| block == Block::Fields && code.is(*k, '{'));
            for (at, name, kind) in attribute(&code, (open + 1, code.ends[open]), helper, i < head.0, around, &mut fields) {
                found.push(Bare { at, name, line: toks[at].line, module, kind, only: None });
            }
            skip = code.ends[open] + 1;
            continue;
        }
        if code.ends[i] > 0 {
            groups.push((i, code.ends[i]));
        }
        if let Tok::Str(text) = &toks[i].tok {
            let call = if code.before(group.0, 1, '!') { code.word_before(group.0, 2) } else { None };
            if call.is_some_and(|call| code.format_at(call, group.0, i)) {
                for name in formatted(text) {
                    found.push(Bare { at: i, name, line: toks[i].line, module, kind: Kind::Value, only: None });
                }
            }
            continue;
        }
        if code.is(i, ';') && code.is(group.0, '[') {
            sized.insert(group.0);
        }
        if code.is(i, '<') && code.before(i, 1, ':') && i >= turbo.1 {
            turbo = (i, code.angles(i));
        }
        if code.is(i, '{') {
            let foreign = code.word_before(i, 1) == Some("extern")
                || code.word_before(i, 2) == Some("extern") && matches!(toks[i - 1].tok, Tok::Str(_));
            let name = code.word_before(i, 1).filter(|_| code.word_before(i, 2) == Some("mod"));
            // `wrap! { use crate::*; }` không phải một khối: tên trong đó là của chỗ gọi.
            let wrapped = code.before(i, 1, '!');
            let this = match name {
                Some(_) => Block::Module,
                None if wrapped => block,
                None if foreign => Block::Extern,
                None if i == head.0 => kind,
                // `enum E { A { x: T } }`, không phải `A = unsafe { … }`.
                None if block == Block::Enum
                    && group.0 == from
                    && code.word_before(i, 1).is_some()
                    && [',', '{', ']'].iter().any(|c| code.before(i, 2, *c)) =>
                {
                    Block::Fields
                }
                None => Block::Plain,
            };
            blocks.push(if wrapped { (from, to, this) } else { (i, code.ends[i], this) });
            if let Some(name) = name {
                let outer = Rc::clone(&names.modules[module]);
                if outer.len() < MAX_DEPTH {
                    let mut path = Vec::clone(&outer);
                    path.push(name.to_string());
                    names.modules.push(Rc::new(path));
                }
                modules.push((names.modules.len() - 1, code.ends[i]));
            }
        } else if code.is(i, '<') {
            let opens = matches!(code.word_before(i, 1), Some("impl" | "for"))
                || matches!(code.word_before(i, 2), Some("fn" | "struct" | "enum" | "union" | "trait" | "type"));
            if generics.0 > 0 {
                generics.0 += 1;
            } else if opens {
                generics = (1, groups.len());
            }
        } else if code.is(i, '>') && !code.before(i, 1, '-') && !code.before(i, 1, '=') {
            generics.0 = generics.0.saturating_sub(1);
        } else if code.is(i, '=') && code.is(i + 1, '>') {
            let last = arms.get(&group.0).copied().unwrap_or(if groups.len() > 1 { group.0 + 1 } else { 0 });
            let start = last + usize::from(code.is(last, ','));
            if start < i {
                // `select! { x = rx => … }`: chỉ `x` là mẫu; `1..=n` thì cả câu.
                let bound = |k: usize| code.assigns(k) && !code.before(k, 1, '.');
                let end = code.seek(start, MAX_PATTERN, |k| k >= i || code.word(k) == Some("if") || bound(k)).unwrap_or(i);
                let close = code.arm_end(i + 2, group.1);
                arms.insert(group.0, close);
                let names = code.pattern(start, end);
                found.extend(code.constants(start, names.clone()).into_iter().filter(|n| tried.insert(n.0)).map(|(at, name)| constant(at, name, module)));
                for (at, name) in names {
                    binders.insert(at);
                    hidden.add(name, module, &[Value], (start, close));
                }
            }
        } else if code.is(i, '|')
            && !code.is(i + 1, '|')
            && code.closure(i)
            && let Some(end) = code.seek(i + 1, MAX_PATTERN, |k| k >= group.1 || code.is(k, '|'))
            && code.is(end, '|')
        {
            let close = code.expression(end + 1, group.1);
            let mut from = i + 1;
            closure_types.clear();
            while from < end {
                let stop = code.seek(from, MAX_PATTERN, |k| k >= end || code.is(k, ',') || code.colon(k)).unwrap_or(end);
                for (at, name) in code.pattern(from, stop) {
                    binders.insert(at);
                    hidden.add(name, module, &[Value], (i, close));
                }
                from = code.seek(stop, MAX_PATTERN, |k| k >= end || code.is(k, ',')).unwrap_or(end) + 1;
                if code.colon(stop) {
                    closure_types.push((stop, from));
                }
            }
        }
        if code.is(i, ';') {
            valued = usize::MAX;
        }
        let Some(w) = code.word(i) else { continue };
        let item_here = i >= head.0;
        match w {
            "fn" | "struct" | "enum" | "union" | "trait" | "type" | "impl"
                if item_here && !code.before(i, 1, '.') && !code.plain(i) && (w == "impl" || code.word(i + 1).is_some()) =>
            {
                head = code.item(i);
                head_start = i;
                generics = (0, 0);
                kind = match w {
                    "impl" | "trait" => Block::Members,
                    "enum" => Block::Enum,
                    "struct" | "union" => Block::Fields,
                    _ => Block::Plain,
                };
            }
            // `impl Iterator + use<'a>` không phải câu `use`.
            // Còn `r#use: u8` là một trường.
            "use" if !code.before(i, 1, '.')
                && !code.plain(i)
                && (code.word(i + 1).is_some() || code.is(i + 1, '{') || code.is(i + 1, ':') && code.is(i + 2, ':')) =>
            {
                let end = (i..toks.len()).find(|&k| code.is(k, ';')).unwrap_or(toks.len());
                if block != Block::Module {
                    names.blocks.insert(i, (from, to));
                    if (i..end).any(|k| code.is(k, '*')) {
                        globbed.push((from, to));
                    }
                    for k in (i + 1..end).filter(|&k| [',', '}', ';'].iter().any(|c| code.is(k + 1, *c))) {
                        let name = code.word(k).and_then(|w| w.rsplit("::").next());
                        // `a::b::{self}` đặt tên `b`.
                        let name = match name {
                            Some("self") => (i + 1..k).rev().take(MAX_PATTERN).find(|&o| code.is(o, '{')).and_then(|o| code.word_before(o, 3)).and_then(|w| w.rsplit("::").next()),
                            name => name,
                        };
                        if let Some(name) = name {
                            hidden.add(name, module, &[Type, Value, Space::Fixed, Space::Macro], (from + 1, to));
                        }
                    }
                }
                skip = end;
                continue;
            }
            // `let (a, Some(b)) = …;` có hiệu lực sau dấu `;`; `if let` thì trong khối của nó, và
            // ở các vế sau `&&`.
            "let" => {
                let end = code.seek(i + 1, MAX_PATTERN, |k| k >= group.1 || code.is(k, '=') || code.is(k, ';') || code.colon(k));
                let end = end.unwrap_or(i + 1);
                if code.colon(end) {
                    typed = (end, code.seek(end, MAX_BODY, |k| k >= group.1 || code.assigns(k) || code.is(k, ';')).unwrap_or(end));
                }
                valued = group.0;
                let tested = matches!(code.word_before(i, 1), Some("if" | "while")) || code.before(i, 1, '&') || code.before(i, 1, '|');
                let (start, close) = if tested {
                    let body = code.body(end + 1, group.1).unwrap_or(end);
                    let chain = code.seek(end + 2, MAX_BODY, |k| k >= body || code.is(k, '&') && code.is(k + 1, '&')).unwrap_or(body);
                    let close = match () {
                        _ if code.is(body, '{') => code.ends[body],
                        _ if code.is(body, '=') => code.arm_end(body + 2, group.1),
                        _ => group.1,
                    };
                    (chain, close)
                } else {
                    (code.seek(end, MAX_BODY, |k| k >= group.1 || code.is(k, ';')).unwrap_or(end), group.1)
                };
                let names = code.pattern(i + 1, end);
                if tested {
                    found.extend(code.constants(i + 1, names.clone()).into_iter().filter(|n| tried.insert(n.0)).map(|(at, name)| constant(at, name, module)));
                }
                for (at, name) in names {
                    binders.insert(at);
                    hidden.add(name, module, &[Value], (start, close));
                }
            }
            "for" => {
                let end = code.seek(i + 1, MAX_PATTERN, |k| k >= group.1 || code.word(k) == Some("in") || code.is(k, '{') || code.is(k, ';'));
                if let Some(end) = end.filter(|k| code.word(*k) == Some("in")) {
                    let start = code.body(end + 1, group.1).unwrap_or(end);
                    let close = if code.is(start, '{') { code.ends[start] } else { group.1 };
                    for (at, name) in code.pattern(i + 1, end) {
                        binders.insert(at);
                        hidden.add(name, module, &[Value], (start, close));
                    }
                }
            }
            // `type A = T;`.
            "type" if code.word(i + 1).is_some() => {
                typed = (i + 1, code.seek(i + 1, MAX_BODY, |k| k >= group.1 || code.is(k, ';')).unwrap_or(i + 1));
            }
            "const" | "static" => {
                let colon = i + if code.word(i + 1) == Some("mut") { 3 } else { 2 };
                if code.colon(colon) {
                    typed = (colon, code.seek(colon, MAX_BODY, |k| k >= group.1 || code.assigns(k) || code.is(k, ';')).unwrap_or(colon));
                }
            }
            "matches" if code.is(i + 1, '!') && code.ends.get(i + 2).is_some_and(|e| *e > 0) => {
                let close = code.ends[i + 2];
                if let Some(comma) = code.seek(i + 3, MAX_BODY, |k| k >= close || code.is(k, ',')) {
                    let end = code.seek(comma, MAX_PATTERN, |k| k >= close || code.word(k) == Some("if")).unwrap_or(close);
                    let names = code.pattern(comma, end);
                    found.extend(code.constants(comma, names.clone()).into_iter().filter(|n| tried.insert(n.0)).map(|(at, name)| constant(at, name, module)));
                    for (at, name) in names {
                        binders.insert(at);
                        hidden.add(name, module, &[Value], (comma, close));
                    }
                }
            }
            "macro_rules" if code.is(i + 1, '!') => {
                if let Some(name) = code.word(i + 2) {
                    binders.insert(i + 2);
                    hidden.add(name, module, &[Space::Macro], (i, to));
                }
            }
            _ => {}
        }
        if w == "fn" && item_here && code.word(i + 1).is_some() {
            let mut own = HashSet::new();
            for (at, name) in code.parameters(i) {
                binders.insert(at);
                hidden.add(name, module, &[Value], head);
                own.insert(name);
            }
            // `#[instrument(fields(user = user))]` nói tới tham số của hàm ngay sau nó.
            let near = i - attributes.1 <= MAX_QUALIFIERS && !(attributes.1..i).any(|k| [';', '{', '}'].iter().any(|c| code.is(k, *c)));
            if attributes.1 > 0 && near {
                let before = found.iter().rev().skip_while(|b| b.at >= attributes.1).take_while(|b| b.at >= attributes.0);
                binders.extend(before.filter(|b| b.kind == Kind::Either && own.contains(b.name)).map(|b| b.at));
            }
        }
        if code.is(i + 1, '!')
            && let Some(bound) = binds.get(w)
            && let Some(&end) = code.ends.get(i + 2).filter(|e| **e > 0)
        {
            for def in bound.iter().filter(|_| end - i <= MAX_ARGS) {
                for (k, again) in def.variables_set(&toks[i + 3..end], &mut fuel).unwrap_or_default() {
                    let Some(name) = code.word(i + 3 + k) else { continue };
                    if !again {
                        binders.insert(i + 3 + k);
                    }
                    hidden.add(name, module, &[Value], (end, to));
                }
            }
        }
        let (first, path) = w.split_once("::").map_or((w, false), |(first, _)| (first, true));
        let member = code.before(i, 1, '.') && !code.before(i, 2, '.');
        if first.is_empty() || !code.plain(i) || member || code.before(i, 1, '$') || code.before(i, 1, ':') && code.before(i, 2, ':') {
            continue;
        }
        let upper = first.starts_with(char::is_uppercase);
        if !upper && !first.starts_with(lower) {
            continue;
        }
        let kept = match code.word_before(i, 1) {
            Some("mut") => code.word_before(i, 2).filter(|w| *w == "static"),
            // `*const T`.
            Some("const") if code.before(i, 2, '*') || code.word_before(i, 2) == Some("raw") => None,
            kept => kept,
        };
        let made: Option<&[Space]> = match kept {
            _ if path => None,
            // `asm!("{}", const LIMIT)` không khai gì.
            Some("const") if !code.colon(i + 1) => None,
            Some("fn" | "const" | "static") => Some(&[Value, Space::Fixed]),
            Some("enum" | "union" | "trait" | "type" | "mod") => Some(&[Type]),
            Some("struct") if code.is(head.0, '{') => Some(&[Type]),
            Some("struct") => Some(&[Type, Value]),
            _ => None,
        };
        let variant = block == Block::Enum && group.0 == from && [',', '{', ']'].iter().any(|c| code.before(i, 1, *c));
        let param = generics == (1, groups.len()) && !path && (code.before(i, 1, '<') || code.before(i, 1, ',') || kept == Some("const"));
        let called = code.is(i + 1, '!') && !code.is(i + 2, '=');
        let turbofish = turbo.0 < i && i < turbo.1 && !(group.0 > turbo.0 && code.is(group.0, '{'));
        let kind = match () {
            _ if param => {
                // `for<T>` thì không có phần thân riêng, tính cả khối cũng không sao.
                let spaces: &[Space] = if kept == Some("const") { &[Type, Value] } else { &[Type] };
                // `fn g<I: Iterator<Item = T>, T>`: thấy cả ở trước chỗ khai.
                hidden.add(first, module, spaces, if i < head.0 { (head_start, head.1) } else { (i, to) });
                continue;
            }
            _ if made.is_some() => {
                let outer = blocks.len().checked_sub(2).map(|k| blocks[k]);
                let (from, to, block) = if block == Block::Extern { outer.unwrap_or((from, to, block)) } else { (from, to, block) };
                let made = made.unwrap_or_default();
                match block {
                    Block::Members => {}
                    Block::Module if made == [Type] => {
                        names.types.insert((module, first));
                    }
                    Block::Module => {}
                    // Từ sau `{`: tham số của hàm thì tính từ chính `{`, tức là ở khối ngoài.
                    _ => hidden.add(first, module, made, (from + 1, to)),
                }
                continue;
            }
            // `Iterator<Item = u8>`; `where T: Clone, Conn: From<T>` thì không phải.
            _ if upper
                && !path
                && (code.assigns(i + 1) || code.colon(i + 1))
                && (code.before(i, 1, '<') || code.before(i, 1, ',') && code.in_angles(i - 1)) =>
            {
                continue;
            }
            // Biến thể của `enum`, tên trường, đường dẫn viết đủ.
            _ if variant || !upper && (path || code.colon(i + 1)) => continue,
            _ if called && path => continue,
            _ if called => Kind::Macro,
            // `f!("{n}", n = 1)`: tên tham số, chỉ có nghĩa trong lời gọi đó.
            _ if !upper && code.assigns(i + 1) && (code.before(i, 1, '(') || code.before(i, 1, ',')) => {
                hidden.add(first, module, &[Value], group);
                continue;
            }
            _ if path => Kind::Type,
            // `[u8; LIMIT]`; dấu chấm phẩy của câu lệnh thì ở ngay trong `{`.
            _ if code.is(i + 1, '(') || sized.contains(&group.0) && !turbofish => Kind::Value,
            // `Red as u8`; `<T as Trait>::f` thì là kiểu.
            _ if code.word(i + 1) == Some("as") && kept != Some("crate") && !code.qualified(i) => Kind::Value,
            // `stat: *mut stat`: kiểu, dù có tham số cùng tên.
            _ if i < head.0 && block != Block::Enum
                || block == Block::Fields
                || block == Block::Enum && !code.before(i, 1, '=')
                || typed.0 < i && i < typed.1
                || closure_types.iter().any(|(from, to)| *from < i && i < *to)
                || code.before(i, 1, '>') && code.before(i, 2, '-')
                || turbofish
                || code.qualified(i)
                || matches!(code.word_before(i, 1), Some("as" | "dyn" | "impl"))
                || matches!(code.word_before(i, 1), Some("mut" | "const")) && code.before(i, 2, '*') =>
            {
                Kind::Type
            }
            // `Conn { a: 1 }`, `Conn { a, b }`.
            _ if code.is(i + 1, '{') && code.word(i + 2).is_some() && (code.colon(i + 3) || code.is(i + 3, ',')) => Kind::Literal,
            // `let Conn { a } = …`, `Conn { .. } => …`.
            _ if code.is(i + 1, '{') && code.is(code.ends[i + 1] + 1, '=') && !code.is(code.ends[i + 1] + 2, '=') => Kind::Literal,
            _ if upper && code.shorthand(i) => Kind::Literal,
            // `let f = stat;`: một giá trị.
            _ if valued == group.0 && code.assigns(i.wrapping_sub(1)) && (code.is(i + 1, ';') || code.word(i + 1) == Some("else")) => Kind::Value,
            _ => Kind::Either,
        };
        found.push(Bare { at: i, name: first, line: toks[i].line, module, kind, only: None });
    }
    hidden.close();
    globbed.sort_unstable();
    let mut steps = MACRO_FUEL;
    let mut opened: Vec<(usize, usize)> = Vec::new();
    let mut next = globbed.iter().peekable();
    let mut again: Vec<Bare> = Vec::new();
    found.sort_by_key(|b| b.at);
    found.retain_mut(|b| {
        while let Some(&block) = next.next_if(|g| g.0 <= b.at) {
            opened.push(block);
        }
        while opened.last().is_some_and(|g| g.1 <= b.at) {
            opened.pop();
        }
        if b.kind != Kind::Constant && binders.contains(&b.at) {
            return false;
        }
        if hidden.hides(b.name, b.module, b.kind.spaces(), b.at) {
            // Khối ngoài cùng có glob mà vẫn ở trong chỗ bị che.
            let k = opened.partition_point(|g| hidden.hides_since(b, b.kind.spaces(), g.0, &mut steps));
            b.only = opened.get(k).map(|g| g.0);
            if b.only.is_none() {
                return false;
            }
        }
        let (other, left) = match b.kind {
            Kind::Either => (Type, Kind::Untyped),
            Kind::Type => (Value, Kind::Unvalued),
            _ => return true,
        };
        if hidden.hides(b.name, b.module, &[other], b.at) {
            // Glob ở khối trong thì vẫn cho được cả hai loại.
            let k = opened.partition_point(|g| hidden.hides_since(b, &[other], g.0, &mut steps));
            if let Some(g) = opened.get(k) {
                again.push(Bare { only: b.only.max(Some(g.0)), ..*b });
            }
            b.kind = left;
        }
        true
    });
    found.extend(again);
    found.sort_by_key(|b| b.at);
    names.all = found;
    names
}
