//! Lexer dùng chung cho mọi ngôn ngữ.
//!
//! Việc khó khi trích import không phải là tìm từ khoá, mà là **không tìm thấy
//! nó ở chỗ không nên tìm**: trong chú thích, trong chuỗi, trong regex. Phần đó
//! giống nhau giữa các ngôn ngữ, chỉ khác cú pháp, nên viết một lần rồi cấu
//! hình cho từng ngôn ngữ.
//!
//! Đổi lại, lexer này không hiểu ngữ pháp. Nó cho ra dòng token thô — từ,
//! chuỗi, dấu — và mỗi ngôn ngữ tự khớp khuôn mẫu import trên dòng đó.

use std::collections::HashSet;

mod js;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    Word(String),
    Str(String),
    /// Template của JavaScript. Mỗi chỗ nội suy `${...}` thành một `\0`: phần
    /// chữ quanh nó vẫn đọc được (`http://payment:80`), còn tên ghép lúc chạy
    /// (`api-${env}`) thì không thành tên nào. Tách khỏi `Str` để bộ dò import
    /// không coi `` require(`x${y}`) `` là đường dẫn.
    Template(String),
    /// Chuỗi ba nháy của Python. Tách khỏi `Str`: docstring hay nhắc tên bảng,
    /// URL mà không phải mã; ai cần thì tự xét chỗ nó đứng.
    Triple(String),
    /// `#define TÊN "giá trị"` của C/C++: chỉ thị còn lại bị bỏ qua cả dòng.
    Define(String, String),
    /// `<stdio.h>` trong chỉ thị `#include` của C/C++.
    SystemStr(String),
    /// `'x'` hay lifetime `'a` của Rust, kèm dấu nháy; chỉ có khi [`CharLit::Kept`].
    Quote(String),
    Punct(char),
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
}

/// Cách một ngôn ngữ viết char literal. Quan trọng vì `'` vừa có thể mở char
/// literal vừa có thể mở chuỗi, và trong Rust còn là lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharLit {
    /// `'` mở chuỗi, như Python và JavaScript.
    AsString,
    /// `'a'`, `'\n'` — luôn đóng lại.
    Quoted,
    /// Như trên nhưng `'a` không đóng là lifetime, không phải chuỗi.
    QuotedOrLifetime,
    /// Như trên, và giữ cả hai làm token: macro khớp theo chúng.
    Kept,
}

/// Dấu backtick nghĩa là gì.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backtick {
    /// Không nghĩa gì: Python, C, Rust. Coi nó là mở chuỗi thì một dấu lạc
    /// nuốt cả phần sau của file.
    Punct,
    /// Template của JavaScript: có ký tự thoát và nội suy `${...}`.
    Template,
    /// Chuỗi thô của Go: không thoát, không nội suy, đóng ở backtick kế tiếp.
    Raw,
}

#[derive(Debug, Clone)]
pub struct LexConfig {
    pub line_comments: &'static [&'static str],
    pub block_comment: Option<(&'static str, &'static str)>,
    /// Rust cho phép `/* /* */ */`.
    pub nested_block_comment: bool,
    /// Python `'''` và `"""`.
    pub triple_quoted: bool,
    /// Rust `r#"..."#`.
    pub raw_hash_strings: bool,
    /// Giữ `r#` trước tên trùng từ khóa: `r#match(1)` là một lời gọi hàm.
    pub raw_names: bool,
    pub char_literals: CharLit,
    /// Chỉ JavaScript và TypeScript.
    pub regex_literals: bool,
    /// `<p>it's</p>` là JSX: chữ giữa hai thẻ không phải mã.
    pub jsx: bool,
    /// Gộp `a.b.c` hoặc `a::b::c` thành một từ, để đường dẫn module không bị
    /// vỡ thành nhiều token.
    pub path_separator: Option<&'static str>,
    /// Nhận `#include "x"` và `#include <x>` của C/C++.
    pub preprocessor_includes: bool,
    /// Chuỗi trong nháy kép được bắc qua dòng mà không cần `\`. Chỉ Rust.
    pub multiline_strings: bool,
    /// `1'000'000`, `0xFFFF'FFFF` của C++14 và C23: `'` giữa các chữ số là
    /// dấu phân cách, không mở char literal.
    pub digit_separators: bool,
    /// Chuỗi thô C++11 `R"delim(...)delim"`.
    pub cpp_raw_strings: bool,
    pub backtick: Backtick,
    /// f-string và t-string của Python: `{...}` bên trong là mã.
    pub fstrings: bool,
    /// CR đứng riêng là hết dòng: Python, ECMAScript, Java, GCC. Go và Rust
    /// thì không (CR thô hợp lệ trong rune `'\r'` của Go).
    pub cr_line_breaks: bool,
    /// U+2028, U+2029 kết thúc chú thích `//`, như ECMAScript. Trong chuỗi thì
    /// chúng hợp lệ (ES2019), nên không đổi thành `\n`.
    pub unicode_line_breaks: bool,
}

impl LexConfig {
    pub const fn base() -> Self {
        LexConfig {
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            nested_block_comment: false,
            triple_quoted: false,
            raw_hash_strings: false,
            raw_names: false,
            char_literals: CharLit::Quoted,
            regex_literals: false,
            jsx: false,
            path_separator: None,
            preprocessor_includes: false,
            multiline_strings: false,
            digit_separators: false,
            cpp_raw_strings: false,
            backtick: Backtick::Punct,
            fstrings: false,
            cr_line_breaks: false,
            unicode_line_breaks: false,
        }
    }
}

