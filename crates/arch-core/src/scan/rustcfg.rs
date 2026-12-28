//! Điều kiện `cfg` của Rust, viết thành sơ đồ quyết định nhị phân (BDD).
//!
//! Hai công thức cùng nghĩa là cùng một số, nên "không bao giờ có", "luôn có" và "hai
//! nhánh loại nhau" chỉ là phép so số: `#[cfg(a)]` cùng `#[cfg(not(a))]` ra
//! [`NEVER`], còn hoặc ra [`ALWAYS`]. Quá trần thì trả về công thức rộng hơn: tính
//! thừa một phụ thuộc, không bỏ sót.

use super::lexer::{Tok, Token};
use super::rustmacro::group_end;
use std::collections::HashMap;

pub type Cond = u32;
pub const NEVER: Cond = 0;
pub const ALWAYS: Cond = 1;

/// Mã thật có vài chục điều kiện mỗi crate; quá trần này là mã cố tình.
const MAX_NODES: usize = 1 << 18;
const MAX_DEPTH: usize = 32;

struct Atom {
    key: String,
    value: String,
    /// Các điều kiện cùng nhóm loại trừ nhau: `target_os = "linux"` và `"macos"`.
    group: Option<u32>,
}

#[derive(Default)]
pub struct Conds {
    /// `(điều kiện đơn, khi sai, khi đúng)`; số của nút là vị trí cộng 2.
    nodes: Vec<(u32, Cond, Cond)>,
    unique: HashMap<(u32, Cond, Cond), Cond>,
    ands: HashMap<(Cond, Cond), Cond>,
    nots: HashMap<Cond, Cond>,
    fixed: HashMap<(Cond, u32, bool), Cond>,
    atoms: Vec<Atom>,
    named: HashMap<(String, String), u32>,
}

impl Conds {
    fn node(&self, c: Cond) -> (u32, Cond, Cond) {
        self.nodes[c as usize - 2]
    }

    fn make(&mut self, atom: u32, no: Cond, yes: Cond) -> Cond {
        if no == yes {
            return no;
        }
        *self.unique.entry((atom, no, yes)).or_insert_with(|| {
            self.nodes.push((atom, no, yes));
            self.nodes.len() as Cond + 1
        })
    }

    pub fn atom(&mut self, key: &str, value: &str) -> Cond {
        const SINGLE: &[&str] =
            &["target_os", "target_arch", "target_env", "target_endian", "target_pointer_width", "target_vendor", "family"];
        let id = match self.named.get(&(key.to_string(), value.to_string())) {
            Some(id) => *id,
            None => {
                let id = self.atoms.len() as u32;
                let group = SINGLE.iter().position(|s| *s == key).map(|g| g as u32);
                self.atoms.push(Atom { key: key.to_string(), value: value.to_string(), group });
                self.named.insert((key.to_string(), value.to_string()), id);
                id
            }
        };
        self.make(id, NEVER, ALWAYS)
    }

    pub fn and(&mut self, a: Cond, b: Cond) -> Cond {
        let all = self.and_raw(a, b);
        if all == a || all == b || self.possible(all) { all } else { NEVER }
    }

    fn and_raw(&mut self, a: Cond, b: Cond) -> Cond {
        match (a.min(b), a.max(b)) {
            (NEVER, _) => NEVER,
            (ALWAYS, other) => other,
            (a, b) if a == b => a,
            (a, b) => {
                if let Some(found) = self.ands.get(&(a, b)) {
                    return *found;
                }
                if self.nodes.len() > MAX_NODES {
                    return a;
                }
                let ((x, a0, a1), (y, b0, b1)) = (self.node(a), self.node(b));
                let top = x.min(y);
                let (a0, a1) = if x == top { (a0, a1) } else { (a, a) };
                let (b0, b1) = if y == top { (b0, b1) } else { (b, b) };
                let (no, yes) = (self.and_raw(a0, b0), self.and_raw(a1, b1));
                let out = self.make(top, no, yes);
                self.ands.insert((a, b), out);
                out
            }
        }
    }

    pub fn not(&mut self, a: Cond) -> Cond {
        if a <= ALWAYS {
            return 1 - a;
        }
        if let Some(found) = self.nots.get(&a) {
            return *found;
        }
        if self.nodes.len() > MAX_NODES {
            return ALWAYS;
        }
        let (atom, no, yes) = self.node(a);
        let (no, yes) = (self.not(no), self.not(yes));
        let out = self.make(atom, no, yes);
        self.nots.insert(a, out);
        out
    }

    pub fn or(&mut self, a: Cond, b: Cond) -> Cond {
        if a == ALWAYS || b == ALWAYS {
            return ALWAYS;
        }
        let (a, b) = (self.not(a), self.not(b));
        let neither = self.and(a, b);
        self.not(neither)
    }

    /// `c` khi không thử nghiệm: thư viện mà crate khác dùng không có `cfg(test)`.
    pub fn untested(&mut self, c: Cond) -> Cond {
        if c <= ALWAYS {
            return c;
        }
        let test = self.atom("test", "");
        let test = self.node(test).0;
        self.when(c, test, false)
    }

    /// `c` khi điều kiện đơn `atom` nhận giá trị `value`.
    fn when(&mut self, c: Cond, atom: u32, value: bool) -> Cond {
        if c <= ALWAYS || self.node(c).0 > atom {
            return c;
        }
        if let Some(found) = self.fixed.get(&(c, atom, value)) {
            return *found;
        }
        let (top, no, yes) = self.node(c);
        let out = if top == atom {
            if value { yes } else { no }
        } else {
            let (no, yes) = (self.when(no, atom, value), self.when(yes, atom, value));
            self.make(top, no, yes)
        };
        self.fixed.insert((c, atom, value), out);
        out
    }

