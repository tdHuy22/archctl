//! Phần của JavaScript và TypeScript mà một lượt đọc phẳng không đọc nổi:
//! template lồng nhau và JSX.
//!
//! Trong JSX, giữa hai thẻ là **chữ**: `<p>Don't edit src/*</p>` không mở chuỗi
//! hay chú thích nào. Trong `${…}` và `{…}` lại là mã. Ngăn xếp [`Frame`] nói
//! đang ở đâu; nó thay cho đệ quy, vì độ lồng do người viết file quyết định.
//!
//! `<` mở một thẻ hay là phép so sánh, tham số kiểu, ép kiểu `<T>x` thì nhìn tại
//! chỗ không biết chắc. Nên cứ đọc như JSX, và chỉ tin khi gặp đúng thẻ đóng;
//! gặp thứ JSX không cho phép thì quay lại, coi `<` là dấu thường.

use super::{Lexer, Prev, REGEX_AFTER_WORD, STRING_AFTER_WORD, Tok, Token, is_ident_part, is_ident_start};

pub(super) enum Frame {
    /// Phần chữ của một template.
    Template { value: String, start: (usize, usize), out: usize },
    /// Mã trong `${…}` của template. Token của nó bị bỏ khi đóng.
    Interpolation(Code, usize),
    /// Một phần tử JSX, từ thẻ mở tới thẻ đóng.
    Element { name: Vec<char>, part: Part, root: Option<Box<Snapshot>> },
    /// Mã trong `{…}` của JSX.
    Expression(Code),
}

pub(super) struct Code {
    /// Số `{` đang mở bên trong.
    depth: usize,
    from: usize,
    parens: usize,
}

/// Đang ở đâu trong một phần tử.
pub(super) enum Part {
    /// Trong thẻ mở; số là độ sâu `<…>` của tham số kiểu: `<List<Item> x={1}>`.
    Tag(usize),
    Text,
}

/// Trạng thái ở dấu `<` mở một biểu thức JSX.
pub(super) struct Snapshot {
    i: usize,
    line: usize,
    out: usize,
    parens: usize,
    interpolations: usize,
    last: usize,
    prev: Prev,
}

/// Số ký tự được đọc thử rồi bỏ, tính theo độ dài file. Hết thì `<` luôn là dấu
/// thường: file đối kháng không kéo dài việc này thành bậc hai được.
pub(super) fn budget(len: usize) -> usize {
    len.saturating_mul(4).saturating_add(10_000)
}

