//! Trích phụ thuộc từ mã nguồn, nhiều ngôn ngữ.
//!
//! Mỗi ngôn ngữ chỉ cần khai báo hai thứ: cấu hình cho [`lexer`] dùng chung, và
//! cách khớp khuôn mẫu import trên dòng token. Không ngôn ngữ nào tự viết lại
//! phần bỏ qua chú thích và chuỗi — đó là chỗ dễ sai nhất.

pub mod lexer;

mod clang;
pub mod command;
pub mod compose;
pub mod deploy;
pub mod dockerfile;
pub mod foreign;
mod golang;
pub mod grpc;
pub mod hcl;
pub mod helm;
pub mod hosts;
mod java;
pub mod k8s;
pub mod kustomize;
mod notebook;
mod python;
pub mod pipeline;
pub mod queue;
pub mod enclosing;
pub mod receipt;
pub mod terraform;
pub mod tfplan;
pub(crate) mod rustcfg;
pub(crate) mod rustitems;
mod rustlang;
mod rustmacro;
mod ts;
pub mod walk;
pub mod yaml;

use lexer::{Backtick, CharLit, LexConfig, Tok, Token};
use std::collections::HashSet;
use std::rc::Rc;

/// Tập tên cần tìm. Dựng một lần rồi dùng cho mọi file: số tên tăng theo số
/// khai báo `flow`, `contract` và `invariant`, nên quét tuyến tính từng tên
/// một sẽ không chịu nổi.
pub type Needles<'a> = HashSet<&'a str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    TypeScript,
    Python,
    /// C và C++ dùng chung bộ quét: khác biệt giữa chúng không nằm ở `#include`.
    C,
    Rust,
    Go,
    /// Chỉ để dò gRPC: import Java chưa đọc, nên component có file Java nhận
    /// cảnh báo "import Java chưa kiểm" (việc 15.1).
    Java,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Import {
    /// Chuỗi như nó xuất hiện trong mã, chưa phân giải.
    pub spec: String,
    pub line: usize,
    /// `#include <...>` của C/C++. Luôn `false` ở các ngôn ngữ khác.
    pub system: bool,
    /// Tên được nhập từ module: `from pkg import a, b as c` cho `["a", "b"]`.
    /// Chỉ Python điền. Tên nào chính là module con thì cũng là một đích —
    /// xem [`crate::resolve::Resolver::submodules`].
    pub names: Vec<String>,
    /// Thư mục mà `sys.path.insert(...)`/`append(...)` đứng trước import này
    /// đã thêm vào đường tìm module, tính tĩnh từ `__file__`. Chỉ Python điền.
    /// Thứ tự là thứ tự Python tìm: mục `insert` mới nhất trước.
    pub py_path: Vec<PyPath>,
    /// Rust: `use` đã đưa đoạn đầu của đường dẫn này vào phạm vi. `net::http::f()`
    /// sau `use crate::net` có `spec` là `crate::net::http::f`, `via` là
    /// `crate::net`: chỉ là phụ thuộc mới khi tới một đích khác `via`.
    pub via: Option<String>,
    /// Rust: các module mà `use …::*` đưa mọi tên vào phạm vi của đường dẫn
    /// này. Chỉ điền khi đoạn đầu không tra được trong file: nó tới từ một
    /// trong các module đó, hoặc là một crate.
    pub globs: Vec<Glob>,
    /// Rust: các module trong file (`self`, `self::a`) mà tên này thuộc về và có
    /// gọi macro: macro đó có thể đã sinh ra tên này.
    pub macros_in: Vec<String>,
    /// Rust: đoạn đầu trùng một tên khác trong phạm vi.
    pub shadow: Shadow,
    /// Rust, khi `shadow` là một tên có đường dẫn: đường dẫn đó. Nó có thể là một
    /// hàm: `use crate::s::redis;` không che crate `redis` trong `use redis::X`.
    ///
    /// Là tên cuối khi nhiều câu `use` nối nhau: `use crate::net; use net::http; use
    /// http::x;` cho `crate::net::http`.
    pub shadowed_by: Option<String>,
    /// Rust: các tên ở giữa của `shadowed_by`, theo thứ tự: `net::http`.
    pub passes: Vec<String>,
    /// Rust: tên đó có hai đường dẫn ở hai nhánh `cfg`; `shadowed_by` là một.
    pub split: bool,
    /// Rust: đi theo một nhánh `cfg` khác của một tên trỏ nhiều nơi. Import không có
    /// cờ này đi theo nhánh kia, nên đích trùng nhau trên một dòng chỉ báo một lần.
    pub other_arm: bool,
    /// Rust: `extern crate a;`, nên `a` là crate dù có module nào trùng tên.
    pub external: bool,
    /// Rust: `use ::a::b`. Từ edition 2018, `a` cũng chắc chắn là crate.
    pub rooted: bool,
    /// Rust: đường dẫn này chỉ là một khả năng, vì macro sinh ra nó không khai triển
    /// được. Là crate thì nói không chắc; là gì khác thì thôi.
    pub unsure: bool,
    /// Rust: điều kiện `cfg` của tên mà đường dẫn này đi qua, để không ghép nó với một
    /// nhánh không bao giờ cùng có.
    pub terms: Terms,
}

