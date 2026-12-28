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

/// Khoá chỉ có một giá trị trong một lần dịch: `target_os = "linux"` và `"macos"` loại
/// trừ nhau.
const SINGLE: &[&str] =
    &["target_os", "target_arch", "target_env", "target_endian", "target_pointer_width", "target_vendor", "family"];

/// Điều kiện đơn: nhóm (chỗ trong [`SINGLE`], hay sau cùng cho các khoá khác), rồi thứ tự
/// gặp. Các điều kiện của một nhóm vì vậy đứng liền nhau trong mọi sơ đồ.
type Atom = (u8, u32);

#[derive(Default)]
pub struct Conds {
    /// `(điều kiện đơn, khi sai, khi đúng)`; số của nút là vị trí cộng 2.
    nodes: Vec<(Atom, Cond, Cond)>,
    unique: HashMap<(Atom, Cond, Cond), Cond>,
    ands: HashMap<(Cond, Cond), Cond>,
    nots: HashMap<Cond, Cond>,
    fixed: HashMap<(Cond, Atom, bool), Cond>,
    /// Theo nhóm: `(khoá, giá trị)`.
    atoms: [Vec<(String, String)>; SINGLE.len() + 1],
    named: HashMap<(String, String), Atom>,
}

impl Conds {
    fn node(&self, c: Cond) -> (Atom, Cond, Cond) {
        self.nodes[c as usize - 2]
    }

    fn make(&mut self, atom: Atom, no: Cond, mut yes: Cond) -> Cond {
        // Đã là giá trị này thì không là giá trị nào khác của khoá đó.
        while yes > ALWAYS && usize::from(atom.0) < SINGLE.len() && self.node(yes).0.0 == atom.0 {
            yes = self.node(yes).1;
        }
        if no == yes {
            return no;
        }
        *self.unique.entry((atom, no, yes)).or_insert_with(|| {
            self.nodes.push((atom, no, yes));
            self.nodes.len() as Cond + 1
        })
    }

    pub fn atom(&mut self, key: &str, value: &str) -> Cond {
        let name = (key.to_string(), value.to_string());
        let atom = match self.named.get(&name) {
            Some(atom) => *atom,
            None => {
                let group = SINGLE.iter().position(|s| *s == key).unwrap_or(SINGLE.len());
                let atom = (group as u8, self.atoms[group].len() as u32);
                self.atoms[group].push(name.clone());
                self.named.insert(name, atom);
                atom
            }
        };
        self.make(atom, NEVER, ALWAYS)
    }

    pub fn and(&mut self, a: Cond, b: Cond) -> Cond {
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
                let (no, yes) = (self.and(a0, b0), self.and(a1, b1));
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
    fn when(&mut self, c: Cond, atom: Atom, value: bool) -> Cond {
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

    /// `c` khi mỗi điều kiện đơn mà `known(khoá, giá trị)` biết đều nhận giá trị đó.
    pub fn given(&mut self, c: Cond, known: impl Fn(&str, &str) -> Option<bool>) -> Cond {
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
        let mut out = c;
        for atom in atoms {
            let (key, value) = &self.atoms[usize::from(atom.0)][atom.1 as usize];
            if let Some(value) = known(key, value) {
                out = self.when(out, atom, value);
            }
        }
        out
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
                    let (unix, windows) = (self.atom("family", "unix"), self.atom("family", "windows"));
                    let family = if os == "windows" {
                        windows
                    } else if UNIX.contains(&os) || APPLE.contains(&os) {
                        unix
                    } else {
                        let (unix, windows) = (self.not(unix), self.not(windows));
                        if NEITHER.contains(&os) { self.and(unix, windows) } else { windows }
                    };
                    let apple = self.atom("target_vendor", "apple");
                    let vendor = if APPLE.contains(&os) {
                        apple
                    } else if os == "windows" || UNIX.contains(&os) || NEITHER.contains(&os) {
                        self.not(apple)
                    } else {
                        ALWAYS
                    };
                    let os = self.atom("target_os", os);
                    let os = self.and(os, vendor);
                    self.and(os, family)
                }
                ("target_vendor", "apple") => {
                    let (apple, unix) = (self.atom("target_vendor", "apple"), self.atom("family", "unix"));
                    self.and(apple, unix)
                }
                ("target_env", env) if !matches!(env, "" | "sim" | "macabi") => {
                    let (env, apple) = (self.atom("target_env", env), self.atom("target_vendor", "apple"));
                    let other = self.not(apple);
                    self.and(env, other)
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

// Lấy từ `rustc --print cfg --target …` của mọi đích có sẵn trong rustc 1.101. HĐH không
// có ở đây thì chỉ biết là không phải Windows.
const APPLE: [&str; 5] = ["macos", "ios", "tvos", "visionos", "watchos"];
const UNIX: [&str; 26] = [
    "aix", "android", "cygwin", "dragonfly", "emscripten", "espidf", "freebsd", "fuchsia", "haiku", "hurd", "illumos",
    "l4re", "linux", "lynxos178", "managarm", "netbsd", "nto", "nuttx", "openbsd", "qnx", "qurt", "redox", "rtems",
    "solaris", "vita", "vxworks",
];
const NEITHER: [&str; 17] = [
    "amdhsa", "cuda", "helenos", "hermit", "hyperlight", "motor", "none", "psp", "psx", "solid_asp3", "teeos", "trusty",
    "uefi", "vexos", "wasi", "xous", "zkvm",
];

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