    /// `a` đúng thì `b` cũng đúng.
    pub fn implies(&mut self, a: Cond, b: Cond) -> bool {
        let not = self.not(b);
        self.and(a, not) == NEVER
    }

    /// Có điều kiện đơn nào mà `wanted(khoá, giá trị)` nhận, và `c` chỉ đúng thêm chứ
    /// không bớt khi nó chuyển sang `value`.
    pub fn leans(&mut self, c: Cond, value: bool, wanted: impl Fn(&str, &str) -> bool) -> bool {
        let mut atoms = std::collections::BTreeSet::new();
        let mut todo = vec![c];
        let mut seen = std::collections::HashSet::new();
        while let Some(c) = todo.pop() {
            if c > ALWAYS && seen.insert(c) {
                let (atom, no, yes) = self.node(c);
                atoms.insert(atom);
                todo.extend([no, yes]);
            }
        }
        atoms.into_iter().any(|atom| {
            let known = &self.atoms[atom as usize];
            wanted(&known.key, &known.value) && {
                let (with, without) = (self.when(c, atom, value), self.when(c, atom, !value));
                with != without && self.implies(without, with)
            }
        })
    }

    /// Còn cấu hình nào đúng không, khi mỗi nhóm loại trừ chỉ có một giá trị.
    fn possible(&self, c: Cond) -> bool {
        const MAX_STEPS: usize = 4096;
        let mut todo = vec![(c, Vec::new())];
        let mut steps = 0;
        while let Some((c, taken)) = todo.pop() {
            steps += 1;
            if c == ALWAYS || steps > MAX_STEPS {
                return true;
            }
            if c == NEVER {
                continue;
            }
            let (atom, no, yes) = self.node(c);
            match self.atoms[atom as usize].group {
                Some(group) if taken.contains(&group) => {}
                Some(group) => {
                    let mut with = taken.clone();
                    with.push(group);
                    todo.push((yes, with));
                }
                None => todo.push((yes, taken.clone())),
            }
            todo.push((no, taken));
        }
        false
    }

    /// `c` đòi một điều kiện đơn mà `wanted` nhận phải sai.
    pub fn without(&mut self, c: Cond, wanted: impl Fn(&str, &str) -> bool) -> bool {
        let found: Vec<u32> = (0..self.atoms.len() as u32).filter(|a| wanted(&self.atoms[*a as usize].key, &self.atoms[*a as usize].value)).collect();
        found.into_iter().any(|atom| self.when(c, atom, true) == NEVER)
    }

    /// Đọc một điều kiện: `all(unix, not(feature = "x"))`. `package` phân biệt feature
    /// cùng tên của hai gói.
    pub fn read(&mut self, toks: &[Token], package: &str) -> Cond {
        self.read_at(toks, package, 0)
    }

    fn read_at(&mut self, toks: &[Token], package: &str, depth: usize) -> Cond {
        let word = match toks.first().map(|t| &t.tok) {
            Some(Tok::Word(w)) if depth < MAX_DEPTH => w.as_str(),
            _ => return ALWAYS,
        };
        if let [_, eq, Token { tok: Tok::Str(value), .. }] = toks
            && eq.tok == Tok::Punct('=')
        {
            return match (word, value.as_str()) {
                ("target_family", family @ ("unix" | "windows")) => self.atom("family", family),
                ("target_os", os) => {
                    let family = match os {
                        "windows" => "windows",
                        "linux" | "macos" | "ios" | "android" | "freebsd" | "netbsd" | "openbsd" | "dragonfly" => "unix",
                        _ => return self.atom("target_os", os),
                    };
                    let (os, family) = (self.atom("target_os", os), self.atom("family", family));
                    self.and(os, family)
                }
                ("feature", name) => self.atom("feature", &format!("{package}\0{name}")),
                (key, value) => self.atom(key, value),
            };
        }
        if toks.len() == 1 {
            return match word {
                "true" => ALWAYS,
                "false" => NEVER,
                "unix" | "windows" => self.atom("family", word),
                _ => self.atom(word, ""),
            };
        }
        if group_end(toks, 1) == Some(toks.len()) {
            let parts = split_commas(&toks[2..toks.len() - 1]);
            match word {
                "all" => {
                    return parts.into_iter().fold(ALWAYS, |all, part| {
                        let part = self.read_at(part, package, depth + 1);
                        self.and(all, part)
                    });
                }
                "any" => {
                    return parts.into_iter().fold(NEVER, |any, part| {
                        let part = self.read_at(part, package, depth + 1);
                        self.or(any, part)
                    });
                }
                "not" => {
                    let inner = parts.first().map_or(NEVER, |part| self.read_at(part, package, depth + 1));
                    return self.not(inner);
                }
                _ => {}
            }
        }
        // `version("1.80")`, `accessible(…)`: chỉ biết hai chỗ viết y nhau là một.
        self.atom("?", &format!("{:?}", toks.iter().map(|t| &t.tok).collect::<Vec<_>>()))
    }
}

/// Các phần cách nhau bằng dấu phẩy ở tầng ngoài cùng.
pub fn split_commas(toks: &[Token]) -> Vec<&[Token]> {
    let (mut out, mut start, mut level) = (Vec::new(), 0, 0usize);
    for (i, t) in toks.iter().enumerate() {
        match t.tok {
            Tok::Punct('(' | '[' | '{') => level += 1,
            Tok::Punct(')' | ']' | '}') => level = level.saturating_sub(1),
            Tok::Punct(',') if level == 0 => {
                out.push(&toks[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&toks[start..]);
    out.retain(|part| !part.is_empty());
    out
}