/// Rust: đoạn đầu của đường dẫn có trùng một tên không phải crate không. Trùng thì
/// nó chỉ là crate khi `Cargo.toml` khai crate đó.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Shadow {
    #[default]
    None,
    /// Tên kia luôn có: không khai thì chắc chắn không phải crate.
    Always,
    /// Tên kia chỉ có ở một cấu hình: không khai thì không biết.
    Sometimes,
    /// Tên kia nằm sau `#[cfg(not(feature = "x"))]`: crate khai rồi thì không biết
    /// ở cấu hình kia nó có phải crate không.
    Perhaps,
    /// Tên kia khai trong một lời gọi macro ở module `macros_in`: chỉ định nghĩa
    /// của macro nói được nó luôn có, hay chỉ có khi thử nghiệm.
    Wrapped,
}

/// Rust: một câu `use …::*`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Glob {
    /// Module đứng trước `::*`.
    pub path: String,
    /// Có `pub`, kể cả `pub(crate)`.
    pub public: bool,
    pub cfg: Cfg,
    pub terms: Terms,
}

/// Rust: điều kiện `cfg` của một tên, chỉ giữ phần nói được ở cấu hình kia tên đó
/// có là crate không.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Cfg {
    /// `#[cfg(test)]`, `#[cfg(feature = "mock")]`.
    pub test: bool,
    /// `#[cfg(not(feature = "x"))]`: `["x"]`. Tên quá dài thì cắt: mỗi tên khai
    /// sau điều kiện đó giữ một bản.
    pub without: Vec<String>,
    /// Trong bao nhiêu nhánh `cfg_if!` lồng nhau.
    pub branches: u8,
    /// Không cấu hình nào có: `#[cfg(any())]`.
    pub never: bool,
}

/// Một điều kiện `cfg` đơn, đủ để biết hai điều kiện có loại nhau không.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Term {
    /// `target_os` trong `target_os = "linux"`, hay cả điều kiện khi nó không có giá trị.
    pub key: u64,
    pub value: u64,
    /// `false` trong `not(…)`.
    pub yes: bool,
    /// `key` chỉ có một giá trị mỗi lần biên dịch: `target_os`, không phải `feature`.
    pub single: bool,
}

/// Các điều kiện cùng phải đúng. Thiếu vài điều kiện thì chỉ kém chính xác, không sai.
pub type Terms = Rc<[Term]>;

/// Không cấu hình nào có cả hai.
pub fn exclusive(a: &[Term], b: &[Term]) -> bool {
    a.iter().any(|a| {
        b.iter().any(|b| {
            a.key == b.key && if a.value == b.value { a.yes != b.yes } else { a.single && a.yes && b.yes }
        })
    })
}

/// Một tên trùng tên crate có ở những cấu hình nào.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum When {
    /// Luôn có, hay chỗ dùng cũng nằm sau cùng điều kiện.
    #[default]
    Always,
    /// Không biết ở cấu hình kia tên đó có phải crate không.
    Perhaps,
    /// Ở cấu hình kia, tên đó là crate: `redis` chỉ có khi `cfg(test)`.
    Elsewhere,
}