impl Lexer<'_> {
    /// Đọc một bước khi đang ở trong template hay JSX. `false`: ở đây là mã, để
    /// vòng chính đọc.
    pub(super) fn nested(&mut self) -> bool {
        if self.stack.is_empty() {
            return false;
        }
        if self.i >= self.cs.len() {
            self.ran_out();
            return true;
        }
        match self.stack.last() {
            Some(Frame::Template { .. }) => self.template_text(),
            Some(Frame::Element { part: Part::Tag(angle), .. }) => {
                let angle = *angle;
                if !self.tag(angle) {
                    self.not_jsx();
                }
            }
            Some(Frame::Element { part: Part::Text, .. }) => {
                if !self.text() {
                    self.not_jsx();
                }
            }
            _ => return false,
        }
        true
    }

    /// Hết file mà còn thứ chưa đóng.
    fn ran_out(&mut self) {
        if self.stack.iter().any(|f| matches!(f, Frame::Element { root: Some(_), .. })) {
            self.not_jsx();
            return;
        }
        // Không có JSX thì đáy là một template.
        let only = self.stack.len() == 1;
        let Some(Frame::Template { value, start, out }) = self.stack.drain(..).next() else { return };
        self.interpolations = 0;
        if only {
            self.unread_from.get_or_insert(start.1);
            self.out.push(Token { tok: Tok::Template(value), line: start.1 });
            return;
        }
        // Có một `${` không đóng: đọc sai ở đâu đó. Một lần hỏng thì cả file
        // dùng cách đơn giản; thử lại ở từng template là bậc hai.
        self.plain_templates = true;
        self.out.truncate(out);
        (self.i, self.line) = start;
        self.plain_template();
    }

    /// Phần tử JSX đang đọc hoá ra không phải JSX.
    fn not_jsx(&mut self) {
        let is_root = |f: &Frame| matches!(f, Frame::Element { root: Some(_), .. });
        let Some(inner) = self.stack.iter().rposition(is_root) else { return };
        let start = |f: &Frame| if let Frame::Element { root: Some(s), .. } = f { s.i } else { 0 };
        let wasted = self.i - start(&self.stack[inner]).min(self.i);
        self.jsx_budget = self.jsx_budget.saturating_sub(wasted.max(1));
        // Hết ngân sách thì bỏ luôn phần tử ngoài cùng, không gỡ từng lớp.
        let at = if self.jsx_budget == 0 { self.stack.iter().position(is_root).unwrap_or(inner) } else { inner };
        let Some(Frame::Element { root: Some(s), .. }) = self.stack.drain(at..).next() else { return };
        self.not_jsx.insert(s.i);
        self.out.truncate(s.out);
        self.parens.truncate(s.parens);
        self.interpolations = s.interpolations;
        (self.i, self.line, self.last, self.prev) = (s.i, s.line, s.last, s.prev);
        self.unread_from = None;
    }

    fn code(&self) -> Code {
        Code { depth: 0, from: self.i, parens: self.parens.len() }
    }

    fn enter_code(&mut self) {
        self.prev = Prev::Nothing;
        self.last = self.i;
    }

    /// Dấu `{`, `}` trong mã. `true`: dấu này đóng `${…}` hay `{…}` của JSX và đã
    /// đọc xong.
    pub(super) fn brace(&mut self, c: char) -> bool {
        let Some(Frame::Interpolation(code, _) | Frame::Expression(code)) = self.stack.last_mut() else { return false };
        if c == '{' {
            code.depth += 1;
            return false;
        }
        if code.depth > 0 {
            code.depth -= 1;
            return false;
        }
        self.parens.truncate(code.parens);
        match self.stack.pop() {
            Some(Frame::Interpolation(_, out)) => {
                self.out.truncate(out);
                self.interpolations -= 1;
                self.i += 1;
            }
            _ => self.punct(),
        }
        true
    }

    /// Chỗ mã đang đọc bắt đầu.
    pub(super) fn code_start(&self) -> usize {
        match self.stack.last() {
            Some(Frame::Interpolation(code, _) | Frame::Expression(code)) => code.from,
            _ => 0,
        }
    }

    // ---- Template ----

    pub(super) fn template(&mut self) {
        if self.plain_templates {
            self.plain_template();
            return;
        }
        let start = (self.i, self.line);
        self.i += 1;
        self.stack.push(Frame::Template { value: String::new(), start, out: self.out.len() });
    }

    /// Phần chữ của template, tới `${` hay dấu đóng.
    fn template_text(&mut self) {
        let Some(Frame::Template { value, .. }) = self.stack.last_mut() else { return };
        let mut value = std::mem::take(value);
        let mut code = false;
        while self.i < self.cs.len() {
            match self.cs[self.i] {
                '`' => {
                    self.i += 1;
                    if let Some(Frame::Template { start, .. }) = self.stack.pop() {
                        self.out.push(Token { tok: Tok::Template(value), line: start.1 });
                    }
                    self.step(Prev::Punct('`'));
                    return;
                }
                '$' if self.cs.get(self.i + 1) == Some(&'{') => {
                    value.push('\0');
                    self.i += 2;
                    code = true;
                    break;
                }
                _ => self.template_char(&mut value),
            }
        }
        if let Some(Frame::Template { value: slot, .. }) = self.stack.last_mut() {
            *slot = value;
        }
        if code {
            self.stack.push(Frame::Interpolation(self.code(), self.out.len()));
            self.interpolations += 1;
            self.enter_code();
        }
    }

    fn template_char(&mut self, value: &mut String) {
        match self.cs[self.i] {
            '\\' => match self.cs.get(self.i + 1) {
                Some('\n') => {
                    self.line += 1;
                    self.i += 2;
                }
                Some(_) => self.i += 1 + self.escape(self.i + 1, value),
                None => self.i += 1,
            },
            c => {
                self.line += usize::from(c == '\n');
                value.push(c);
                self.i += 1;
            }
        }
    }

    /// Template mà `${…}` chỉ đọc theo ngoặc và nháy.
    fn plain_template(&mut self) {
        let line = self.line;
        let mut value = String::new();
        let mut closed = false;
        self.i += 1;
        while self.i < self.cs.len() && !closed {
            match self.cs[self.i] {
                '`' => {
                    self.i += 1;
                    closed = true;
                }
                '$' if self.cs.get(self.i + 1) == Some(&'{') => {
                    value.push('\0');
                    self.plain_interpolation();
                }
                _ => self.template_char(&mut value),
            }
        }
        if !closed {
            self.unread_from.get_or_insert(line);
        }
        self.out.push(Token { tok: Tok::Template(value), line });
        self.step(Prev::Punct('`'));
    }

    fn plain_interpolation(&mut self) {
        let mut depth = 1;
        self.i += 2;
        let from = self.i;
        while self.i < self.cs.len() && depth > 0 {
            let quote = self.cs[self.i];
            match quote {
                '\n' => self.line += 1,
                '{' => depth += 1,
                '}' => depth -= 1,
                '"' | '\'' if !self.stray_quote(from) => {
                    self.read_until(quote);
                    continue;
                }
                _ => {}
            }
            self.i += 1;
        }
    }

    // ---- JSX ----

    /// `<` ở đây có thể mở một phần tử JSX: đứng ở chỗ của một biểu thức, và
    /// theo sau là tên thẻ hay `>`.
    pub(super) fn opens_jsx(&self) -> bool {
        self.cfg.jsx
            && self.jsx_budget > 0
            && matches!(self.cs.get(self.skip_spaces(self.i + 1)), Some(&c) if c == '>' || is_ident_start(c))
            && !self.not_jsx.contains(&self.i)
            && match &self.prev {
                Prev::Nothing => true,
                Prev::Word(w) => w == "default" || REGEX_AFTER_WORD.contains(&w.as_str()),
                Prev::Punct(')') => self.control,
                // `...<p/>`, không phải `a.<T>b()`.
                Prev::Punct('.') => self.last >= 2 && self.cs[self.last - 2] == '.',
                Prev::Punct(c) => "(,=:[&|?{;>!+-*%^~".contains(*c),
            }
    }

    pub(super) fn open_jsx(&mut self) {
        let root = Snapshot {
            i: self.i,
            line: self.line,
            out: self.out.len(),
            parens: self.parens.len(),
            interpolations: self.interpolations,
            last: self.last,
            prev: std::mem::replace(&mut self.prev, Prev::Nothing),
        };
        self.open_element(Some(Box::new(root)));
    }

    fn open_element(&mut self, root: Option<Box<Snapshot>>) {
        let name = self.tag_name(self.skip_spaces(self.i + 1));
        self.punct();
        self.stack.push(Frame::Element { name, part: Part::Tag(0), root });
    }

    fn skip_spaces(&self, mut at: usize) -> usize {
        while self.cs.get(at).is_some_and(|c| c.is_whitespace()) {
            at += 1;
        }
        at
    }

    fn tag_name(&self, at: usize) -> Vec<char> {
        const MAX_NAME: usize = 256;
        let rest = self.cs.get(at..).unwrap_or_default();
        rest.iter().take(MAX_NAME).take_while(|c| is_ident_part(**c) || "-.:".contains(**c)).copied().collect()
    }

    fn set_part(&mut self, to: Part) {
        if let Some(Frame::Element { part, .. }) = self.stack.last_mut() {
            *part = to;
        }
    }

    /// Một token trong thẻ mở. `false`: đây không phải một thẻ.
    fn tag(&mut self, angle: usize) -> bool {
        let c = self.cs[self.i];
        let next = self.cs.get(self.i + 1).copied();
        match c {
            '\n' => {
                self.line += 1;
                self.i += 1;
            }
            _ if c.is_whitespace() => self.i += 1,
            '/' if matches!(next, Some('/' | '*')) => {
                self.skip_comment();
            }
            // Chuỗi của thuộc tính: không có ký tự thoát, được bắc qua dòng.
            '"' | '\'' => {
                let line = self.line;
                let start = self.i + 1;
                let Some(len) = self.cs[start..].iter().position(|q| *q == c) else {
                    self.i = self.cs.len();
                    return false;
                };
                let value: String = self.cs[start..start + len].iter().collect();
                self.line += value.matches('\n').count();
                self.i = start + len + 1;
                self.out.push(Token { tok: Tok::Str(value), line });
                self.step(Prev::Punct('"'));
            }
            '`' if angle > 0 => self.template(),
            // Giá trị của thuộc tính, hay kiểu `<Table<{ id: string }>>`.
            '{' => {
                self.punct();
                self.stack.push(Frame::Expression(self.code()));
                self.enter_code();
            }
            '/' if next == Some('>') && angle == 0 => {
                self.punct();
                self.punct();
                self.close_element();
            }
            '>' if angle == 0 => {
                self.punct();
                self.set_part(Part::Text);
            }
            '>' => {
                let arrow = self.cs[self.i - 1] == '=';
                self.punct();
                self.set_part(Part::Tag(angle - usize::from(!arrow)));
            }
            // `<a b=<i/>>`.
            '<' if matches!(self.prev, Prev::Punct('=')) && angle == 0 => self.open_element(None),
            '<' if angle > 0 || matches!(self.prev, Prev::Word(_)) => {
                self.punct();
                self.set_part(Part::Tag(angle + 1));
            }
            _ if is_ident_start(c) => self.word(),
            '=' | '-' | ':' | '.' => self.punct(),
            _ if is_ident_part(c) || angle > 0 && ",|&[]?()".contains(c) => self.punct(),
            _ => return false,
        }
        true
    }

    /// Chữ giữa hai thẻ, tới `{` hay `<`. `false`: có thứ JSX không cho phép.
    fn text(&mut self) -> bool {
        while let Some(&c) = self.cs.get(self.i) {
            match c {
                '{' => {
                    self.punct();
                    self.stack.push(Frame::Expression(self.code()));
                    self.enter_code();
                    return true;
                }
                '<' => {
                    return match self.cs.get(self.skip_spaces(self.i + 1)) {
                        Some('/') => self.closing_tag(),
                        Some(&n) if n == '>' || is_ident_start(n) => {
                            self.open_element(None);
                            true
                        }
                        _ => false,
                    };
                }
                '>' | '}' => return false,
                _ => {
                    self.line += usize::from(c == '\n');
                    self.i += 1;
                }
            }
        }
        true
    }

    fn closing_tag(&mut self) -> bool {
        let start = self.skip_spaces(self.skip_spaces(self.i + 1) + 1);
        let found = self.tag_name(start);
        let end = self.skip_spaces(start + found.len());
        let same = matches!(self.stack.last(), Some(Frame::Element { name, .. }) if *name == found);
        if !same || self.cs.get(end) != Some(&'>') {
            return false;
        }
        while self.i < end {
            let c = self.cs[self.i];
            if is_ident_start(c) {
                self.word();
            } else if c.is_whitespace() {
                self.line += usize::from(c == '\n');
                self.i += 1;
            } else {
                self.punct();
            }
        }
        self.punct();
        self.close_element();
        true
    }

    fn close_element(&mut self) {
        self.stack.pop();
        // Sau một phần tử, `/` là phép chia và `<` là phép so sánh.
        self.step(Prev::Punct(')'));
        self.control = false;
    }

    // ---- Nháy và `/` ----

    /// Dấu nháy ở đây đứng liền sau một từ, nên là chữ, không mở chuỗi. `from`
    /// là chỗ mã bắt đầu.
    fn quote_in_text(&self, from: usize) -> bool {
        const MAX_WORD: usize = 12;
        let start = (from.max(self.i.saturating_sub(MAX_WORD))..self.i)
            .rev()
            .find(|&k| !is_ident_part(self.cs[k]))
            .map_or(from.max(self.i.saturating_sub(MAX_WORD)), |k| k + 1);
        let word: String = self.cs[start..self.i].iter().collect();
        !word.is_empty() && !REGEX_AFTER_WORD.contains(&word.as_str()) && !STRING_AFTER_WORD.contains(&word.as_str())
    }

    /// Dấu nháy trong `${…}` không mở chuỗi: đứng liền sau một từ, hay không
    /// đóng trên dòng của nó. Chỉ còn cần khi JSX ở đó sai cú pháp.
    pub(super) fn stray_quote(&mut self, from: usize) -> bool {
        if self.quote_in_text(from) {
            return true;
        }
        let quote = self.cs[self.i];
        let kind = usize::from(quote == '"');
        if self.i < self.unclosed[kind] {
            return true;
        }
        let mut at = self.i + 1;
        while let Some(&c) = self.cs.get(at) {
            match c {
                '\\' if self.cs.get(at + 1) == Some(&'\r') && self.cs.get(at + 2) == Some(&'\n') => at += 3,
                '\\' => at += 2,
                '\n' => break,
                c if c == quote => return false,
                _ => at += 1,
            }
        }
        self.unclosed[kind] = at;
        true
    }

    /// `/` mở một regex không, trong `${…}`. Chặt hơn [`Lexer::regex_allowed`]:
    /// đoán sai ở đây thì mất chỗ đóng của template.
    fn regex_in_interpolation(&self) -> bool {
        const MAX_WORD: usize = 12;
        let (from, last) = (self.code_start(), self.last);
        if last <= from {
            return true;
        }
        let c = self.cs[last - 1];
        let before = (last - 1 > from).then(|| self.cs[last - 2]);
        // Từ kết thúc ở `end` có phải từ khoá đứng trước được một biểu thức.
        let keyword = |end: usize| {
            let start = (from.max(end.saturating_sub(MAX_WORD))..end)
                .rev()
                .find(|&k| !is_ident_part(self.cs[k]))
                .map_or(from, |k| k + 1);
            let word: String = self.cs[start..end].iter().collect();
            // `sizes.in / 2`: tên thuộc tính.
            REGEX_AFTER_WORD.contains(&word.as_str()) && !(start > from && self.cs[start - 1] == '.')
        };
        match c {
            _ if is_ident_part(c) => keyword(last),
            // `i++ / 2`.
            '+' | '-' => before != Some(c),
            // `total! / 2` của TypeScript, khác `!/re/.test(x)`.
            '!' => !before.is_some_and(|b| matches!(b, ')' | ']') || is_ident_part(b) && !keyword(last - 1)),
            // `</App>`.
            '<' => last != self.i,
            // `<App x={1} />`.
            '}' => self.cs.get(self.i + 1) != Some(&'>'),
            ')' => self.control,
            _ => "(,=:[&|?{;*%~^>".contains(c),
        }
    }

    /// `/` trong `${…}`, không mở chú thích.
    pub(super) fn slash_in_interpolation(&mut self) {
        let start = self.i;
        if start >= self.no_regex && self.regex_in_interpolation() {
            self.skip_regex();
            if self.i >= start + 2 && self.cs[self.i - 1] == '/' {
                self.step(Prev::Punct('/'));
                return;
            }
            // Không đóng trên dòng này: là phép chia.
            self.no_regex = self.i;
            self.i = start;
        }
        self.punct();
    }
}