/// Từ khóa Rust ở mọi edition. `async`, `dyn` là tên thường ở edition 2015, nên không kể.
const RUST_KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "else", "enum", "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match",
    "mod", "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "type", "unsafe", "use", "where", "while",
    "yield",
];

/// Trường f-string lồng nhau tối đa; Python thật hiếm khi quá vài tầng.
const MAX_FSTRING_DEPTH: usize = 32;

/// Sau các từ khoá này, `/` chắc chắn mở đầu regex chứ không phải phép chia.
const REGEX_AFTER_WORD: &[&str] = &[
    "return", "typeof", "case", "in", "of", "new", "delete", "void", "throw", "yield", "do",
    "else", "await",
];

/// Sau các từ này (cùng [`REGEX_AFTER_WORD`]), một dấu nháy viết liền vẫn mở
/// chuỗi: `from'./z'` của mã đã nén. Sau từ khác thì đó là chữ: `it's`.
const STRING_AFTER_WORD: &[&str] = &[
    "import", "from", "export", "default", "extends", "as", "is", "with", "assert", "satisfies", "instanceof",
    "keyof", "readonly", "get", "set", "static", "async", "public", "private", "protected", "override", "abstract",
    "declare", "accessor",
];

enum Prev {
    Nothing,
    Punct(char),
    Word(String),
}

struct Lexer<'a> {
    cs: Vec<char>,
    i: usize,
    line: usize,
    /// Đúng khi từ đầu dòng tới đây chỉ có khoảng trắng — cần cho `#include`.
    at_line_start: bool,
    cfg: &'a LexConfig,
    prev: Prev,
    /// Chuỗi sắp đọc là chuỗi thô của Python (`r"…"`): `\` giữ nguyên.
    raw: bool,
    /// Số trường f-string đang lồng nhau; quá [`MAX_FSTRING_DEPTH`] thì đọc
    /// phẳng, không đệ quy nữa (file đối kháng làm tràn stack của hook).
    fdepth: usize,
    /// Đã có một `${…}` đọc kỹ mà không thấy chỗ đóng.
    plain_templates: bool,
    /// Đang ở trong template, JSX nào.
    stack: Vec<js::Frame>,
    /// Số `${…}` đang mở trong `stack`.
    interpolations: usize,
    /// Các `<` đã đọc thử như JSX mà không phải, và số ký tự còn được đọc thử.
    not_jsx: HashSet<usize>,
    jsx_budget: usize,
    /// Ngay sau token cuối cùng.
    last: usize,
    /// Mỗi `(` đang mở có phải của `if (…)`, `while (…)` không. Chỉ JS và TS.
    parens: Vec<bool>,
    /// `)` vừa đọc đóng một `(` như vậy: `/` sau nó mở regex.
    control: bool,
    /// Trong `${…}`, trước vị trí này không có `/` nào đóng được regex.
    no_regex: usize,
    /// Dòng của template hay chú thích không đóng: từ đó trở đi chưa đọc được.
    unread_from: Option<usize>,
    /// Trước vị trí này đã biết là không có `'`, rồi `"`, nào đóng được chuỗi.
    unclosed: [usize; 2],
    /// Vị trí ngay sau từ vừa đọc. `f"..."` là f-string chỉ khi `f` liền nháy.
    word_end: usize,
    out: Vec<Token>,
}

pub fn lex(src: &str, cfg: &LexConfig) -> Vec<Token> {
    lex_checked(src, cfg).0
}

/// Như [`lex`], kèm dòng mà từ đó phần còn lại của file chưa đọc được: một
/// template hay chú thích của JS, TS mà không tìm thấy chỗ đóng. Hoặc file đang
/// viết dở, hoặc lexer đã đọc sai.
pub fn lex_checked(src: &str, cfg: &LexConfig) -> (Vec<Token>, Option<usize>) {
    let mut lx = Lexer {
        cs: line_breaks(src, cfg),
        i: 0,
        line: 1,
        at_line_start: true,
        cfg,
        prev: Prev::Nothing,
            raw: false,
            fdepth: 0,
        plain_templates: false,
        stack: Vec::new(),
        interpolations: 0,
        not_jsx: HashSet::new(),
        jsx_budget: js::budget(src.len()),
        last: 0,
        parens: Vec::new(),
        control: false,
        no_regex: 0,
        unread_from: None,
        unclosed: [0; 2],
        word_end: usize::MAX,
        out: Vec::new(),
    };
    lx.run();
    (lx.out, lx.unread_from)
}

/// Ký tự của `src`, với CR đứng riêng đổi thành `\n` ở ngôn ngữ coi nó là hết
/// dòng. `# x\rimport payments` chạy import, mà lexer chỉ biết LF thì thấy cả
/// dòng là chú thích (claude-security F9). CRLF giữ nguyên: `\r` trước `\n` là
/// khoảng trắng. Nơi khác đối chiếu số dòng với văn bản (`pipeline::indents`)
/// tách dòng theo [`is_lone_cr`] cho khớp.
fn line_breaks(src: &str, cfg: &LexConfig) -> Vec<char> {
    let mut cs: Vec<char> = src.chars().collect();
    if cfg.cr_line_breaks {
        for k in 0..cs.len() {
            if cs[k] == '\r' && cs.get(k + 1) != Some(&'\n') {
                cs[k] = '\n';
            }
        }
    }
    cs
}