impl Cfg {
    /// Số feature giữ lại.
    const MAX_FEATURES: usize = 4;

    pub fn when(&self, name: &str) -> When {
        // `not(feature = "use-redis")` là chỗ thay cho `redis`; `not(feature =
        // "std")` thì không nói gì về nó.
        if self.test || self.without.iter().any(|f| mentions(f, name)) {
            When::Elsewhere
        } else if self.branches > 0 || !self.without.is_empty() {
            When::Perhaps
        } else {
            When::Always
        }
    }

    pub fn and(&self, other: &Cfg) -> Cfg {
        let mut out = self.clone();
        out.test |= other.test;
        out.never |= other.never;
        out.branches = out.branches.saturating_add(other.branches);
        for f in &other.without {
            if out.without.len() < Self::MAX_FEATURES && !out.without.contains(f) {
                out.without.push(f.clone());
            }
        }
        out
    }
}

/// Tên feature có nhắc tới crate `name`, so theo từ: `use-redis`, `md-5` cho
/// `md5`, `serde1` cho `serde`; `runtime` không nhắc tới `time`.
pub(crate) fn mentions(feature: &str, name: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.split(['-', '_', '/']).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    };
    let name = words(name).concat();
    let feature = words(feature);
    !name.is_empty()
        && (0..feature.len()).any(|from| {
            let mut found = String::new();
            for word in &feature[from..] {
                found.push_str(word);
                if found == name || found.trim_end_matches(|c: char| c.is_ascii_digit()) == name {
                    return true;
                }
                if found.len() > name.len() {
                    break;
                }
            }
            false
        })
}

/// Một thư mục trong `sys.path` do chính file thêm vào.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyPath {
    /// Đường dẫn tương đối với thư mục của file, `/` ngăn cách, có thể mở
    /// đầu bằng `..` (`../lib`). Rỗng là chính thư mục đó.
    pub dir: String,
    /// `insert`: Python tìm ở đây trước các gốc thường. `append`: sau cùng.
    pub front: bool,
}

/// Java: một lớp dùng không qua `import`. Thử lần lượt `specs` (cùng package
/// trước, rồi từng `import p.*`); cái đầu ra file trong repo là đích.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub line: usize,
    pub specs: Vec<String>,
    /// Tên đầy đủ dạng `a.b.Lớp`: ra gói ngoài thì vẫn so với `external`.
    pub qualified: bool,
}

impl Ref {
    pub fn import(&self, spec: &str) -> Import {
        Import::local(spec, self.line)
    }
}

impl Import {
    pub(crate) fn local(spec: impl Into<String>, line: usize) -> Self {
        Import { spec: spec.into(), line, ..Import::default() }
    }
}

impl Lang {
    pub fn for_path(path: &str) -> Option<Lang> {
        let ext = path.rsplit_once('.')?.1;
        Some(match ext {
            // `.vue`: chỉ phần `<script>`, xem [`source_view`].
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "vue" => Lang::TypeScript,
            // `.pyx`, `.pxd`, `.pxi`: Cython, Python cộng thêm `cimport`.
            // `.ipynb`: chỉ ô code, xem [`source_view`].
            "py" | "pyi" | "pyx" | "pxd" | "pxi" | "ipynb" => Lang::Python,
            // `.cu`, `.cuh`: CUDA, tức C++. `.inc` cố ý không có: abseil dùng
            // nó cho C++, nhưng curl dùng cho Makefile và scikit-learn cho
            // reStructuredText.
            "c" | "h" | "cc" | "cpp" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "h++" | "inl"
            | "cu" | "cuh" => Lang::C,
            "rs" => Lang::Rust,
            "go" => Lang::Go,
            "java" => Lang::Java,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::TypeScript => "TypeScript",
            Lang::Python => "Python",
            Lang::C => "C/C++",
            Lang::Rust => "Rust",
            Lang::Go => "Go",
            Lang::Java => "Java",
        }
    }

    fn config(self) -> LexConfig {
        match self {
            Lang::TypeScript => LexConfig {
                char_literals: CharLit::AsString,
                regex_literals: true,
                jsx: true,
                backtick: Backtick::Template,
                cr_line_breaks: true,
                unicode_line_breaks: true,
                ..LexConfig::base()
            },
            Lang::Python => LexConfig {
                line_comments: &["#"],
                block_comment: None,
                triple_quoted: true,
                char_literals: CharLit::AsString,
                path_separator: Some("."),
                fstrings: true,
                cr_line_breaks: true,
                ..LexConfig::base()
            },
            Lang::C => LexConfig {
                preprocessor_includes: true,
                digit_separators: true,
                cpp_raw_strings: true,
                cr_line_breaks: true,
                ..LexConfig::base()
            },
            Lang::Rust => LexConfig {
                nested_block_comment: true,
                raw_hash_strings: true,
                char_literals: CharLit::QuotedOrLifetime,
                path_separator: Some("::"),
                multiline_strings: true,
                ..LexConfig::base()
            },
            Lang::Go => LexConfig {
                backtick: Backtick::Raw,
                ..LexConfig::base()
            },
            // Text block `"""…"""` của Java 15 đọc như chuỗi ba nháy; `'x'`,
            // `'\''` là char literal, luôn đóng. Gộp `a.b.C` thành một từ, cho
            // tên đầy đủ `hipstershop.AdServiceGrpc.AdServiceImplBase`. Số đọc
            // trọn cả hậu tố (`42L`, `0x1F`, `1_000`): không thì `L` thành một
            // tên lớp cùng package.
            Lang::Java => LexConfig {
                triple_quoted: true,
                path_separator: Some("."),
                digit_separators: true,
                cr_line_breaks: true,
                ..LexConfig::base()
            },
        }
    }

    /// Dòng token của `src` theo cấu hình của ngôn ngữ này. Cho phần đọc cấu
    /// hình build viết bằng chính ngôn ngữ đó, như `setup.py`.
    pub fn tokens(self, src: &str) -> Vec<Token> {
        lexer::lex(src, &self.config())
    }

    pub fn imports(self, src: &str) -> Vec<Import> {
        self.scan(src, &[]).imports
    }

    pub fn scan(self, src: &str, needles: &[&str]) -> FileScan {
        self.scan_all(src, &needles.iter().copied().collect(), &[])
    }

    /// Đọc file một lần, lấy import, ký hiệu bị theo dõi, và tên bảng dữ liệu.
    /// Lex là phần tốn nhất, nên không làm nhiều lượt.
    ///
    /// Tên bảng **chỉ** được dò trong chuỗi: `"SELECT ... FROM payments"`,
    /// `knex('payments')`, `db.collection('payments')`. Lý do ở
    /// [`find_tables`].
    pub fn scan_all(self, src: &str, needles: &Needles, tables: &[&str]) -> FileScan {
        self.scan_with(self.config(), src, needles, tables)
    }

    /// Như [`Self::scan_all`], cho `view` là [`source_view`] của file `path`.
    pub fn scan_file(self, path: &str, view: &str, needles: &Needles, tables: &[&str]) -> FileScan {
        self.scan_with(self.config_of(path, view), view, needles, tables)
    }

    /// Như [`Self::tokens`], cho `view` là [`source_view`] của file `path`.
    pub fn tokens_of(self, path: &str, view: &str) -> Vec<Token> {
        lexer::lex(view, &self.config_of(path, view))
    }

    /// `.ts` không có JSX: `<T>x` ở đó luôn là ép kiểu. Không biết đuôi file thì
    /// coi như có.
    fn config_of(self, path: &str, view: &str) -> LexConfig {
        let plain = [".ts", ".mts", ".cts"].iter().any(|e| path.ends_with(e))
            || path.ends_with(".vue") && !view.contains(VUE_JSX);
        LexConfig { jsx: self == Lang::TypeScript && !plain, ..self.config() }
    }

    fn scan_with(self, config: LexConfig, src: &str, needles: &Needles, tables: &[&str]) -> FileScan {
        let (toks, unread_from) = lexer::lex_checked(src, &config);
        let mut refs_cut = false;
        let (imports, refs) = match self {
            Lang::TypeScript => (ts::extract(&toks), Vec::new()),
            Lang::Python => (python::extract(&toks), Vec::new()),
            Lang::C => (clang::extract(&toks), Vec::new()),
            Lang::Rust => (rustlang::extract(&toks), Vec::new()),
            Lang::Go => (golang::extract(&toks), Vec::new()),
            Lang::Java => {
                let (imports, refs, cut) = java::extract(&toks);
                refs_cut = cut;
                (imports, refs)
            }
        };
        let queues = queue::scan(&toks, self, &imports);
        let pipeline = if self == Lang::Python { pipeline::scan(src, &toks, &imports) } else { pipeline::Graph::default() };
        FileScan {
            queues,
            pipeline,
            imports,
            refs,
            refs_cut,
            unread_from,
            symbols: find_symbols(&toks, needles, self),
            tables: find_tables(&toks, tables),
            foreign: foreign::scan(&toks, self),
            rpc: grpc::scan(&toks, self),
            hosts: hosts::scan(&toks, self),
        }
    }
}

/// Package mà một file Java khai (`package a.b;`).
pub fn java_package(toks: &[lexer::Token]) -> Option<String> {
    java::package(toks)
}

/// Một lần gặp ký hiệu bị theo dõi trong mã.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolHit {
    pub symbol: String,
    pub line: usize,
    /// Đây là chỗ **đặt ra** cái tên, không phải chỗ dùng nó.
    ///
    /// Khác biệt này quan trọng hơn vẻ ngoài của nó: `charge` được định nghĩa
    /// trong Payment là bằng chứng Payment có năng lực đó, còn `charge` xuất
    /// hiện trong Payment có thể chỉ là một lời gọi sang chỗ khác. Luôn
    /// `false` với tên bảng dữ liệu, vì chúng được dò trong chuỗi.
    pub defines: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FileScan {
    pub imports: Vec<Import>,
    /// Java: lớp dùng không qua `import` (tên đầy đủ trong mã, tên trần cùng
    /// package hay của `import p.*`). Chỉ thành cạnh khi phân giải ra file
    /// trong repo.
    pub refs: Vec<Ref>,
    /// Java: chạm trần số import hay tham chiếu của một file (TM-72).
    pub refs_cut: bool,
    /// Từ dòng này trở đi file chưa đọc được. Xem [`lexer::lex_checked`].
    pub unread_from: Option<usize>,
    pub symbols: Vec<SymbolHit>,
    pub tables: Vec<SymbolHit>,
    /// Hàm đi qua ranh giới ngôn ngữ — thứ mà câu lệnh import không nói gì.
    pub foreign: foreign::Foreign,
    /// Chỗ gọi stub và chỗ đăng ký server gRPC.
    pub rpc: grpc::Rpc,
    /// Tên máy viết thẳng trong chuỗi.
    pub hosts: hosts::CodeHosts,
    /// Chỗ gửi, nhận qua hàng đợi và pub/sub.
    pub queues: queue::Queues,
    /// Cạnh giữa các bước của đồ thị LangGraph, Airflow khai trong file.
    pub pipeline: pipeline::Graph,
}

/// Tìm tên bảng, **chỉ trong chuỗi**.
///
/// Dò cả trong định danh nghe hấp dẫn hơn — nó sẽ bắt được `prisma.payments`.
/// Nhưng một trường tên `packets` trong struct cũng khớp, mà đó không phải
/// truy cập dữ liệu. Phân biệt hai thứ đó cần thông tin kiểu, và đoán sai sẽ
/// sinh báo động giả ngay trong chính mã của người dùng.
///
/// Chuỗi thì gần như không nhập nhằng: SQL thô, query builder và tên
/// collection đều nằm trong chuỗi. Muốn bắt cả cách truy cập theo thuộc tính
/// của ORM thì khai báo nó thành một nhóm `api` — cỗ máy đó vốn để dò định
/// danh.
fn find_tables(toks: &[Token], needles: &[&str]) -> Vec<SymbolHit> {
    if needles.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for t in toks {
        let (Tok::Str(text) | Tok::SystemStr(text)) = &t.tok else {
            continue;
        };
        for needle in needles {
            if in_text(text, needle) {
                out.push(SymbolHit {
                    symbol: (*needle).to_string(),
                    line: t.line,
                    defines: false,
                });
            }
        }
    }
    out
}

/// Tìm tên bảng trong một chuỗi, theo ranh giới định danh. Nếu không có ranh
/// giới thì bảng `payments` sẽ khớp nhầm trong `payments_archive`.
fn in_text(text: &str, needle: &str) -> bool {
    let bytes = text.as_bytes();
    let n = needle.len();
    let boundary = |c: u8| !(c.is_ascii_alphanumeric() || c == b'_');
    text.match_indices(needle).any(|(at, _)| {
        let before = at == 0 || boundary(bytes[at - 1]);
        let after = at + n == bytes.len() || boundary(bytes[at + n]);
        before && after
    })
}

fn find_symbols(toks: &[Token], needles: &Needles, lang: Lang) -> Vec<SymbolHit> {
    if needles.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Tok::Word(word) = &t.tok else { continue };
        // Tra bảng băm thay vì duyệt từng tên: với vài chục tên và vài triệu
        // token thì duyệt tuyến tính là không chạy nổi.
        if let Some(found) = needles.get(word.as_str()) {
            out.push(SymbolHit {
                symbol: (*found).to_string(),
                line: t.line,
                defines: declares(toks, i, lang),
            });
            continue;
        }
        // `builtins.eval` khớp `eval`, `std::ptr::copy` khớp `copy`. Tên có
        // đường dẫn phía trước thì không bao giờ là chỗ khai báo.
        if let Some(tail) = last_segment(word)
            && let Some(found) = needles.get(tail)
        {
            out.push(SymbolHit {
                symbol: (*found).to_string(),
                line: t.line,
                defines: false,
            });
        }
    }
    out
}