/// `src[at]` là CR không có LF theo sau.
pub fn is_lone_cr(src: &[u8], at: usize) -> bool {
    src[at] == b'\r' && src.get(at + 1) != Some(&b'\n')
}

impl Lexer<'_> {
    fn run(&mut self) {
        loop {
            if self.nested() {
                continue;
            }
            let Some(&c) = self.cs.get(self.i) else { break };

            if c == '\n' {
                self.line += 1;
                self.i += 1;
                self.at_line_start = true;
                continue;
            }
            // BOM không phải khoảng trắng theo Unicode, nhưng cũng không phải
            // mã: coi nó là token thì `#` ở dòng 1 hết "ở đầu dòng".
            if c.is_whitespace() || c == '\u{feff}' {
                self.i += 1;
                continue;
            }
            // `http://` trong chữ của JSX sai cú pháp không phải chú thích.
            let address = c == '/' && self.interpolations > 0 && self.i > 0 && self.cs[self.i - 1] == ':';
            if !address && self.skip_comment() {
                continue;
            }
            if self.cfg.preprocessor_includes && self.at_line_start && c == '#' && self.include() {
                continue;
            }
            if c == '/' && self.interpolations > 0 {
                self.slash_in_interpolation();
                continue;
            }
            if self.cfg.regex_literals && c == '/' && self.regex_allowed() {
                self.skip_regex();
                self.step(Prev::Punct('/'));
                continue;
            }
            if self.cfg.raw_hash_strings && matches!(c, 'r' | 'b' | 'c') && self.raw_string() {
                continue;
            }
            if self.interpolations > 0 && matches!(c, '"' | '\'') && self.stray_quote(self.code_start()) {
                self.punct();
                continue;
            }
            if c == '"' || (c == '\'' && self.cfg.char_literals == CharLit::AsString) {
                if self.cfg.fstrings && self.word_end == self.i && self.after_fstring_prefix() {
                    self.fstring(c);
                } else {
                    self.quoted(c);
                }
                continue;
            }
            if c == '\'' {
                self.char_or_lifetime();
                continue;
            }
            if c == '`' && self.cfg.backtick == Backtick::Template {
                self.template();
                continue;
            }
            if c == '`' && self.cfg.backtick == Backtick::Raw {
                self.raw_backtick();
                continue;
            }
            if self.cfg.digit_separators && c.is_ascii_digit() {
                self.number();
                continue;
            }
            if self.cfg.cpp_raw_strings && matches!(c, 'R' | 'L' | 'u' | 'U') && self.cpp_raw_string()
            {
                continue;
            }
            if is_ident_start(c) {
                self.word();
                continue;
            }
            if self.cfg.regex_literals {
                match c {
                    '{' | '}' if self.brace(c) => continue,
                    '<' if self.opens_jsx() => {
                        self.open_jsx();
                        continue;
                    }
                    '(' => self.parens.push(self.control_head()),
                    ')' => self.control = self.parens.pop().unwrap_or(false),
                    _ => {}
                }
            }
            self.punct();
        }
    }

    fn punct(&mut self) {
        let c = self.cs[self.i];
        self.out.push(Token { tok: Tok::Punct(c), line: self.line });
        self.i += 1;
        self.step(Prev::Punct(c));
    }

    fn step(&mut self, prev: Prev) {
        self.last = self.i;
        self.prev = prev;
        self.at_line_start = false;
    }

    fn rest_starts_with(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(k, c)| self.cs.get(self.i + k) == Some(&c))
    }

    fn skip_comment(&mut self) -> bool {
        // So ký tự đầu trước khi so cả chuỗi: hàm này chạy ở mọi ký tự của mọi
        // file, nên một phép so sánh thừa ở đây là đáng kể.
        let c = self.cs[self.i];
        for marker in self.cfg.line_comments {
            if marker.starts_with(c) && self.rest_starts_with(marker) {
                let ends = |c: char| c == '\n' || (self.cfg.unicode_line_breaks && matches!(c, '\u{2028}' | '\u{2029}'));
                while self.i < self.cs.len() && !ends(self.cs[self.i]) {
                    self.i += 1;
                }
                return true;
            }
        }
        let Some((open, close)) = self.cfg.block_comment else {
            return false;
        };
        if !open.starts_with(c) || !self.rest_starts_with(open) {
            return false;
        }
        self.i += open.chars().count();
        let start = self.line;
        let mut depth = 1usize;
        while self.i < self.cs.len() && depth > 0 {
            if self.cs[self.i] == '\n' {
                self.line += 1;
            }
            if self.rest_starts_with(close) {
                depth -= 1;
                self.i += close.chars().count();
                continue;
            }
            if self.cfg.nested_block_comment && self.rest_starts_with(open) {
                depth += 1;
                self.i += open.chars().count();
                continue;
            }
            self.i += 1;
        }
        if depth > 0 && self.cfg.regex_literals {
            self.unread_from.get_or_insert(start);
        }
        true
    }

    /// `#include "x.h"` hoặc `#include <x.h>`. Chỉ thị khác thì bỏ qua trọn
    /// chỉ thị để `#if`, `#define` không sinh token rác.
    fn include(&mut self) -> bool {
        let line_end =
            self.cs[self.i..].iter().position(|&c| c == '\n').map_or(self.cs.len(), |p| self.i + p);
        let text: String = self.cs[self.i..line_end].iter().collect();
        let body = text.trim_start_matches('#').trim_start();

        if let Some(rest) = body.strip_prefix("include") {
            let rest = rest.trim_start();
            let parsed = rest
                .strip_prefix('"')
                .and_then(|r| r.split_once('"'))
                .map(|(spec, _)| Tok::Str(spec.to_string()))
                .or_else(|| {
                    rest.strip_prefix('<')
                        .and_then(|r| r.split_once('>'))
                        .map(|(spec, _)| Tok::SystemStr(spec.to_string()))
                });
            if let Some(tok) = parsed {
                self.out.push(Token { tok: Tok::Word("include".into()), line: self.line });
                self.out.push(Token { tok, line: self.line });
            }
        } else if let Some(rest) = body.strip_prefix("define") {
            // `#define DB_URL "http://db:5432"`: một macro chỉ là một chuỗi.
            let rest = rest.trim_start();
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let after = rest[name.len()..].trim_start();
            if !name.is_empty() && !rest[name.len()..].starts_with('(') && after.starts_with('"') {
                let mut value = String::new();
                let mut cs = after[1..].chars();
                while let Some(c) = cs.next() {
                    match c {
                        '"' => break,
                        '\\' => value.extend(cs.next()),
                        c => value.push(c),
                    }
                }
                self.out.push(Token { tok: Tok::Define(name, value), line: self.line });
            }
        }
        self.i += 1;
        self.skip_directive();
        true
    }

    /// Đi tới hết chỉ thị tiền xử lý đang đứng, dừng ngay trước `\n` kết thúc
    /// để vòng ngoài đếm dòng như mọi dòng khác.
    ///
    /// "Hết" là hết dòng nối cuối cùng: `#error "... \` hay một macro nhiều
    /// dòng kéo sang dòng sau, và phần đó không phải mã. Chú thích được bỏ qua
    /// như chú thích — một `/*` mở trên dòng này có thể đóng ở dòng sau — còn
    /// chuỗi được đọc như chuỗi, để `#define S "/*"` không mở chú thích nào.
    fn skip_directive(&mut self) {
        while self.i < self.cs.len() {
            if self.skip_comment() {
                continue;
            }
            match self.cs[self.i] {
                '\n' => return,
                '\\' if self.cs.get(self.i + 1) == Some(&'\n') => {
                    self.line += 1;
                    self.i += 2;
                }
                '\\' if self.rest_starts_with_at(self.i + 1, "\r\n") => {
                    self.line += 1;
                    self.i += 3;
                }
                q @ ('"' | '\'') => {
                    self.read_until(q);
                }
                _ => self.i += 1,
            }
        }
    }

    fn rest_starts_with_at(&self, at: usize, s: &str) -> bool {
        s.chars().enumerate().all(|(k, c)| self.cs.get(at + k) == Some(&c))
    }

    fn token_before_last(&self) -> Option<&Tok> {
        self.out.len().checked_sub(2).map(|k| &self.out[k].tok)
    }

    /// Từ vừa đọc là tên thuộc tính: `a.in`, `this.#with`.
    fn is_property(&self) -> bool {
        matches!(self.token_before_last(), Some(Tok::Punct('.' | '#')))
    }

    /// `(` ở đây mở điều kiện của `if`, `while`, `for`, `with`: sau `)` của nó là
    /// một câu lệnh. `x.with(…)` là lời gọi.
    fn control_head(&self) -> bool {
        let Prev::Word(w) = &self.prev else { return false };
        match w.as_str() {
            "if" | "while" | "for" | "with" => !self.is_property(),
            "await" => matches!(self.token_before_last(), Some(Tok::Word(w)) if w == "for"),
            _ => false,
        }
    }

    fn regex_allowed(&self) -> bool {
        match &self.prev {
            Prev::Nothing => true,
            // `sizes.in / 2`: tên thuộc tính.
            Prev::Word(w) => REGEX_AFTER_WORD.contains(&w.as_str()) && !self.is_property(),
            Prev::Punct(')') => self.control,
            // `i++ / 2`.
            Prev::Punct(c @ ('+' | '-')) => self.last < 2 || self.cs[self.last - 2] != *c,
            // `total! / 2` của TypeScript, khác `!/re/.test(x)`.
            Prev::Punct('!') => !match self.token_before_last() {
                _ if self.last < 2 || self.cs[self.last - 2].is_whitespace() => false,
                Some(Tok::Word(w)) => !REGEX_AFTER_WORD.contains(&w.as_str()),
                // `if (e)!/re/.test(x)`.
                Some(Tok::Punct(')')) => !self.control,
                Some(Tok::Punct(c)) => *c == ']',
                _ => false,
            },
            Prev::Punct(c) => "(,=:[!&|?{};+-*%~^<>".contains(*c),
        }
    }

    fn skip_regex(&mut self) {
        self.i += 1;
        let mut in_class = false;
        while self.i < self.cs.len() {
            match self.cs[self.i] {
                // Regex không bắc qua dòng, kể cả bằng `\`: để vòng ngoài đếm
                // dòng đó.
                '\\' if self.cs.get(self.i + 1) == Some(&'\n') => return,
                '\\' => self.i += 1,
                // Regex không bắc qua dòng: hoá ra đây là phép chia.
                '\n' => return,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => {
                    self.i += 1;
                    return;
                }
                _ => {}
            }
            self.i += 1;
        }
        // `\` là ký tự cuối file.
        self.i = self.i.min(self.cs.len());
    }

    /// Rust `r"..."`, `r#"..."#`, `r##"..."##`.
    fn raw_string(&mut self) -> bool {
        // Bản byte và bản C cũng thô: `br"..."`, `cr#"..."#`.
        let mut k = self.i;
        if matches!(self.cs[k], 'b' | 'c') {
            k += 1;
        }
        if self.cs.get(k) != Some(&'r') {
            return false;
        }
        k += 1;
        let mut hashes = 0;
        while self.cs.get(k) == Some(&'#') {
            hashes += 1;
            k += 1;
        }
        if self.cs.get(k) != Some(&'"') {
            return false;
        }
        let close: String = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
        self.i = k + 1;
        let start = self.i;
        while self.i < self.cs.len() && !self.rest_starts_with(&close) {
            if self.cs[self.i] == '\n' {
                self.line += 1;
            }
            self.i += 1;
        }
        let value: String = self.cs[start..self.i.min(self.cs.len())].iter().collect();
        self.i = (self.i + close.chars().count()).min(self.cs.len());
        self.out.push(Token { tok: Tok::Str(value), line: self.line });
        self.step(Prev::Punct('"'));
        true
    }

    fn quoted(&mut self, quote: char) {
        if self.cfg.triple_quoted && self.opens_triple(quote) {
            let line = self.line;
            self.raw = self.cfg.fstrings
                && self.word_end == self.i
                && matches!(&self.prev, Prev::Word(w) if matches!(w.to_ascii_lowercase().as_str(), "r" | "rb" | "br"));
            let value = self.skip_triple(quote);
            self.raw = false;
            self.out.push(Token { tok: Tok::Triple(value), line });
            self.step(Prev::Punct('"'));
            return;
        }
        let line = self.line;
        self.raw = self.cfg.fstrings
            && self.word_end == self.i
            && matches!(&self.prev, Prev::Word(w) if matches!(w.to_ascii_lowercase().as_str(), "r" | "rb" | "br"));
        let value = self.read_until(quote);
        self.raw = false;
        self.out.push(Token { tok: Tok::Str(value), line });
        self.step(Prev::Punct('"'));
    }

    /// Đọc tới dấu nháy đóng.
    ///
    /// Chỉ chuỗi của Rust được bắc qua dòng. Ở mọi ngôn ngữ khác, và với char
    /// literal ở mọi ngôn ngữ, gặp cuối dòng là dừng: dấu nháy ở đó là một dấu
    /// nháy lạc — chữ trong JSX, `0xFFFF'FFFF` của C++14 — và đọc tiếp thì nó
    /// nuốt hoặc lộn ngược cả phần còn lại của file.
    fn opens_triple(&self, quote: char) -> bool {
        self.cs.get(self.i + 1) == Some(&quote) && self.cs.get(self.i + 2) == Some(&quote)
    }

    /// Chuỗi ba nháy, từ ba nháy mở tới hết ba nháy đóng.
    fn skip_triple(&mut self, quote: char) -> String {
        let close: String = std::iter::repeat_n(quote, 3).collect();
        let mut value = String::new();
        self.i += 3;
        while self.i < self.cs.len() && !self.rest_starts_with(&close) {
            match self.cs[self.i] {
                // `\"` không đóng chuỗi, kể cả chuỗi thô của Python.
                '\\' => {
                    match self.cs.get(self.i + 1) {
                        Some('\n') => {
                            self.line += 1;
                            self.i += 2;
                        }
                        Some(_) => self.i += 1 + self.escape(self.i + 1, &mut value),
                        None => self.i += 1,
                    }
                    continue;
                }
                '\n' => self.line += 1,
                _ => {}
            }
            value.push(self.cs[self.i]);
            self.i += 1;
        }
        self.i = (self.i + 3).min(self.cs.len());
        value
    }

    /// Từ vừa đọc là tiền tố của f-string hay t-string: `f`, `rf`, `fr`, `t`,
    /// `rt`, `tr`, hoa thường tuỳ ý.
    fn after_fstring_prefix(&self) -> bool {
        matches!(&self.prev, Prev::Word(w) if is_fstring_prefix(w))
    }

    /// f-string (PEP 701, Python 3.12) và t-string (PEP 750, 3.14).
    ///
    /// Biểu thức trong `{...}` là mã thật: được chứa chính loại nháy bọc
    /// ngoài, chuỗi ba nháy, f-string lồng, được xuống dòng và có chú thích.
    /// Đọc như chuỗi thường thì một nháy bên trong đóng chuỗi sớm, và một
    /// chuỗi ba nháy lạc nuốt phần sau của file.
    fn fstring(&mut self, quote: char) {
        let line = self.line;
        let triple = self.opens_triple(quote);
        self.raw = matches!(&self.prev, Prev::Word(w) if w.contains(['r', 'R']));
        self.i += if triple { 3 } else { 1 };
        // Token của chuỗi đứng trước token của mã trong `{...}`, như trong
        // file: thứ đứng trước nó (`url=`) mới là khoá của nó.
        let at = self.out.len();
        self.out.push(Token { tok: Tok::Str(String::new()), line });
        let mut value = String::new();
        self.fstring_body(quote, triple, &mut value);
        self.raw = false;
        let tok = if triple { Tok::Triple(value) } else { Tok::Str(value) };
        self.out[at] = Token { tok, line };
        self.step(Prev::Punct('"'));
    }

    fn closes(&self, quote: char, triple: bool) -> bool {
        self.cs.get(self.i) == Some(&quote) && (!triple || self.opens_triple(quote))
    }

    /// Phần chữ của f-string, tới hết nháy đóng. f-string một nháy gặp cuối
    /// dòng ở phần chữ thì dừng, không ăn `\n`, như mọi chuỗi một dòng.
    fn fstring_body(&mut self, quote: char, triple: bool, value: &mut String) {
        while self.i < self.cs.len() {
            if self.closes(quote, triple) {
                self.i += if triple { 3 } else { 1 };
                return;
            }
            let c = self.cs[self.i];
            match c {
                '\\' => match self.cs.get(self.i + 1) {
                    Some('\n') => {
                        self.line += 1;
                        self.i += 2;
                    }
                    Some(_) => self.i += 1 + self.escape(self.i + 1, value),
                    None => self.i += 1,
                },
                '\n' if !triple => return,
                '\n' => {
                    self.line += 1;
                    value.push('\n');
                    self.i += 1;
                }
                '{' | '}' if self.cs.get(self.i + 1) == Some(&c) => {
                    value.push(c);
                    self.i += 2;
                }
                // Mã trong `{...}` thành một `\0`, như template JS: phần chữ quanh
                // nó vẫn đọc được (`http://db:{port}`), còn tên ghép thì không.
                '{' => {
                    value.push('\0');
                    self.i += 1;
                    self.fstring_field(quote, triple);
                }
                _ => {
                    value.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// Một trường `{...}`, từ sau `{` tới hết `}` đóng nó. Đây là mã: ngoặc
    /// lồng nhau, chuỗi, chú thích. `:` ở tầng ngoài cùng mở phần định dạng.
    fn fstring_field(&mut self, quote: char, triple: bool) {
        self.fdepth += 1;
        if self.fdepth > MAX_FSTRING_DEPTH {
            self.flat_field();
        } else {
            self.fstring_field_inner(quote, triple);
        }
        self.fdepth -= 1;
    }

    /// Trường lồng quá sâu: tới `}` đóng nó, không đệ quy.
    fn flat_field(&mut self) {
        let mut depth = 1usize;
        while self.i < self.cs.len() {
            match self.cs[self.i] {
                '\n' => self.line += 1,
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        self.i += 1;
                        return;
                    }
                }
                _ => {}
            }
            self.i += 1;
        }
    }

    fn fstring_field_inner(&mut self, quote: char, triple: bool) {
        let mut depth = 0usize;
        while self.i < self.cs.len() {
            match self.cs[self.i] {
                '\n' => {
                    self.line += 1;
                    self.i += 1;
                }
                '#' => {
                    while self.i < self.cs.len() && self.cs[self.i] != '\n' {
                        self.i += 1;
                    }
                }
                '(' | '[' | '{' => {
                    depth += 1;
                    self.i += 1;
                }
                ')' | ']' => {
                    depth = depth.saturating_sub(1);
                    self.i += 1;
                }
                '}' if depth == 0 => {
                    self.i += 1;
                    return;
                }
                '}' => {
                    depth -= 1;
                    self.i += 1;
                }
                ':' if depth == 0 => {
                    self.i += 1;
                    self.fstring_spec(quote, triple);
                    return;
                }
                '"' | '\'' => self.nested_string(),
                _ => self.i += 1,
            }
        }
    }

    /// Phần định dạng sau `:`, tới hết `}` đóng trường. Đây lại là chữ:
    /// `f"{x:'>10}"` lấp đầy bằng dấu nháy, và `{...}` lồng là một trường.
    /// Gặp nháy đóng của f-string bọc ngoài thì để nó đóng.
    fn fstring_spec(&mut self, quote: char, triple: bool) {
        while self.i < self.cs.len() && !self.closes(quote, triple) {
            match self.cs[self.i] {
                '{' => {
                    self.i += 1;
                    self.fstring_field(quote, triple);
                }
                '}' => {
                    self.i += 1;
                    return;
                }
                '\n' if !triple => return,
                '\n' => {
                    self.line += 1;
                    self.i += 1;
                }
                '\\' => {
                    if self.cs.get(self.i + 1) == Some(&'\n') {
                        self.line += 1;
                    }
                    self.i += 2;
                }
                _ => self.i += 1,
            }
        }
    }

    /// Một chuỗi nằm trong biểu thức của trường f-string. Nó có thể chính là
    /// một f-string, nhận ra bằng tiền tố đứng liền trước dấu nháy.
    fn nested_string(&mut self) {
        let quote = self.cs[self.i];
        let mut k = self.i;
        while k > 0 && self.i - k < 2 && self.cs[k - 1].is_ascii_alphabetic() {
            k -= 1;
        }
        let prefix: String = self.cs[k..self.i].iter().collect();
        let boundary = k == 0 || !is_ident_part(self.cs[k - 1]);
        let triple = self.opens_triple(quote);
        if boundary && is_fstring_prefix(&prefix) {
            self.i += if triple { 3 } else { 1 };
            self.fstring_body(quote, triple, &mut String::new());
        } else if triple {
            self.skip_triple(quote);
        } else {
            self.read_until(quote);
        }
    }

    /// Ký tự sau `\` trong chuỗi. `\n`, `\t`, `\r` là khoảng trắng: `"db:5432\n"`
    /// là máy `db` cổng `5432`. Python giữ `\` trước ký tự không phải thoát
    /// (`"github\.com"`), và chuỗi thô giữ mọi `\`.
    fn escape(&self, at: usize, value: &mut String) -> usize {
        let next = self.cs[at];
        if self.raw {
            value.push('\\');
            value.push(next);
            return 1;
        }
        // Tối đa `max` chữ số cơ số `radix` bắt đầu ở `from`.
        let digits = |from: usize, max: usize, radix: u32| -> (u32, usize) {
            let mut v = 0u32;
            let mut n = 0;
            while n < max {
                match self.cs.get(from + n).and_then(|c| c.to_digit(radix)) {
                    Some(d) => {
                        v = v * radix + d;
                        n += 1;
                    }
                    None => break,
                }
            }
            (v, n)
        };
        let code = |value: &mut String, v: u32| value.push(char::from_u32(v).unwrap_or('\u{FFFD}'));
        match next {
            'n' => value.push('\n'),
            't' => value.push('\t'),
            'r' => value.push('\r'),
            '\\' | '\'' | '"' | '`' => value.push(next),
            // `\x62`, `\u0062`, `\u{62}`, `\U00000062`, `\142`: tên máy viết bằng mã
            // ký tự vẫn là tên máy.
            'x' => {
                let (v, n) = digits(at + 1, 2, 16);
                if n > 0 {
                    code(value, v);
                    return 1 + n;
                }
                value.push('x');
            }
            'u' if self.cs.get(at + 1) == Some(&'{') => {
                let (v, n) = digits(at + 2, 6, 16);
                if n > 0 && self.cs.get(at + 2 + n) == Some(&'}') {
                    code(value, v);
                    return 3 + n;
                }
                value.push('u');
            }
            'u' | 'U' => {
                let want = if next == 'u' { 4 } else { 8 };
                let (v, n) = digits(at + 1, want, 16);
                if n == want {
                    code(value, v);
                    return 1 + n;
                }
                value.push(next);
            }
            '0'..='7' => {
                let (v, n) = digits(at, 3, 8);
                code(value, v);
                return n;
            }
            c if self.cfg.fstrings && !matches!(c, 'a' | 'b' | 'f' | 'v' | 'N') => {
                value.push('\\');
                value.push(c);
            }
            c => value.push(c),
        }
        1
    }

    fn read_until(&mut self, quote: char) -> String {
        let multiline = self.cfg.multiline_strings && quote == '"';
        self.i += 1;
        let mut value = String::new();
        while self.i < self.cs.len() {
            match self.cs[self.i] {
                '\\' => {
                    // `\` cuối dòng nối chuỗi sang dòng sau, kể cả khi file
                    // xuống dòng kiểu Windows. Dòng đó vẫn phải được đếm,
                    // không thì mọi token phía sau lệch số dòng.
                    let crlf = self.cs.get(self.i + 1) == Some(&'\r')
                        && self.cs.get(self.i + 2) == Some(&'\n');
                    if crlf {
                        self.i += 1;
                    }
                    // Cặp `\` và xuống dòng biến mất khỏi giá trị, như trình
                    // biên dịch C, Python và JS: `"eig\⏎ht"` là `"eight"`.
                    match self.cs.get(self.i + 1) {
                        Some('\n') => {
                            self.line += 1;
                            if self.raw {
                                value.push('\\');
                                value.push('\n');
                            }
                            self.i += 2;
                        }
                        Some(_) => self.i += 1 + self.escape(self.i + 1, &mut value),
                        None => self.i += 1,
                    }
                }
                '\n' if !multiline => return value,
                '\n' => {
                    self.line += 1;
                    self.i += 1;
                }
                c if c == quote => {
                    self.i += 1;
                    return value;
                }
                c => {
                    value.push(c);
                    self.i += 1;
                }
            }
        }
        value
    }

    /// `'a'` là char literal; `'a` không đóng trong Rust là lifetime, và phải
    /// được bỏ qua chứ không nuốt phần còn lại của file làm chuỗi.
    fn char_or_lifetime(&mut self) {
        let (start, line) = (self.i, self.line);
        let lifetimes = matches!(self.cfg.char_literals, CharLit::QuotedOrLifetime | CharLit::Kept);
        if lifetimes && !self.looks_like_char() {
            self.i += 1;
            // `&'a ::b::T`: `a` không phải một tên đứng trước `::b`.
            while self.i < self.cs.len() && is_ident_part(self.cs[self.i]) {
                self.i += 1;
            }
        } else {
            self.read_until('\'');
        }
        if self.cfg.char_literals == CharLit::Kept {
            let end = self.i.min(self.cs.len());
            self.out.push(Token { tok: Tok::Quote(self.cs[start..end].iter().collect()), line });
        }
        self.step(Prev::Punct('\''));
    }

    fn looks_like_char(&self) -> bool {
        match self.cs.get(self.i + 1) {
            Some('\\') => true,
            Some(_) => self.cs.get(self.i + 2) == Some(&'\''),
            None => false,
        }
    }

    /// Chuỗi thô của Go. Được bắc qua dòng; `\` và `${` chỉ là chữ.
    fn raw_backtick(&mut self) {
        let line = self.line;
        self.i += 1;
        let start = self.i;
        while self.i < self.cs.len() && self.cs[self.i] != '`' {
            if self.cs[self.i] == '\n' {
                self.line += 1;
            }
            self.i += 1;
        }
        let value: String = self.cs[start..self.i].iter().collect();
        self.i = (self.i + 1).min(self.cs.len());
        self.out.push(Token { tok: Tok::Str(value), line });
        self.step(Prev::Punct('`'));
    }

    /// Chuỗi thô C++11: `R"delim(...)delim"`, có thể kèm tiền tố `u8`, `u`,
    /// `U`, `L`. Không có ký tự thoát, được chứa nháy kép và xuống dòng, chỉ
    /// đóng ở `)delim"`. `delim` dài tối đa 16 ký tự, không có khoảng trắng,
    /// ngoặc đơn hay `\`; sai dạng thì đây không phải chuỗi thô.
    fn cpp_raw_string(&mut self) -> bool {
        let mut k = self.i;
        for prefix in ["u8", "u", "U", "L"] {
            if self.rest_starts_with_at(k, prefix) && self.cs.get(k + prefix.len()) == Some(&'R') {
                k += prefix.len();
                break;
            }
        }
        if !self.rest_starts_with_at(k, "R\"") {
            return false;
        }
        k += 2;
        let delim_start = k;
        while let Some(&c) = self.cs.get(k) {
            if c == '(' {
                break;
            }
            if c.is_whitespace() || c == ')' || c == '\\' || k - delim_start >= 16 {
                return false;
            }
            k += 1;
        }
        if self.cs.get(k) != Some(&'(') {
            return false;
        }
        let delim: String = self.cs[delim_start..k].iter().collect();
        let close = format!("){delim}\"");
        let line = self.line;
        k += 1;
        let start = k;
        while k < self.cs.len() && !self.rest_starts_with_at(k, &close) {
            if self.cs[k] == '\n' {
                self.line += 1;
            }
            k += 1;
        }
        let value: String = self.cs[start..k].iter().collect();
        self.i = (k + close.chars().count()).min(self.cs.len());
        self.out.push(Token { tok: Tok::Str(value), line });
        self.step(Prev::Punct('"'));
        true
    }

    /// Một hằng số, đọc liền một mạch kể cả dấu phân cách `'` và dấu của số
    /// mũ (`1.5e+3`, `0x1p-3`). Chỉ phát một token: không ai cần từng chữ số.
    fn number(&mut self) {
        let first = self.cs[self.i];
        // `0xE+x` là `0xE` cộng `x`: dấu của số mũ chỉ đứng sau `e` của số
        // thập phân, `p` của số hex, và trước một chữ số.
        let hex = first == '0' && matches!(self.cs.get(self.i + 1), Some('x' | 'X'));
        while let Some(&c) = self.cs.get(self.i) {
            let separator = c == '\''
                && self.cs.get(self.i + 1).is_some_and(|n| n.is_ascii_alphanumeric());
            let exponent_sign = matches!(c, '+' | '-')
                && self.i > 0
                && if hex { matches!(self.cs[self.i - 1], 'p' | 'P') } else { matches!(self.cs[self.i - 1], 'e' | 'E') }
                && self.cs.get(self.i + 1).is_some_and(|n| n.is_ascii_digit());
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || separator || exponent_sign {
                self.i += 1;
            } else {
                break;
            }
        }
        self.out.push(Token { tok: Tok::Punct(first), line: self.line });
        self.step(Prev::Punct(first));
    }

    /// Một định danh. `r#type` của Rust là tên `type`, và module đó nằm ở
    /// `type.rs`.
    fn ident(&mut self) {
        if self.cfg.raw_hash_strings
            && self.cs[self.i] == 'r'
            && self.cs.get(self.i + 1) == Some(&'#')
            && self.cs.get(self.i + 2).copied().is_some_and(is_ident_start)
        {
            self.i += 2;
        }
        while self.i < self.cs.len() && is_ident_part(self.cs[self.i]) {
            self.i += 1;
        }
    }

    fn word(&mut self) {
        let start = self.i;
        self.ident();
        // Gộp `a.b.c` hoặc `a::b::c` thành một từ.
        if let Some(sep) = self.cfg.path_separator {
            loop {
                let save = self.i;
                if !self.rest_starts_with(sep) {
                    break;
                }
                self.i += sep.chars().count();
                if !self.cs.get(self.i).copied().is_some_and(is_ident_start) {
                    self.i = save;
                    break;
                }
                self.ident();
            }
        }
        let mut word: String = self.cs[start..self.i].iter().collect();
        if self.cfg.raw_hash_strings && word.contains('#') {
            let kept = |part: &str| self.cfg.raw_names && part.strip_prefix("r#").is_some_and(|w| RUST_KEYWORDS.contains(&w));
            word = word.split("::").map(|p| if kept(p) { p } else { p.trim_start_matches("r#") }).collect::<Vec<_>>().join("::");
        }
        self.out.push(Token { tok: Tok::Word(word.clone()), line: self.line });
        self.word_end = self.i;
        self.step(Prev::Word(word));
    }
}

fn is_fstring_prefix(w: &str) -> bool {
    matches!(w.to_ascii_lowercase().as_str(), "f" | "rf" | "fr" | "t" | "rt" | "tr")
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}