/// Từ khoá mở đầu một khai báo: token ngay sau chúng là tên vừa được đặt ra.
///
/// Danh sách cố ý hẹp. Nhận sót một dạng khai báo thì chỉ mất độ chặt, vì nơi
/// gọi quay về cách đếm cũ; nhận nhầm một lời gọi thành khai báo thì sinh báo
/// động giả ngay trong mã của người dùng.
fn declaring_keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::TypeScript => &[
            "function",
            "class",
            "interface",
            "type",
            "enum",
            "const",
            "let",
            "var",
            "namespace",
        ],
        Lang::Java => &["class", "interface", "enum", "record"],
        Lang::Python => &["def", "class"],
        // Hàm C không có từ khoá mở đầu, nên chỉ nhận được các kiểu dữ liệu.
        Lang::C => &["struct", "union", "enum", "typedef", "class", "namespace"],
        Lang::Rust => &[
            "fn",
            "struct",
            "enum",
            "trait",
            "type",
            "const",
            "static",
            "union",
            "mod",
            "macro_rules",
        ],
        Lang::Go => &["func", "type", "const", "var", "package"],
    }
}

/// Token thứ `at` có phải là một cái tên vừa được đặt ra không.
fn declares(toks: &[Token], at: usize, lang: Lang) -> bool {
    let Some(prev) = at.checked_sub(1).and_then(|i| toks.get(i)) else {
        return false;
    };
    match &prev.tok {
        Tok::Word(keyword) => declaring_keywords(lang).contains(&keyword.as_str()),
        // `func (r *Repo) Save()` — tên phương thức nằm sau ngoặc nhận.
        Tok::Punct(')') => lang == Lang::Go && after_go_receiver(toks, at - 1),
        _ => false,
    }
}

/// Dấu `)` ở vị trí `close` có đóng lại ngoặc nhận của một `func` không.
fn after_go_receiver(toks: &[Token], close: usize) -> bool {
    let mut depth = 0usize;
    for i in (0..=close).rev() {
        match toks[i].tok {
            Tok::Punct(')') => depth += 1,
            Tok::Punct('(') => {
                depth -= 1;
                if depth == 0 {
                    return matches!(
                        i.checked_sub(1).map(|p| &toks[p].tok),
                        Some(Tok::Word(w)) if w == "func"
                    );
                }
            }
            _ => {}
        }
    }
    false
}

fn last_segment(word: &str) -> Option<&str> {
    let dot = word.rfind('.').map(|i| i + 1);
    let colon = word.rfind("::").map(|i| i + 2);
    let at = dot.max(colon)?;
    word.get(at..).filter(|s| !s.is_empty())
}

/// Đọc import của một file, nếu phần mở rộng thuộc ngôn ngữ đã hỗ trợ.
/// Tên mà các câu `use` của một file Rust đưa vào phạm vi, kèm đường dẫn mỗi
/// tên trỏ tới: `pub use error::Error as Failure` cho `("Failure",
/// "error::Error")`. `*` và `as _` không đưa tên nào vào.
///
/// Bộ phân giải đọc chúng ở file gốc crate, để biết `crate::Error` thật ra là
/// `crate::error::Error`.
pub fn rust_bindings(src: &str) -> Vec<(String, String)> {
    rustlang::bindings(&lexer::lex(src, &Lang::Rust.config()))
}

pub use rustlang::{both as both_terms, needs_test, shared_terms, without_test, GlueCall, Pasted, REST, Written, MacroCall, MacroRules, Module, ModuleName, ModuleNames, Placed, UNKNOWN_GLOB};
pub use rustmacro::{is_plain as is_plain_macro, FILE_FUEL as MACRO_FUEL, MacroDef, REPO_FUEL as REPO_MACRO_FUEL};

/// Tên mà một lời gọi macro đưa vào module chứa nó, khi khai triển theo `def`.
/// `None`: không khai triển được, hay hết `fuel` ([`MACRO_FUEL`] cho mỗi file).
pub fn rust_expand(def: &MacroDef, args: &[Token], own: &str, fuel: &mut usize) -> Option<ModuleNames> {
    Some(rustlang::module_names(&def.expand(args, own, fuel)?))
}

/// Đường dẫn và lời gọi macro mà một lời gọi viết ra, khi khai triển theo `def`.
pub fn rust_written(def: &MacroDef, args: &[Token], own: &str, fuel: &mut usize) -> Option<Written> {
    Some(rustlang::written(&def.expand(args, own, fuel)?))
}

/// Các lời gọi macro mà `wanted` nhận trong một file Rust.
pub fn rust_glue_calls(src: &str, wanted: impl Fn(&str) -> bool) -> Vec<GlueCall> {
    rustlang::glue_calls(&lexer::lex(src, &Lang::Rust.config()), wanted)
}

/// Mọi tên ở tầng ngoài cùng của một file Rust mà `use …::*` từ nơi khác có
/// thể lấy: module con, tên nhập bằng `use`, và glob của chính nó.
pub fn rust_module_names(src: &str) -> ModuleNames {
    rustlang::module_names(&lexer::lex(src, &Lang::Rust.config()))
}

/// Một file Rust, đọc thành phạm vi và đường dẫn.
pub(crate) fn rust_file(src: &str, package: &str, conds: &mut rustcfg::Conds) -> rustitems::RustFile {
    let toks = lexer::lex(src, &Lang::Rust.config());
    rustitems::read(&rustlang::join_paths(&toks), package, conds)
}

pub(crate) use rustlang::{from_file_module, names_test};

pub fn imports_for(path: &str, src: &str) -> Option<(Lang, Vec<Import>)> {
    let lang = Lang::for_path(path)?;
    Some((lang, lang.scan_file(path, &source_view(path, src), &Needles::new(), &[]).imports))
}

/// Bước dịch đầu tiên của javac (JLS 3.3): `\uXXXX` (một hay nhiều `u`) đứng
/// sau một số lẻ dấu `\` là ký tự đó, kể cả trong định danh — `\u0063om.acme`
/// là `com.acme`. Không thì tên viết bằng escape lách được luật (TM-71).
/// `\u000a` cũng là xuống dòng thật như javac: nó kết thúc chú thích `//`, nên
/// giữ nguyên thì mã sau nó bị giấu. Số dòng sau đó lệch so với file gốc.
fn java_unicode_escapes(src: &str) -> std::borrow::Cow<'_, str> {
    if !src.contains("\\u") {
        return std::borrow::Cow::Borrowed(src);
    }
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut slashes = 0usize;
    let mut copied = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            slashes += 1;
            i += 1;
            continue;
        }
        if b[i] == b'u' && slashes % 2 == 1 {
            let mut j = i;
            while j < b.len() && b[j] == b'u' {
                j += 1;
            }
            let hex = src.get(j..j + 4).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
            if let Some(c) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32)
            {
                out.push_str(&src[copied..i - 1]);
                out.push(c);
                i = j + 4;
                copied = i;
                // Ký tự vừa giải là `\` thì không mở escape mới (JLS 3.3).
                slashes = 0;
                continue;
            }
        }
        slashes = 0;
        i += 1;
    }
    out.push_str(&src[copied..]);
    std::borrow::Cow::Owned(out)
}

/// Phần mã của một file, để quét. Gần như luôn là cả file.
///
/// Component một file của Vue (`.vue`) là ngoại lệ: mã nằm trong các khối
/// `<script>`, còn `<template>` và `<style>` là HTML và CSS — có chữ như
/// "Don't import './x'", và không có import nào. Mọi thứ ngoài khối script
/// thành khoảng trắng, giữ nguyên dấu xuống dòng để số dòng vẫn đúng với file
/// gốc.
///
/// Notebook (`.ipynb`) cũng vậy: chỉ ô code, mỗi dòng mã ở đúng dòng của nó
/// trong file JSON — xem `notebook.rs`.
pub fn source_view<'a>(path: &str, src: &'a str) -> std::borrow::Cow<'a, str> {
    if path.ends_with(".ipynb") {
        return std::borrow::Cow::Owned(notebook::code_view(src));
    }
    if path.ends_with(".java") {
        return java_unicode_escapes(src);
    }
    if !path.ends_with(".vue") {
        return std::borrow::Cow::Borrowed(src);
    }
    let blank = |s: &str| {
        s.chars()
            .map(|c| if c == '\n' { '\n' } else { ' ' })
            .collect::<String>()
    };
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(open) = rest.find("<script") {
        // Thẻ mở kết thúc ở `>` đầu tiên sau nó.
        let Some(tag_end) = rest[open..].find('>').map(|k| open + k + 1) else {
            break;
        };
        out.push_str(&blank(&rest[..open]));
        if script_lang(&rest[open..tag_end]).is_some_and(|l| matches!(l, "tsx" | "jsx")) {
            out.push_str(VUE_JSX);
        } else {
            out.push_str(&blank("<script"));
        }
        out.push_str(&blank(&rest[open + "<script".len()..tag_end]));
        let body_end = rest[tag_end..]
            .find("</script")
            .map_or(rest.len(), |k| tag_end + k);
        out.push_str(&rest[tag_end..body_end]);
        rest = &rest[body_end..];
    }
    out.push_str(&blank(rest));
    std::borrow::Cow::Owned(out)
}

/// Dấu mà [`source_view`] để lại ở chỗ của `<script lang="tsx">` trong `.vue`, dài
/// đúng bằng `<script`.
const VUE_JSX: &str = "/*jsx*/";

/// Giá trị của `lang` trong thẻ `<script …>`; có thể không có nháy.
fn script_lang(tag: &str) -> Option<&str> {
    tag.match_indices("lang").find_map(|(at, _)| {
        if !tag[..at].ends_with(char::is_whitespace) {
            return None;
        }
        let value = tag[at + "lang".len()..].trim_start().strip_prefix('=')?.trim_start();
        let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
        value.split(|c: char| !c.is_ascii_alphanumeric()).next()
    })
}

pub fn is_supported(path: &str) -> bool {
    Lang::for_path(path).is_some()
}
