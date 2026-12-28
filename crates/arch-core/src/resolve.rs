//! Phân giải chuỗi import thành đường dẫn trong dự án hoặc tên gói.
//!
//! Đây là chỗ dễ sai nhất của cả bộ kiểm chứng, và khác nhau nhiều giữa các
//! ngôn ngữ. Nguyên tắc chung: thứ nào không phân giải được thì **báo ra**,
//! không im lặng bỏ qua. Bỏ sót âm thầm làm người dùng tin rằng không có vi
//! phạm, tệ hơn hẳn việc nói thẳng là chưa biết.

use crate::jsonc;
use crate::scan::lexer::{Tok, Token};
use crate::scan::{Cfg, Glob, GlueCall, Import, Lang, MacroCall, MacroDef, MacroRules, ModuleName, ModuleNames, Pasted, Shadow, Terms, When};
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::rc::Rc;

mod rustmap;
pub use rustmap::RustDep;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Resolved {
    /// File hoặc thư mục trong dự án, tương đối so với gốc, dùng dấu `/`.
    /// Go trỏ tới thư mục vì import của Go là cả package.
    Path(String),
    /// Thư viện bên ngoài. Chỉ tham gia luật khi được khai báo `external`.
    Package(String),
    /// Trông như alias cần cấu hình build mà ta chưa đọc.
    Alias,
    /// Trỏ vào trong chính crate này nhưng không ra file nào: `mod` viết lồng
    /// trong file, hoặc một item của chính file đang xét. Không có cạnh, và
    /// cũng không có gì để báo — trình biên dịch đã bảo đảm đường dẫn này tồn
    /// tại, nên nói "không tìm thấy" chỉ là nói sai.
    Internal,
    /// Đường dẫn tương đối nhưng không tìm thấy gì ở đó.
    Missing,
    /// Rust: tên này có thể là một crate, cũng có thể tới từ `use serde::*` hay
    /// một macro không đọc được, và `Cargo.toml` không khai crate nào giống vậy.
    Uncertain(String),
}

impl Resolved {
    fn path(self) -> Option<String> {
        if let Resolved::Path(path) = self { Some(path) } else { None }
    }
}

/// Import Python có thể đang nạp một module mở rộng viết bằng ngôn ngữ khác —
/// xem [`Resolver::import_targets`]. Chỉ là ứng viên: ghép được với phía
/// native (`#[pymodule]`, `PYBIND11_MODULE`) mới thành cạnh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeImport {
    /// Tên module, đoạn cuối của đường dẫn chấm: thứ phía native đặt tên.
    pub module: String,
    /// Cách viết trong mã.
    pub shown: String,
    /// Module nằm ở đâu: đường dẫn không đuôi, tương đối với gốc. Hai import
    /// cùng chỗ là cùng một module.
    pub at: String,
    /// Có stub `.pyi` ở đúng chỗ đó.
    pub stub: bool,
}

/// Những import module mở rộng được ghép, dạng `(tên module, chỗ)`.
///
/// Phía native chỉ đặt tên module (`_core`), không nói nó nằm trong package
/// nào; điều đó do cấu hình build quyết. Nên khi nhiều chỗ cùng nạp một tên
/// thì phải chọn:
///
/// - Có stub `.pyi` thì stub nói module nằm đâu. `pkgb` import `._core` mà
///   stub nằm trong `pkga` thì `pkgb._core` là thứ khác — file sinh lúc
///   build, hay một import hỏng — và không được ghép.
/// - Không có stub thì mọi import phải trỏ cùng một chỗ. Hai package cùng nạp
///   `_core` của riêng mình thì không biết module native thuộc về bên nào.
pub fn settle_natives<'a>(
    imports: impl IntoIterator<Item = &'a NativeImport>,
) -> HashSet<(&'a str, &'a str)> {
    let mut seen: HashMap<&str, (HashSet<&str>, HashSet<&str>)> = HashMap::new();
    for n in imports {
        let (all, stubs) = seen.entry(n.module.as_str()).or_default();
        all.insert(n.at.as_str());
        if n.stub {
            stubs.insert(n.at.as_str());
        }
    }
    let mut out = HashSet::new();
    for (module, (all, stubs)) in seen {
        let keep = if !stubs.is_empty() {
            stubs
        } else if all.len() == 1 {
            all
        } else {
            HashSet::new()
        };
        out.extend(keep.into_iter().map(|at| (module, at)));
    }
    out
}

/// Một module Python `a/b` có thể là những file này, theo thứ tự. `.pxd` và
/// `.pyx` là của Cython: `cimport` lấy khai báo ở `.pxd`, và một module chỉ có
/// bản `.pyx` vẫn là module sau khi biên dịch.
const PY_MODULE_SUFFIXES: &[&str] = &[".py", "/__init__.py", ".pyi", ".pxd", ".pyx"];

const TS_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "d.ts"];
const JS_TO_TS: &[(&str, &[&str])] =
    &[(".js", &[".ts", ".tsx"]), (".jsx", &[".tsx"]), (".mjs", &[".mts"]), (".cjs", &[".cts"])];
/// Nơi thường đặt header khi `#include "..."` không nằm cạnh file gọi.
const C_INCLUDE_DIRS: &[&str] = &["", "include", "src", "lib"];

/// Header của thư viện chuẩn C, POSIX và Windows. Repo hay có bản thay thế
/// trùng tên — zstd có `wasm-shim/stdio.h`, redis có `msvc_compat/stdint.h` —
/// chỉ dùng cho một đích build. Khớp tên duy nhất vào đó thì mọi file C đều có
/// một cạnh sai tới shim: zstd từng có 363 cạnh như vậy.
const STANDARD_HEADERS: &[&str] = &[
    "assert.h", "complex.h", "ctype.h", "errno.h", "fenv.h", "float.h", "inttypes.h",
    "iso646.h", "limits.h", "locale.h", "math.h", "setjmp.h", "signal.h", "stdalign.h",
    "stdarg.h", "stdatomic.h", "stdbool.h", "stddef.h", "stdint.h", "stdio.h", "stdlib.h",
    "stdnoreturn.h", "string.h", "tgmath.h", "threads.h", "time.h", "uchar.h", "wchar.h",
    "wctype.h", "aio.h", "cpio.h", "dirent.h", "dlfcn.h", "fcntl.h", "fnmatch.h", "glob.h",
    "grp.h", "iconv.h", "langinfo.h", "libgen.h", "monetary.h", "mqueue.h", "netdb.h",
    "nl_types.h", "poll.h", "pthread.h", "pwd.h", "regex.h", "sched.h", "search.h",
    "semaphore.h", "spawn.h", "strings.h", "syslog.h", "tar.h", "termios.h", "ulimit.h",
    "unistd.h", "utime.h", "utmpx.h", "wordexp.h", "alloca.h", "malloc.h", "endian.h",
    "execinfo.h", "getopt.h", "memory.h", "windows.h", "winsock2.h", "ws2tcpip.h", "io.h",
    "process.h", "direct.h", "intrin.h",
];
/// Thư mục header của hệ thống: `<sys/types.h>`, `<netinet/in.h>`.
const STANDARD_HEADER_DIRS: &[&str] = &["sys/", "arpa/", "netinet/", "net/", "linux/", "mach/"];

fn is_standard_header(spec: &str) -> bool {
    STANDARD_HEADERS.contains(&spec) || STANDARD_HEADER_DIRS.iter().any(|d| spec.starts_with(d))
}

/// Giữ những thứ đọc một lần từ đĩa, để không mở lại `go.mod` cho từng import.
pub struct Resolver {
    root: PathBuf,
    /// Mọi module Go trong repo: đường dẫn module → thư mục, dài nhất trước.
    /// Một repo có thể chứa nhiều `go.mod` (etcd có mười bốn); chỉ đọc cái ở
    /// gốc thì mọi import sang module anh em đều thành gói ngoài.
    /// Đọc muộn: đường hook không phải quét cây tìm `go.mod` cho một file
    /// không phải Go.
    go_modules: OnceCell<Vec<(String, String)>>,
    /// Crate trong cùng workspace: tên dùng trong `use` → thư mục `src` của nó.
    /// Thiếu bản đồ này thì mọi phụ thuộc giữa các crate anh em đều bị coi là
    /// gói ngoài, và Rust workspace nào cũng hiện ra là không có quan hệ nào.
    rust_crates: Vec<RustCrate>,
    rust_map: RefCell<rustmap::State>,
    /// Mọi `tsconfig.json` trong dự án, gần nhất trước. Monorepo có nhiều cấu
    /// hình, và alias chỉ có hiệu lực trong phạm vi cấu hình chứa file gọi.
    ts_configs: Vec<TsConfig>,
    /// Gói trong workspace npm: tên trong `package.json` → thư mục của nó.
    /// Thiếu bản đồ này thì mọi phụ thuộc giữa các gói anh em đều bị coi là
    /// gói ngoài, và monorepo nào cũng hiện ra là không có quan hệ nào — chỗ
    /// mà luật kiến trúc cần nhất.
    ///
    /// Đọc muộn như `c_includes`: chỉ cần tới khi gặp một import không tương
    /// đối và không khớp alias nào, nên repo không phải TypeScript không tốn
    /// gì cả.
    npm_packages: OnceCell<Vec<(String, String)>>,
    /// Thư mục có thể là gốc chạy của một chương trình Python: gốc repo, và
    /// thư mục có `pyproject.toml`, `setup.py`, `setup.cfg`, `manage.py`. Đọc
    /// muộn, và một lượt quét cây dùng cho cả `py_roots` lẫn `extensions`.
    py_projects: OnceCell<Vec<String>>,
    /// Gốc import của Python, tra theo tên cấp cao nhất. Xem [`find_py_roots`].
    /// Đọc muộn như `npm_packages`.
    py_roots: OnceCell<PyRoots>,
    /// Extension mà `setup.py` khai — xem [`Extensions`].
    extensions: OnceCell<Extensions>,
    /// Thư mục include mà build của C/C++ khai báo. Đọc muộn: repo không có
    /// file C nào thì không phải quét tìm `Makefile` làm gì.
    c_includes: OnceCell<Vec<String>>,
    /// File C/C++ trong repo theo tên file, chỉ dựng khi build không khai thư
    /// mục include nào. Xem [`Resolver::c_unique`].
    c_files: OnceCell<HashMap<String, Vec<String>>>,
    /// File `.java` của repo, đọc muộn. Xem [`JavaIndex`].
    java: OnceCell<JavaIndex>,
    /// Package mà mỗi file Java đã hỏi khai ở câu `package`.
    java_packages: RefCell<HashMap<String, Option<String>>>,
    /// Tên thật trong những thư mục đã dò, để kiểm hoa thường. Xem [`exact_case`].
    listing: RefCell<Listing>,
    /// File gốc crate của từng gói Rust, theo thư mục gói. Đọc một lần.
    rust_roots: RefCell<HashMap<String, Rc<Vec<RootFile>>>>,
    /// Tên ở tầng ngoài cùng của từng file đã bị `use …::*` trỏ tới.
    module_names: RefCell<HashMap<String, Rc<ModuleNames>>>,
    /// `(file, module)` → tên mà các macro gọi trong đó sinh ra.
    generated: RefCell<HashMap<(String, String), Rc<Generated>>>,
    /// Thư mục `src` của crate → các `macro_rules!` khai trong đó.
    macros: RefCell<HashMap<String, Rc<MacroIndex>>>,
    /// Số bước khai triển macro còn lại của mỗi file.
    macro_fuel: RefCell<HashMap<String, usize>>,
    /// Số bước còn lại của cả lần quét.
    repo_fuel: Cell<usize>,
    macro_defs: RefCell<HashMap<(String, String, String), MacroDefs>>,
    /// Như `repo_fuel`, cho [`Self::macro_imports`].
    glue_fuel: Cell<usize>,
    /// `(file viết câu use, đường dẫn trước `::*`)` → module.
    glob_modules: RefCell<HashMap<(String, String), Resolved>>,
    glob_targets: RefCell<HashMap<(String, String), GlobTarget>>,
    /// Gói có dùng edition 2015 không, theo thư mục `src` của gói.
    edition_2015: RefCell<HashMap<String, bool>>,
    /// Tên crate mà mỗi gói dùng được, theo thư mục `src` của gói. Đọc một lần.
    rust_deps: RefCell<HashMap<String, HashSet<String>>>,
    /// Theo thư mục `src`: tên dùng trong mã → tên gói, khi `Cargo.toml` đổi tên.
    rust_packages: RefCell<HashMap<String, Rc<Packages>>>,
    /// Số bước [`Resolver::through`] đã đi.
    through_steps: Cell<usize>,
    /// Như trên, khi đang đi theo nhánh `cfg` khác: xem [`Self::on_arm`]. Tính riêng
    /// cho `arm_file`, để kết quả của một file không tùy những file quét trước nó.
    arm_steps: Cell<usize>,
    arm_file: RefCell<String>,
    in_arm: Cell<bool>,
    modules_at: RefCell<ModulesAt>,
    /// Gốc crate của từng file đã hỏi. Một file có nhiều câu `use`.
    crate_of: RefCell<HashMap<String, Option<CrateRoot>>>,
    /// Đã đọc một file có tên khai ở nhiều nhánh `cfg`: xem [`Self::every_arm`].
    has_arms: Cell<bool>,
    /// Tên mà một file gốc crate đưa vào phạm vi bằng `use`. Đọc một lần.
    root_bindings: RefCell<HashMap<String, Bindings>>,
    /// `(file gốc, đường dẫn từ gốc)` → đích, xem [`Self::root_inside`].
    root_items: RefCell<RootItems>,
    presence: RefCell<HashMap<String, Rc<Presence>>>,
    /// File → các `mod` có `#[path]` trỏ tới nó: `(file viết, module)`. Xem
    /// [`Resolver::mounted_twice`].
    path_sites: OnceCell<Option<PathSites>>,
    /// File → các tên mà nó viết `mod tên;`.
    declared: RefCell<HashMap<String, HashSet<String>>>,
    /// Xem [`Resolver::alternatives`].
    alternatives: RefCell<HashMap<String, Rc<Alternatives>>>,
    is_file: RefCell<HashMap<String, bool>>,
    is_dir: RefCell<HashMap<String, bool>>,
    file_mods: RefCell<HashMap<String, Rc<FileMods>>>,
    placements: RefCell<HashMap<String, Placements>>,
    /// Theo thư mục gốc của crate: các file mà `#[path]` ở đó chỉ tới.
    mounts: RefCell<HashMap<String, Rc<Mounts>>>,
    mounted: RefCell<HashMap<String, Option<Mount>>>,
    /// Đang gom các đích khác của một đường dẫn: xem [`Self::other_places`].
    others: RefCell<Option<Vec<String>>>,
    /// Đã gặp một đường dẫn có nhiều đích như thế.
    has_others: Cell<bool>,
}

/// Các đường dẫn, và đã đọc hết chưa. Xem [`Resolver::glued`].
type Glued = (Vec<Pasted>, bool);

/// Số chỗ khai `mod` của một file.
enum Sites {
    One,
    Many,
    ManyCrates,
}

#[derive(Default)]
struct PathSites {
    at: HashMap<String, HashSet<(String, String)>>,
    /// `(thư mục, tên)` → các file đặt bằng `#[path]` ở đó mà có viết `mod tên`.
    plain: HashMap<(String, String), Vec<String>>,
}

/// Một file nào đó ở crate khác, xem [`Resolver::viewer`].
const OUTSIDE: &str = "\0";

/// `(module chứa, file)` → các file khác của cùng một `mod`.
type Alternatives = HashMap<(String, String), Vec<String>>;

/// Xem [`Resolver::root_items`].
type RootItems = HashMap<(String, String), Rc<Vec<(Resolved, Terms)>>>;

/// Các `mod` viết trong một file, đọc theo chữ nên không phải tách token.
#[derive(Default)]
struct FileMods {
    names: HashSet<String>,
    /// Có thể có `#[path = "…"]`.
    places: bool,
    /// Có `macro_rules!`.
    macros: bool,
}

/// Một module có `#[path]`: `self::a::b` của file viết nó.
struct Placement {
    /// Tương đối với gốc repo, theo thứ tự viết, kèm điều kiện `cfg`.
    files: Vec<(String, Terms)>,
    /// Có cấu hình mà module ở chỗ thường lệ.
    plain: bool,
    /// Khi là `mod` viết lồng: thư mục chứa module con của nó.
    dir: Option<String>,
}

type Placements = Rc<HashMap<String, Placement>>;

#[derive(Default)]
struct Mounts {
    /// File → module mà nó là thân: `(file viết #[path], module chứa, điều kiện)`.
    at: HashMap<String, (String, String, Terms)>,
    /// Thư mục → các file đặt bằng `#[path]` nằm trong đó.
    in_dir: HashMap<String, Vec<String>>,
}

/// Module chứa một file không nằm ở chỗ thường lệ.
#[derive(Clone)]
struct Mount {
    file: String,
    inner: String,
    /// Chính file đó đặt bằng `#[path]`: module con của nó nằm cùng thư mục.
    by_path: bool,
    terms: Terms,
}

/// Khi nào một file có mặt trong crate của nó.
#[derive(Default)]
struct Presence {
    /// Điều kiện `cfg` của mọi `mod` dẫn từ gốc crate tới nó. Thiếu vài điều kiện thì
    /// chỉ kém chính xác.
    terms: Terms,
    /// Các file trên đường đó, kể cả nó.
    chain: HashSet<String>,
    /// File trên cùng của đường đi `super` từ file này: thường là gốc crate.
    top: String,
}

/// `(tên, đường dẫn)` mà một file đưa vào phạm vi. Xem [`crate::scan::rust_bindings`].
type Bindings = Rc<Vec<(String, String)>>;

/// Tên macro → `(file, bản khai)`.
type MacroIndex = HashMap<String, Vec<(String, MacroRules)>>;

/// Một file gốc crate trong gói: `src/lib.rs`, `src/main.rs`, mỗi binary, mỗi
/// test, ví dụ, bench, và những đường dẫn khai trong `Cargo.toml`.
struct RootFile {
    file: String,
    /// Nơi các module con của nó nằm: thư mục chứa file gốc.
    dir: String,
    lib: bool,
}

/// Crate chứa một file Rust.
#[derive(Clone)]
struct CrateRoot {
    /// `None` khi gói không có file gốc nào ở chỗ quen thuộc: module vẫn tìm
    /// trong `dir` như trước, chỉ item ở gốc là không có đích.
    file: Option<String>,
    dir: String,
}

/// Các bản khai của một macro, kèm tên thay cho `$crate` trong thân nó.
type MacroDefs = Rc<Vec<(Rc<MacroDef>, String)>>;

/// `(file khai, định nghĩa)`.
type FoundMacros = Vec<(String, Rc<MacroDef>)>;

/// Số bản khai trùng tên của một macro được xét.
const MAX_MACRO_DEFS: usize = 16;

/// Re-export của re-export thì đi tiếp; `pub use crate::X` trỏ vào chính nó
/// thì dừng ở đây.
const MAX_REEXPORT_DEPTH: usize = 3;
/// Số `use …::*` lần theo cho một tên, kể cả glob của glob.
const MAX_GLOB_STEPS: usize = 64;

/// Xem [`Resolver::glob_target`].
enum Generates {
    Yes(ModuleName),
    /// Có lời gọi không khai triển được. `true`: tên này đứng ở chỗ của một tên
    /// module; `false`: chỉ ghép được từ chữ trong đó.
    Maybe(bool),
    No,
}

#[derive(Default)]
struct Generated {
    names: HashMap<String, ModuleName>,
    globs: Vec<Glob>,
    /// Điều kiện của các glob không phải lúc nào cũng có, theo đường dẫn.
    glob_cfgs: HashMap<String, Cfg>,
    /// Từ các lời gọi không khai triển được: chữ ở chỗ của tên module, và mọi chữ
    /// (viết thường, bỏ `_`) mà một tên có thể được ghép từ đó.
    unread_names: HashSet<String>,
    /// Tên trong các lời gọi quá dài để khai triển.
    long: HashSet<String>,
    ///
    /// `true`: chữ gốc viết khác, như `Redis`, nên cả tên `redis` cũng có thể là
    /// nó đổi kiểu chữ. Còn chữ `redis` không ở chỗ của tên module thì không.
    unread_words: HashMap<String, bool>,
    /// `unread_words` xếp thứ tự, bỏ chữ có chữ khác là phần đầu của nó: tra một
    /// tên chỉ cần tìm nhị phân ở mỗi vị trí.
    pieces: Vec<(String, bool)>,
}

/// Chữ ngắn hơn thế này thì tên nào cũng chứa.
const MIN_PIECE: usize = 3;

impl Generated {
    fn index_words(&mut self) {
        let mut words: Vec<_> = self.unread_words.drain().collect();
        words.sort_unstable();
        for (word, changed) in words {
            if self.pieces.last().is_none_or(|(last, _)| !word.starts_with(last)) {
                self.pieces.push((word, changed));
            }
        }
    }

    /// `name` (đã bỏ `_`) có thể ghép từ một trong các chữ đó.
    fn pieced(&self, name: &str) -> bool {
        name.char_indices().any(|(at, _)| {
            let rest = &name[at..];
            let next = self.pieces.partition_point(|(w, _)| w.as_str() <= rest);
            next.checked_sub(1).map(|k| &self.pieces[k]).is_some_and(|(w, changed)| {
                rest.starts_with(w.as_str()) && (*changed || w.len() < name.len())
            })
        })
    }

    fn unread(&mut self, call: &MacroCall) {
        if call.long {
            self.long.extend(call.names.iter().cloned());
        }
        self.unread_names.extend(call.names.iter().cloned());
        for t in &call.args {
            if let Tok::Word(w) = &t.tok
                && !w.contains("::")
                && w.len() >= MIN_PIECE
            {
                let flat = w.replace('_', "").to_lowercase();
                let changed = flat != *w;
                *self.unread_words.entry(flat).or_default() |= changed;
            }
        }
    }
}

#[derive(Debug, Clone)]
enum GlobTarget {
    /// File, và module trong file đó: `self` hay `self::a::b`.
    Module(String, String),
    /// Tên khác của một module: tra tiếp đường dẫn này từ file này.
    Alias(String, String),
    Unknown,
}

/// Kết quả của [`Resolver::through`].
enum Reach {
    Found(Resolved),
    /// Tới được module, và tên không dẫn ra file nào khác.
    Nothing,
    /// Đường dẫn không phải module trong repo: kiểu, crate ngoài.
    NotModule,
    /// Đứt giữa đường: `#[path]`, macro, hai nhánh `cfg`, hay quá dài.
    Broken,
}

#[derive(Clone)]
enum ModuleAt {
    Module(Rc<Place>),
    NotModule,
    Broken,
}

/// Module mà một đường dẫn trỏ tới: `path` viết trong `file` là đường dẫn cuối
/// cùng, `own` và `inner` như ở [`GlobTarget::Module`].
struct Place {
    file: String,
    path: String,
    own: String,
    inner: String,
}

/// Số module mà [`Resolver::through`] xét cho một đường dẫn: đủ cho module gom hơn
/// trăm glob.
const MAX_THROUGH: usize = 256;

/// Số đoạn đầu của một đường dẫn được đọc để tìm tên khai ở nhiều nhánh `cfg`.
const MAX_PARTS: usize = 16;

type ModulesAt = HashMap<(String, String), ModuleAt>;

/// `rest` rỗng thì là chính `path`.
fn join_path(path: &str, rest: &str) -> String {
    if rest.is_empty() { path.to_string() } else { format!("{path}::{rest}") }
}

/// Tên thật của các mục trong từng thư mục đã đọc. `None`: không đọc được.
pub(crate) type Listing = HashMap<PathBuf, Option<HashSet<OsString>>>;

/// `rel` có tồn tại với **đúng** cách viết hoa thường đó không.
///
/// `Path::is_file()` hỏi hệ thống file, và ổ mặc định của macOS (cả Windows)
/// không phân biệt hoa thường: `src/Error.rs` "có" khi trên đĩa chỉ có
/// `src/error.rs`. Linux thì không. Cùng một commit `rusqlite`, `init
/// --from-code` từng sinh 12 luật `allow` trên macOS và 11 trên CI Linux, vì
/// `use crate::{Error, Result}` được "tìm thấy" là file `src/Error.rs`. Luật
/// sinh ở máy này đem sang máy kia thành một luật không bao giờ áp được, hoặc
/// một vi phạm mà máy kia không thấy.
///
/// Mọi ngôn ngữ đã hỗ trợ đều phân biệt hoa thường khi import — Python kể cả
/// trên macOS — nên cách viết có thật trên đĩa là cách viết duy nhất được nhận.
/// Chỉ gọi sau khi `is_file`/`is_dir` đã trả "có": phần lớn lần dò trượt ngay
/// ở đó, không phải đọc thư mục nào.
pub(crate) fn exact_case(root: &Path, rel: &str, listing: &mut Listing) -> bool {
    let mut dir = root.to_path_buf();
    for part in rel.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                dir.pop();
                continue;
            }
            _ => {}
        }
        let names = listing.entry(dir.clone()).or_insert_with(|| {
            std::fs::read_dir(&dir)
                .ok()
                .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        });
        if !names.as_ref().is_some_and(|n| n.contains(OsStr::new(part))) {
            return false;
        }
        dir.push(part);
    }
    true
}

/// Phần `paths` của một `tsconfig.json`, đã mở sẵn `extends`.
struct TsConfig {
    /// Thư mục chứa file cấu hình, tương đối so với gốc dự án.
    dir: String,
    /// Nơi các mẫu trong `paths` được tính từ đó.
    base: String,
    /// Mẫu đã tách quanh dấu `*`: tiền tố, hậu tố, danh sách đích.
    patterns: Vec<(String, String, Vec<String>)>,
}

impl Resolver {
    pub fn new(root: &Path) -> Self {
        Resolver {
            root: root.to_path_buf(),
            go_modules: OnceCell::new(),
            rust_crates: find_rust_crates(root),
            rust_map: RefCell::default(),
            ts_configs: find_ts_configs(root),
            npm_packages: OnceCell::new(),
            py_projects: OnceCell::new(),
            py_roots: OnceCell::new(),
            extensions: OnceCell::new(),
            c_includes: OnceCell::new(),
            c_files: OnceCell::new(),
            java: OnceCell::new(),
            java_packages: RefCell::new(HashMap::new()),
            listing: RefCell::new(HashMap::new()),
            rust_roots: RefCell::new(HashMap::new()),
            rust_deps: RefCell::new(HashMap::new()),
            rust_packages: RefCell::new(HashMap::new()),
            through_steps: Cell::new(0),
            arm_steps: Cell::new(0),
            arm_file: RefCell::new(String::new()),
            in_arm: Cell::new(false),
            modules_at: RefCell::new(HashMap::new()),
            module_names: RefCell::new(HashMap::new()),
            generated: RefCell::new(HashMap::new()),
            macros: RefCell::new(HashMap::new()),
            macro_fuel: RefCell::new(HashMap::new()),
            repo_fuel: Cell::new(crate::scan::REPO_MACRO_FUEL),
            macro_defs: RefCell::new(HashMap::new()),
            glue_fuel: Cell::new(crate::scan::REPO_MACRO_FUEL),
            glob_modules: RefCell::new(HashMap::new()),
            glob_targets: RefCell::new(HashMap::new()),
            edition_2015: RefCell::new(HashMap::new()),
            crate_of: RefCell::new(HashMap::new()),
            has_arms: Cell::new(false),
            root_bindings: RefCell::new(HashMap::new()),
            root_items: RefCell::new(HashMap::new()),
            presence: RefCell::new(HashMap::new()),
            path_sites: OnceCell::new(),
            declared: RefCell::new(HashMap::new()),
            alternatives: RefCell::new(HashMap::new()),
            is_file: RefCell::new(HashMap::new()),
            is_dir: RefCell::new(HashMap::new()),
            file_mods: RefCell::new(HashMap::new()),
            placements: RefCell::new(HashMap::new()),
            mounts: RefCell::new(HashMap::new()),
            mounted: RefCell::new(HashMap::new()),
            others: RefCell::new(None),
            has_others: Cell::new(false),
        }
    }

    pub fn resolve(&self, lang: Lang, importer: &str, import: &Import) -> Resolved {
        self.arms_of(importer);
        if import.other_arm && self.arms_spent() {
            return Resolved::Internal;
        }
        self.on_arm(import.other_arm, || self.resolve_import(lang, importer, import))
    }

    fn resolve_import(&self, lang: Lang, importer: &str, import: &Import) -> Resolved {
        let spec = import.spec.as_str();
        match lang {
            Lang::TypeScript => self.typescript(importer, spec),
            Lang::Python => self.python(importer, spec, &import.py_path),
            Lang::C => self.c(importer, spec, import.system),
            Lang::Rust => {
                let found = self.rust_import(importer, import);
                if import.unsure {
                    return match found {
                        Resolved::Package(name) => Resolved::Uncertain(name),
                        _ => Resolved::Internal,
                    };
                }
                // `use` đã tính đích này rồi: không báo lần hai.
                match &import.via {
                    Some(via)
                        if self.rust(importer, via) == found
                            && !(matches!(found, Resolved::Path(_)) && self.in_scope_only(importer, via)) =>
                    {
                        // `use crate::prelude::api; api::x::y()`: cả hai ra
                        // `prelude.rs`, nhưng câu sau còn tới `api/x.rs`.
                        let rest = spec.strip_prefix(via.as_str()).and_then(|r| r.strip_prefix("::"));
                        match rest.map(|rest| self.through(importer, importer, via, rest)) {
                            Some(Reach::Found(further @ Resolved::Path(_))) if further != found => further,
                            _ => Resolved::Internal,
                        }
                    }
                    _ => found,
                }
            }
            Lang::Go => self.go(spec),
            Lang::Java => self.java(importer, spec),
        }
    }

    fn exists(&self, rel: &str) -> bool {
        self.known(&self.is_file, rel, |r| r.root.join(rel).is_file() && r.exact(rel))
    }

    fn dir_exists(&self, rel: &str) -> bool {
        self.known(&self.is_dir, rel, |r| r.root.join(rel).is_dir() && r.exact(rel))
    }

    /// Mỗi import hỏi vài đường dẫn, và nhiều import hỏi cùng một đường.
    fn known(&self, cache: &RefCell<HashMap<String, bool>>, rel: &str, ask: impl FnOnce(&Self) -> bool) -> bool {
        const MAX_KNOWN: usize = 1 << 17;

        if let Some(found) = cache.borrow().get(rel) {
            return *found;
        }
        let found = ask(self);
        let mut cache = cache.borrow_mut();
        if cache.len() < MAX_KNOWN {
            cache.insert(rel.to_string(), found);
        }
        found
    }

    fn exact(&self, rel: &str) -> bool {
        exact_case(&self.root, rel, &mut self.listing.borrow_mut())
    }

    fn first_file(&self, candidates: impl IntoIterator<Item = String>) -> Option<String> {
        candidates.into_iter().find(|c| self.exists(c))
    }

    // ---- TypeScript ----

    fn typescript(&self, importer: &str, spec: &str) -> Resolved {
        if is_relative(spec) {
            let Some(base) = join(dir_of(importer), spec) else {
                return Resolved::Missing;
            };
            let mut candidates = vec![base.clone()];
            for (from, tos) in JS_TO_TS {
                if let Some(stem) = base.strip_suffix(from) {
                    candidates.extend(tos.iter().map(|to| format!("{stem}{to}")));
                }
            }
            candidates.extend(TS_EXTENSIONS.iter().map(|e| format!("{base}.{e}")));
            candidates.extend(TS_EXTENSIONS.iter().map(|e| format!("{base}/index.{e}")));
            return self.first_file(candidates).map_or(Resolved::Missing, Resolved::Path);
        }
        if let Some(found) = self.ts_alias(importer, spec) {
            return found;
        }
        if let Some(found) = self.npm_workspace(spec) {
            return found;
        }
        // Gói có phạm vi luôn là `@scope/name`, nên phạm vi rỗng là alias —
        // tới đây nghĩa là không có `tsconfig.json` nào khai báo nó.
        if spec.starts_with("@/") || spec.starts_with("~/") || spec.starts_with('#') {
            return Resolved::Alias;
        }
        if spec.starts_with('/') {
            return Resolved::Alias;
        }
        Resolved::Package(npm_package(spec))
    }

    /// Gói anh em trong cùng workspace. Lấy tên gói dài nhất khớp, vì
    /// `@acme/core` và `@acme/core-utils` có thể cùng tồn tại.
    fn npm_workspace(&self, spec: &str) -> Option<Resolved> {
        let (name, dir) = self
            .npm_packages
            .get_or_init(|| find_npm_packages(&self.root))
            .iter()
            .filter(|(name, _)| spec == name || spec.starts_with(&format!("{name}/")))
            .max_by_key(|(name, _)| name.len())?;

        let subpath = spec[name.len()..].trim_start_matches('/');
        let base = if subpath.is_empty() { dir.clone() } else { format!("{dir}/{subpath}") };
        let mut candidates = vec![base.clone()];
        candidates.extend(TS_EXTENSIONS.iter().map(|e| format!("{base}.{e}")));
        candidates.extend(TS_EXTENSIONS.iter().map(|e| format!("{base}/index.{e}")));
        candidates.extend(TS_EXTENSIONS.iter().map(|e| format!("{base}/src/index.{e}")));
        // Không lần ra được file vào thì đích vẫn là gói đó; thư mục của nó đủ
        // để biết nó thuộc component nào.
        Some(Resolved::Path(self.first_file(candidates).unwrap_or_else(|| dir.clone())))
    }

    /// Thử các mẫu trong `tsconfig.json` gần file gọi nhất. `None` nghĩa là
    /// không mẫu nào khớp, để nơi gọi xét tiếp như gói thường.
    fn ts_alias(&self, importer: &str, spec: &str) -> Option<Resolved> {
        for config in self.ts_configs.iter().filter(|c| within(&c.dir, importer)) {
            for (prefix, suffix, targets) in &config.patterns {
                let Some(captured) = capture(spec, prefix, suffix) else { continue };
                for target in targets {
                    let filled = target.replace('*', captured);
                    let Some(base) = join(&config.base, &filled) else { continue };
                    let mut candidates = vec![base.clone()];
                    candidates.extend(TS_EXTENSIONS.iter().map(|e| format!("{base}.{e}")));
                    candidates
                        .extend(TS_EXTENSIONS.iter().map(|e| format!("{base}/index.{e}")));
                    if let Some(found) = self.first_file(candidates) {
                        return Some(Resolved::Path(found));
                    }
                }
                // Mẫu khớp nhưng không ra file: alias có thật, đích thì không.
                return Some(Resolved::Missing);
            }
        }
        None
    }

    // ---- Python ----

    /// Import tuyệt đối tính từ gốc nào thì tuỳ chương trình chạy từ đâu.
    /// Thử trước các package chứa chính file gọi, sâu nhất trước — `tests` của
    /// một package là `tests` của nó, không phải của package bên cạnh. Rồi mới
    /// tới các package còn lại, và ở đó tên phải là duy nhất: hai package cùng
    /// có `shared` thì đoán một cái là có thể sinh cạnh sai.
    ///
    /// `py_path`: thư mục mà chính file thêm vào `sys.path` trước import này
    /// (xem [`crate::scan::PyPath`]). Mục `insert` thử trước mọi gốc, mục
    /// `append` thử sau cùng — đúng thứ tự Python tìm.
    fn python(&self, importer: &str, spec: &str, py_path: &[crate::scan::PyPath]) -> Resolved {
        if let Some(rest) = spec.strip_prefix('.') {
            return self.python_relative(importer, rest);
        }
        let path = spec.replace('.', "/");
        let top = spec.split('.').next().unwrap_or(spec);
        let added = |front: bool| -> Option<String> {
            py_path
                .iter()
                .filter(|p| p.front == front)
                .filter_map(|p| sys_path_base(importer, &p.dir))
                .find_map(|base| self.python_in([base.as_str()], &path))
        };
        if let Some(found) = added(true) {
            return Resolved::Path(found);
        }
        let roots = self.py_roots();
        // `os`, `numpy`: không gốc nào có tên này, khỏi hỏi hệ thống file.
        let Some(bases) = roots.get(top) else {
            return match added(false) {
                Some(found) => Resolved::Path(found),
                None => Resolved::Package(top.to_string()),
            };
        };
        let (mut own, others): (Vec<_>, Vec<_>) =
            bases.iter().partition(|(project, _)| within(project, importer));
        // Ổn định: trong cùng một package giữ thứ tự gốc, `src/`, `lib/`.
        own.sort_by_key(|(project, _)| std::cmp::Reverse(project.len()));

        if let Some(found) = self.python_in(own.iter().map(|(_, b)| b.as_str()), &path) {
            return Resolved::Path(found);
        }
        let mut found: Vec<String> =
            others.iter().filter_map(|(_, b)| self.python_in([b.as_str()], &path)).collect();
        found.dedup();
        if let [one] = found.as_slice() {
            return Resolved::Path(one.clone());
        }
        if let Some(found) = added(false) {
            return Resolved::Path(found);
        }
        // Không tìm thấy trong dự án thì đây là gói bên thứ ba. Với import
        // tuyệt đối, hai khả năng đó không phân biệt được.
        Resolved::Package(top.to_string())
    }

    /// Những tên trong `from pkg import a, b` mà chính chúng là module con.
    ///
    /// Python nạp cả `pkg/a.py`, không riêng `pkg/__init__.py`, và module con
    /// có thể nằm ở component khác: `from app import core` từ `app/web`, hay
    /// `from google.cloud import exceptions` qua namespace PEP 420 chung của
    /// nhiều distribution. Chỉ phân giải tới `pkg` thì đích thật biến mất —
    /// trên 9 repo của bộ đo, 171 lần. Tên chỉ là hàm hay lớp thì không ra file
    /// nào, và không có gì để báo.
    ///
    /// `base` là kết quả phân giải của chính `import`. Gói ngoài hay đường dẫn
    /// không tồn tại thì không có module con nào trong dự án.
    pub fn submodules(
        &self,
        lang: Lang,
        importer: &str,
        import: &Import,
        base: &Resolved,
    ) -> Vec<String> {
        self.import_targets(lang, importer, import, base).0
    }

    /// Như [`Self::submodules`], cộng thêm những module mà import này nạp nhưng
    /// trong dự án **không có mã Python nào** cho nó: không có file, hoặc chỉ
    /// có stub `.pyi`. Đó là ứng viên module mở rộng — xem [`NativeImport`]
    /// và [`settle_natives`].
    ///
    /// Chỉ xét module nằm trong một package của chính dự án: `torch._C` là
    /// module mở rộng của PyTorch, không phải `_C` của repo này.
    ///
    /// Gộp chung một hàm vì cả hai cùng dò từng tên trong `from pkg import a,
    /// b`; dò hai lượt là gấp đôi phần tốn nhất.
    pub fn import_targets(
        &self,
        lang: Lang,
        importer: &str,
        import: &Import,
        base: &Resolved,
    ) -> (Vec<String>, Vec<NativeImport>) {
        let (mut out, natives) = self.own_targets(lang, importer, import, base);
        if lang == Lang::Rust {
            out.extend(self.arm_targets(importer, import));
            let mut seen = HashSet::new();
            out.retain(|p| *base != Resolved::Path(p.clone()) && seen.insert(p.clone()));
        }
        (out, natives)
    }

    /// Rust: những file mà `import` tới được qua một tên khai ở nhiều nhánh `cfg`,
    /// ngoài đích của [`Self::own_targets`]. Có thể gồm cả đích đó. Hỏi sau khi đã
    /// phân giải mọi import của file, vì lúc đó mới biết có tên nào như thế.
    pub fn arm_targets(&self, importer: &str, import: &Import) -> Vec<String> {
        self.arms_of(importer);
        if self.arms_spent() || import.unsure {
            return Vec::new();
        }
        self.on_arm(true, || {
            let mut out = self.other_places(importer, import);
            self.root_arms(importer, &import.spec, &mut out);
            if self.has_arms.get() {
                self.rust_walk(importer, import, Some(&mut out));
                if let Some(via) = &import.via
                    && let Some(rest) = import.spec.strip_prefix(via.as_str()).and_then(|r| r.strip_prefix("::"))
                {
                    self.every_arm(importer, importer, via, rest, &import.terms, &mut out);
                }
            }
            let name = import.spec.trim_start_matches("::").split("::").next().unwrap_or_default();
            let viewer = self.viewer(importer, name);
            out.retain(|target| self.may_coexist(viewer, target));
            out
        })
    }

    /// Có cấu hình nào mà `importer` thấy được `target` không. Khác crate thì cờ khác, trừ
    /// `test`: crate mà crate khác dùng không bao giờ được dịch với `cfg(test)`.
    fn may_coexist(&self, importer: &str, target: &str) -> bool {
        // `lib.rs` và `main.rs` cùng thư mục: không biết file là của crate nào.
        let root = |f: &str| self.crate_root(f).map(|r| r.dir);
        let Some(to) = root(target).filter(|_| target.ends_with(".rs")) else { return true };
        let there = self.presence(target);
        if root(importer).is_none_or(|from| from != to) {
            return !crate::scan::needs_test(&there.terms);
        }
        !crate::scan::exclusive(&there.terms, &there.terms) && !crate::scan::exclusive(&there.terms, &self.known_terms(importer))
    }

    /// Điều kiện chắc chắn đúng ở mọi crate có `file`.
    fn known_terms(&self, file: &str) -> Terms {
        let here = self.presence(file);
        let terms = here.terms.clone();
        let Some(root) = self.crate_root(file).filter(|_| !terms.is_empty()) else { return terms };
        // `crate::` tính từ `lib.rs`, mà file do `main.rs` khai: điều kiện ở đó không nói gì
        // về các nhánh của `lib.rs`.
        if self.is_root(&here.top) && root.file.as_ref() != Some(&here.top) {
            return Terms::default();
        }
        let several = self.package_roots(&self.package_dir(file)).iter().filter(|r| r.dir == root.dir).count() > 1;
        // Thư viện mà binary cùng gói gọi có cùng `feature`, nhưng không có `test`.
        if several { crate::scan::without_test(&terms) } else { terms }
    }

    /// Người đọc đường dẫn `name::…` viết trong `importer`: [`OUTSIDE`] khi `name` là thư
    /// viện của chính gói đó, vì lúc ấy `importer` thuộc một crate khác trong gói.
    fn viewer<'a>(&self, importer: &'a str, name: &str) -> &'a str {
        let Some(root) = self.crate_root(importer) else { return importer };
        if self.sibling(importer, name).is_none_or(|c| c.src != root.dir) {
            return importer;
        }
        // `extern crate self as app;`, không phải `mod app;` hay `extern crate app;`.
        let itself = root.file.is_some_and(|f| {
            let names = self.module_names_of(&f);
            let path = names.modules.get("self").and_then(|m| m.names.get(name)?.path.as_deref());
            matches!(path, Some("self" | "crate")) || names.renamed_crates.iter().any(|(new, real)| new == name && real == "self")
        });
        if itself { importer } else { OUTSIDE }
    }

    /// Các file khác mà `import` tới được khi trên đường đi có một `mod` đặt bằng
    /// `#[path]` ở nhiều nhánh `cfg`, hay một tên mà nhiều glob ở file gốc đưa vào.
    fn other_places(&self, importer: &str, import: &Import) -> Vec<String> {
        if !self.has_others.get() {
            return Vec::new();
        }
        self.others.replace(Some(Vec::new()));
        self.rust_walk(importer, import, None);
        self.others.take().unwrap_or_default()
    }

    /// Ghi một đích khác, khi đang gom.
    fn other_place(&self, found: Resolved) {
        const MAX_PLACES: usize = 64;

        self.has_others.set(true);
        if let Some(out) = self.others.borrow_mut().as_mut()
            && let Resolved::Path(path) = found
            && out.len() < MAX_PLACES
            && !out.contains(&path)
        {
            out.push(path);
        }
    }

    /// Còn chỗ để đi theo một đích khác không.
    fn gathers(&self) -> bool {
        self.others.borrow().is_some() && self.step()
    }

    /// Như [`Self::import_targets`], không kể [`Self::arm_targets`].
    pub fn own_targets(
        &self,
        lang: Lang,
        importer: &str,
        import: &Import,
        base: &Resolved,
    ) -> (Vec<String>, Vec<NativeImport>) {
        if lang == Lang::Rust && !import.globs.is_empty() && !import.unsure {
            // Tên vừa là crate đã khai, vừa là module ở một cấu hình khác.
            let also = self.on_arm(import.other_arm, || self.rust_walk(importer, import, None).1);
            return (also.into_iter().filter(|p| *base != Resolved::Path(p.clone())).collect(), Vec::new());
        }
        if lang != Lang::Python {
            return (Vec::new(), Vec::new());
        }
        let mut natives: Vec<NativeImport> = Vec::new();
        self.native_candidate(importer, &import.spec, base, &mut natives);
        let Resolved::Path(base) = base else { return (Vec::new(), natives) };
        // Module con nằm đâu thì tuỳ `base` là gì. Gói thường (`__init__.py`)
        // chỉ có một thư mục — `__path__` của nó — nên module con nằm ngay
        // trong đó, không phải ở project bên cạnh có gói cùng tên. Module file
        // (`utils.py`) không có module con nào. Chỉ gói không gian tên — một
        // thư mục, không có `__init__` — mới trải qua nhiều distribution.
        let file = base.rsplit('/').next().unwrap_or(base);
        let within = if file.starts_with("__init__.") {
            let dir = dir_of(base);
            Some(if dir.is_empty() { String::new() } else { format!("{dir}/") })
        } else if PY_MODULE_SUFFIXES.iter().any(|s| !s.contains('/') && file.ends_with(s)) {
            return (Vec::new(), natives);
        } else {
            None
        };
        let mut out: Vec<String> = Vec::new();
        for name in &import.names {
            let sep = if import.spec.ends_with('.') { "" } else { "." };
            let spec = format!("{}{sep}{name}", import.spec);
            let found = self.python(importer, &spec, &import.py_path);
            self.native_candidate(importer, &spec, &found, &mut natives);
            if let Resolved::Path(found) = found
                && &found != base
                && within.as_ref().is_none_or(|w| found.starts_with(w.as_str()))
                && !out.contains(&found)
            {
                out.push(found);
            }
        }
        (out, natives)
    }

    fn py_projects(&self) -> &[String] {
        self.py_projects.get_or_init(|| find_py_projects(&self.root))
    }

    fn py_roots(&self) -> &PyRoots {
        self.py_roots.get_or_init(|| find_py_roots(&self.root, self.py_projects()))
    }

    /// Extension mà các `setup.py` của dự án khai.
    pub fn extensions(&self) -> &Extensions {
        self.extensions.get_or_init(|| Extensions::read(&self.root, self.py_projects()))
    }

    /// Khoá ghép của phía native trong `file`, sau khi thay
    /// `TORCH_EXTENSION_NAME` bằng tên thật. `None` khi không biết chắc tên đó:
    /// cạnh đoán sai còn tệ hơn không có cạnh.
    pub fn bind_extension(&self, file: &str, key: &str) -> Option<String> {
        if !key.contains(crate::scan::foreign::EXTENSION_NAME) {
            return Some(key.to_string());
        }
        let name = self.extensions().for_source(file)?;
        Some(key.replacen(crate::scan::foreign::EXTENSION_NAME, name, 1))
    }

    /// Module `spec` phân giải ra `found` có thể là module mở rộng không: chỉ
    /// có stub, không tìm thấy, hoặc nằm trong một package của dự án mà
    /// package đó không có file nào cho nó.
    fn native_candidate(&self, importer: &str, spec: &str, found: &Resolved, out: &mut Vec<NativeImport>) {
        let (at, stub) = match found {
            Resolved::Path(p) if p.ends_with(".pyi") => {
                let at = p.strip_suffix("/__init__.pyi").or_else(|| p.strip_suffix(".pyi"));
                (at.map(str::to_string), true)
            }
            Resolved::Missing => match spec.strip_prefix('.') {
                Some(rest) => (relative_stem(importer, rest), false),
                None => (None, false),
            },
            // Tên mà `setup.py` khai là extension thì là module của dự án, kể
            // cả ở cấp cao nhất (`import amp_C` của apex) — thứ mà không có
            // khai báo đó thì không phân biệt được với gói bên ngoài.
            Resolved::Package(_) if self.extensions().declares(spec) => (Some(spec.replace('.', "/")), false),
            Resolved::Package(top) if spec.contains('.') && !spec.starts_with('.') => {
                (self.absolute_stem(importer, top, spec), false)
            }
            _ => (None, false),
        };
        let module = spec.rsplit('.').next().unwrap_or_default();
        if let Some(at) = at
            && !module.is_empty()
        {
            out.push(NativeImport { module: module.to_string(), shown: spec.to_string(), at, stub });
        }
    }

    /// Chỗ module tuyệt đối `spec` sẽ nằm nếu nó là file, khi gói cấp cao nhất
    /// `top` là của dự án: dưới gốc gần file gọi nhất có gói đó. `None` khi
    /// `top` là gói bên ngoài — `torch._C` không bao giờ là module của repo này.
    fn absolute_stem(&self, importer: &str, top: &str, spec: &str) -> Option<String> {
        let roots = self.py_roots();
        let bases = roots.get(top)?;
        let base = bases
            .iter()
            .filter(|(project, _)| within(project, importer))
            .max_by_key(|(project, _)| project.len())
            .or_else(|| bases.first())?;
        Some(format!("{}{}", base.1, spec.replace('.', "/")))
    }

    /// Module `path` dưới các thư mục gốc `bases`, theo thứ tự.
    fn python_in<'a>(&self, bases: impl IntoIterator<Item = &'a str>, path: &str) -> Option<String> {
        let bases: Vec<&str> =
            bases.into_iter().filter(|b| self.may_hold_module(&format!("{b}{path}"))).collect();
        let candidates =
            bases.iter().flat_map(|b| PY_MODULE_SUFFIXES.iter().map(move |s| format!("{b}{path}{s}")));
        if let Some(found) = self.first_file(candidates) {
            return Some(found);
        }
        // Gói kiểu không gian tên (PEP 420) không có `__init__.py`, và đó là
        // mặc định của Python hiện đại. Thư mục chính là gói.
        bases.iter().map(|b| format!("{b}{path}")).find(|c| self.dir_exists(c))
    }

    fn python_relative(&self, importer: &str, rest: &str) -> Resolved {
        let Some(prefix) = relative_stem(importer, rest) else { return Resolved::Missing };
        if !self.may_hold_module(&prefix) {
            return Resolved::Missing;
        }
        let candidates = PY_MODULE_SUFFIXES.iter().map(|s| format!("{prefix}{s}"));
        if let Some(found) = self.first_file(candidates) {
            return Resolved::Path(found);
        }
        // Gói kiểu không gian tên, hoặc `from . import x` trỏ thẳng vào thư
        // mục của chính file này. Cả hai đều là thư mục chứ không phải file.
        if self.dir_exists(&prefix) {
            return Resolved::Path(prefix);
        }
        Resolved::Missing
    }

    /// Module `stem` (đường dẫn không đuôi, tương đối với gốc) có thể tồn tại
    /// không, hỏi bằng bảng liệt kê thư mục cha.
    ///
    /// Một ứng viên chỉ đúng khi tên cuối của nó có trong thư mục cha —
    /// [`exact_case`] đòi đúng điều đó — nên hỏi bảng trước không đổi kết quả,
    /// chỉ đổi giá: mỗi thư mục đọc một lần thay vì vài lần `stat` cho từng
    /// ứng viên. Phần lớn lần dò là trượt — `from pkg import a, b, c` dò từng
    /// tên xem có phải module con không — và trên namespace PEP 420 trải qua
    /// hàng chục distribution, `check` của opentelemetry-python từng chậm gấp
    /// bốn vì chúng.
    fn may_hold_module(&self, stem: &str) -> bool {
        let (parent, last) = stem.rsplit_once('/').unwrap_or(("", stem));
        if last.is_empty() {
            return true;
        }
        let dir = if parent.is_empty() { self.root.clone() } else { self.root.join(parent) };
        let mut listing = self.listing.borrow_mut();
        let names = listing.entry(dir.clone()).or_insert_with(|| {
            std::fs::read_dir(&dir)
                .ok()
                .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        });
        let Some(names) = names else { return false };
        names.contains(OsStr::new(last))
            || PY_MODULE_SUFFIXES
                .iter()
                .filter(|s| !s.contains('/'))
                .any(|s| names.contains(OsStr::new(&format!("{last}{s}"))))
    }

    // ---- C và C++ ----

    fn c(&self, importer: &str, spec: &str, system: bool) -> Resolved {
        let mut candidates = Vec::new();
        // `#include "x.h"` tìm cạnh file gọi trước. `<x.h>` thì không.
        if !system
            && let Some(local) = join(dir_of(importer), spec)
        {
            candidates.push(local);
        }
        // Thư mục mà build khai báo. Đây là đường dẫn thật, nên nó áp dụng cho
        // cả hai dạng include: `<x.h>` tìm thấy ở đây là file của dự án, đúng
        // như trình biên dịch sẽ thấy.
        let declared = self.c_includes.get_or_init(|| crate::cbuild::include_dirs(&self.root));
        candidates.extend(declared.iter().filter_map(|d| join(d, spec)));
        if let Some(found) = self.first_file(candidates) {
            return Resolved::Path(found);
        }
        // Build không khai thư mục include nào mà ta đọc được — nginx đặt
        // `-I` trong script `auto/`. Không có sự thật thì đành dựa vào tên:
        // header trùng tên với **đúng một** file trong repo thì là file đó.
        // Có build thì không đoán: `<x.h>` ngoài các thư mục nó khai là của
        // hệ thống, dù repo có một file trùng tên.
        if declared.is_empty() {
            if !system
                && let Some(found) =
                    self.first_file(C_INCLUDE_DIRS.iter().filter_map(|d| join(d, spec)))
            {
                return Resolved::Path(found);
            }
            if !is_standard_header(spec)
                && let Some(found) = self.c_unique(importer, spec)
            {
                return Resolved::Path(found);
            }
        }
        if system {
            // Header hệ thống và thư viện bên ngoài. Khai báo bằng
            // `external LibC at "stdio.h"` nếu muốn đưa vào luật.
            return Resolved::Package(spec.to_string());
        }
        Resolved::Missing
    }

    /// File duy nhất trong repo có đuôi đường dẫn là `spec`, trong số những
    /// file `importer` thấy được (xem [`vendored_owner`]). Hai file khớp thì
    /// không chọn: một cạnh sai tốn lòng tin hơn một cạnh bị bỏ sót.
    ///
    /// Có bản vendor bị ẩn thì header thuộc một thư viện ngoài, và chỉ bản
    /// vendor của chính cây `importer` mới được chọn. Một stub trong `tests/`
    /// không vì bản kia bị ẩn mà thành "duy nhất".
    fn c_unique(&self, importer: &str, spec: &str) -> Option<String> {
        let spec = normalize(spec)?;
        let name = spec.rsplit('/').next()?;
        let files = self.c_files.get_or_init(|| find_c_files(&self.root));
        let suffix = format!("/{spec}");
        let mut hidden = false;
        let mut visible = Vec::new();
        for f in files.get(name)?.iter().filter(|f| **f == spec || f.ends_with(&suffix)) {
            // Chỉ xét phần đứng trước `spec`: `<external/api.h>` ghi rõ thư
            // mục, đó là chủ ý của người viết include.
            let owner = vendored_owner(&f[..f.len() - spec.len()]);
            match owner {
                Some(o) if !importer.starts_with(o) => hidden = true,
                _ => visible.push((f, owner.is_some())),
            }
        }
        match visible.as_slice() {
            [(one, vendored)] if !hidden || *vendored => Some((*one).clone()),
            _ => None,
        }
    }

    // ---- Rust ----

    /// Không bao giờ trả `Missing`: đường dẫn Rust hoặc ra một file, hoặc là
    /// một crate bên ngoài, hoặc nằm trong `mod` viết lồng. Không có trường
    /// hợp thứ tư — trình biên dịch đã lo.
    fn rust(&self, importer: &str, spec: &str) -> Resolved {
        self.rust_at(importer, spec, 0)
    }

    /// Như [`Self::rust`], nhưng `::a::b` viết thẳng mà `a` không có trong file
    /// thì tìm `a` trong các module mà `use …::*` đưa vào. Tên từ glob che tên
    /// crate, nên tìm trước. Lần hết mà không thấy thì `a` chỉ còn có thể là
    /// một crate, dù `Cargo.toml` không khai đúng tên đó: `md-5` gọi là `md5`.
    fn rust_import(&self, importer: &str, import: &Import) -> Resolved {
        self.rust_walk(importer, import, None).0
    }

    /// Như [`Self::rust_import`], kèm file của module cùng tên khi tên đó chỉ là
    /// module ở một cấu hình (`#[cfg(test)] use crate::mock::*`) còn ở cấu hình
    /// kia là crate đã khai: cả hai đều là phụ thuộc. `arms` nhận các file mà
    /// đường dẫn tới được qua một tên khai ở nhiều nhánh `cfg`.
    fn rust_walk(&self, importer: &str, import: &Import, mut arms: Option<&mut Vec<String>>) -> (Resolved, Option<String>) {
        let direct = import.spec.strip_prefix("::");
        let path = direct.unwrap_or(&import.spec);
        let (name, rest) = path.split_once("::").unwrap_or((path, ""));
        // `extern crate redis as r;` ở file gốc cho cả crate dùng tên `r`.
        let renamed = || {
            if matches!(name, "crate" | "self" | "super") || self.names_crate(importer, name) {
                return None;
            }
            let CrateRoot { file: Some(root), .. } = self.crate_root(importer)? else { return None };
            let names = self.module_names_of(&root);
            let (_, real) = names.renamed_crates.iter().find(|(new, _)| new == name)?;
            // Đã viết `extern crate` thì không phải module trùng tên.
            if real != "self" && self.sibling(&root, real).is_none() {
                return Some(Resolved::Package(real.clone()));
            }
            Some(self.rust(&root, &join_path(real, rest)))
        };
        let keyword = matches!(name, "crate" | "self" | "super" | "std" | "core" | "alloc");
        let sibling = || self.sibling(importer, name).is_some();
        // `extern crate redis as r;` ở gốc thì `::r` cũng là nó.
        if import.rooted && !import.external && !keyword && !self.edition_2015(importer)
            && let Some(found) = renamed()
        {
            return (found, None);
        }
        let certain = import.external || import.rooted && !self.edition_2015(importer);
        if certain && !keyword && !sibling() {
            return (Resolved::Package(name.to_string()), None);
        }
        // `include!` có thể đưa vào một module tên `api`, trong khi crate là `api_rs`.
        let includes = || self.module_names_of(importer).modules.values().any(|m| m.includes);
        let nothing_else = import.shadow == Shadow::None && import.globs.is_empty() && import.macros_in.is_empty();
        // Edition 2015: câu `use` tính từ gốc crate, không theo phạm vi.
        // Tra ở đó như tra một glob của nó.
        let from_root = direct.is_none() && !keyword && self.edition_2015(importer);
        // Từ edition 2018, `redis` trong `use redis::X` là tên ở ngay phạm vi đó
        // hay crate, không phải `src/redis.rs`. Tên tới từ glob hay macro mà
        // trùng crate thì rustc không cho.
        if direct.is_none()
            && !from_root
            && !keyword
            && matches!(import.shadow, Shadow::None | Shadow::Sometimes)
            && if nothing_else { self.near_crate(importer, name) } else { self.names_crate(importer, name) }
            && !sibling()
        {
            let found = if !self.names_crate(importer, name) && includes() { self.by_name(importer, &import.spec) } else { None };
            return (found.unwrap_or_else(|| Resolved::Package(name.to_string())), None);
        }
        if direct.is_none() && nothing_else && !from_root {
            return (renamed().unwrap_or_else(|| self.rust(importer, &import.spec)), None);
        }
        // Kể cả gần giống: `md-5` cho `md5`.
        let declared = self.near_crate(importer, name);
        let when = |module: &String| {
            let generated = self.generated_in(importer, module);
            // Lời gọi quá dài để khai triển: không biết macro có thêm `cfg` nào không.
            let other = if generated.long.contains(name) { When::Perhaps } else { When::Always };
            generated.names.get(name).map_or(other, |n| n.when)
        };
        let (shadow, macros_in) = match import.shadow {
            _ if from_root => (Shadow::None, &[][..]),
            Shadow::Wrapped => {
                let shadow = match import.macros_in.iter().map(when).max().unwrap_or_default() {
                    When::Elsewhere => Shadow::Sometimes,
                    When::Perhaps => Shadow::Perhaps,
                    // Câu `use` hay `mod` trong macro đã nói hết.
                    When::Always if direct.is_some() => return (Resolved::Internal, None),
                    When::Always => Shadow::Always,
                };
                (shadow, &[][..])
            }
            shadow => (shadow, &import.macros_in[..]),
        };
        let shadowed = match shadow {
            Shadow::Sometimes => Resolved::Uncertain(name.to_string()),
            _ => Resolved::Internal,
        };
        // Nhánh khai ngay trong file thì bộ quét đã đưa ra từng import.
        if let Some(arms) = arms.as_deref_mut()
            && let Some(written) = import.shadowed_by.as_ref().filter(|_| direct.is_none() && !from_root && !import.split)
        {
            self.every_arm(importer, importer, written, rest, &import.terms, arms);
        }
        // Đường dẫn qua tên kia đã là một phụ thuộc riêng, do bộ quét đưa ra.
        let reported = |found: &Resolved| {
            import.shadowed_by.as_ref().is_some_and(|written| self.rust(importer, &join_path(written, rest)) == *found)
        };
        let reach = match &import.shadowed_by {
            Some(_) if direct.is_some() || from_root => Reach::NotModule,
            Some(_) if import.split => Reach::Broken,
            // `mod redis; use redis::X;`: là module đó.
            Some(written) => match self.through(importer, importer, written, rest) {
                Reach::Found(found) if reported(&found) => Reach::Nothing,
                reach => reach,
            },
            None => Reach::NotModule,
        };
        // Đứt giữa đường: tra theo tên, chọn đường dẫn tra được tới cuối nhất. Qua
        // `use m::api; use api::x::Y;` mà `m` không cho biết `api` là gì thì
        // `m::api::x` chỉ ra `m.rs`, còn `api::x` ra `api/x.rs`.
        let guess = || {
            let keyword = |path: &str| matches!(path.split("::").next(), Some("" | "crate" | "self" | "super"));
            let names = import.shadowed_by.iter().chain(import.passes.iter().rev()).filter(|path| !keyword(path));
            names
                .map(|path| join_path(path, rest))
                .chain([import.spec.clone()])
                .filter_map(|path| self.by_name_left(importer, &path))
                .min_by_key(|(_, left)| *left)
                .map(|(found, _)| found)
        };
        if shadow == Shadow::Always {
            match &reach {
                Reach::Found(_) | Reach::Nothing => {
                    // Ở file gốc thì đường dẫn như được viết đã ra đúng file đó.
                    if self.is_root(importer)
                        && let found @ Resolved::Path(_) = self.rust(importer, &import.spec)
                    {
                        return (found, None);
                    }
                    return (if let Reach::Found(found) = reach { found } else { Resolved::Internal }, None);
                }
                Reach::Broken => {
                    if let Some(found) = guess() {
                        let again = !self.is_root(importer) && reported(&found);
                        return (if again { Resolved::Internal } else { found }, None);
                    }
                }
                _ => {}
            }
        }
        // `api-rs` gọi là `api_rs` nên không đụng module `api` tới từ glob; `md-5`
        // thì gọi là `md5`. Tìm trong glob trước, không có mới là crate.
        let near = declared && direct.is_none() && !from_root && shadow == Shadow::None && !self.names_crate(importer, name);
        // Câu `use`: xem `Leaf::import` của bộ quét.
        if direct.is_none() && !from_root && !near && (declared || shadow != Shadow::None) {
            if !declared && !import.passes.is_empty() {
                let found = match &reach {
                    Reach::Found(found) => Some(found.clone()),
                    Reach::Broken => guess(),
                    _ => None,
                };
                if let Some(found) = found {
                    return (found, None);
                }
            }
            let found = self.rust(importer, &import.spec);
            if shadow != Shadow::None && matches!(found, Resolved::Path(_)) && self.in_scope_only(importer, name) {
                let found = match reach {
                    Reach::Found(found) => found,
                    Reach::Broken => found,
                    Reach::Nothing | Reach::NotModule => Resolved::Internal,
                };
                return (found, None);
            }
            return (if !declared && matches!(found, Resolved::Package(_)) { shadowed } else { found }, None);
        }
        if shadow != Shadow::None && !declared {
            return (shadowed, None);
        }
        if shadow == Shadow::Perhaps {
            return (Resolved::Uncertain(name.to_string()), None);
        }
        // Tìm được tên đó trong `file`. Nó chỉ có ở một cấu hình thì ở cấu hình
        // kia vẫn là crate.
        let mut settle = |file: &str, found: &ModuleName, when: When| {
            if let Some(arms) = arms.as_deref_mut() {
                if found.arms.is_empty() {
                    found.path.iter().for_each(|path| self.every_arm(importer, file, path, rest, &Terms::default(), arms));
                }
                for path in &found.arms {
                    let reach = if rest.is_empty() { Reach::NotModule } else { self.through(importer, file, path, rest) };
                    match reach {
                        Reach::Found(Resolved::Path(p)) => arms.push(p),
                        Reach::NotModule | Reach::Nothing => arms.extend(self.rust(file, &join_path(path, rest)).path()),
                        Reach::Broken => self.every_arm(importer, file, path, rest, &Terms::default(), arms),
                        Reach::Found(_) => {}
                    }
                }
            }
            let target = match &found.path {
                Some(target) => {
                    let written = self.rust(file, &join_path(target, rest));
                    let reach = match rest {
                        "" => Reach::NotModule,
                        _ if found.split => Reach::Broken,
                        _ => self.through(importer, file, target, rest),
                    };
                    match reach {
                        Reach::Found(found) => found,
                        Reach::Broken => self.by_name(importer, &import.spec).unwrap_or(written),
                        _ => written,
                    }
                }
                None => Resolved::Internal,
            };
            let when = when.max(found.when);
            if when == When::Always || when == When::Perhaps && !declared {
                return (target, None);
            }
            let also = if let Resolved::Path(p) = target { Some(p) } else { None };
            let external = if !declared || when == When::Perhaps {
                Resolved::Uncertain(name.to_string())
            } else if sibling() {
                self.rust(importer, &import.spec)
            } else {
                Resolved::Package(name.to_string())
            };
            (external, also)
        };
        let mut unknown = false;
        // `ext::gen! { redis }`: macro không đọc được có thể đã sinh ra `mod redis`, và
        // nó che crate `redis` trong thân hàm. Câu `use` thì rustc bắt viết rõ.
        let mut named = false;
        // Một glob trong repo hay `include!` không đọc được, nên `near` không chắc
        // là crate.
        let mut unread = near && includes();
        // Không ai đặt tên module trùng thư viện chuẩn bằng macro; phần lớn đường
        // dẫn là của nó.
        let library = matches!(name, "std" | "core" | "alloc");
        // `(file viết câu use, đường dẫn trước `::*`, điều kiện)`.
        let mut todo: Vec<(String, String, Cfg)> = if from_root {
            vec![(importer.to_string(), "crate".to_string(), Cfg::default())]
        } else {
            import.globs.iter().map(|g| (importer.to_string(), g.path.clone(), g.cfg.clone())).collect()
        };
        for module in macros_in.iter().filter(|_| !library) {
            let generated = self.generated_in(importer, module);
            for (_, glob, cfg) in &mut todo {
                if let Some(more) = generated.glob_cfgs.get(glob) {
                    *cfg = cfg.and(more);
                }
            }
            todo.extend(generated.globs.iter().take(MAX_GLOB_STEPS).map(|g| (importer.to_string(), g.path.clone(), g.cfg.clone())));
            match self.generates(importer, module, name) {
                Generates::Yes(found) => return settle(importer, &found, When::Always),
                Generates::Maybe(exact) => (unknown, unread, named) = (true, true, named || exact),
                Generates::No => {}
            }
        }
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut at = 0;
        while let Some((from, glob, cfg)) = todo.get(at).cloned() {
            at += 1;
            let (file, inner) = match self.glob_target(&from, &glob) {
                GlobTarget::Module(file, inner) => (file, inner),
                GlobTarget::Alias(file, path) if todo.len() < MAX_GLOB_STEPS => {
                    todo.push((file, path, cfg));
                    continue;
                }
                _ => {
                    unknown = true;
                    let first = glob.split("::").next().unwrap_or(&glob);
                    unread |= first != crate::scan::UNKNOWN_GLOB && !self.is_external(&from, first);
                    continue;
                }
            };
            if seen.iter().any(|(f, i)| *f == file && *i == inner) {
                continue;
            }
            let names = self.module_names_of(&file);
            let Some(module) = names.modules.get(&inner) else {
                unknown = true;
                continue;
            };
            unread |= module.includes;
            // Module con thấy cả tên riêng tư của module chứa nó.
            let dir = self.module_dir(&file);
            let inside = inner == "self"
                && (file == importer || dir.is_empty() || importer.starts_with(&format!("{dir}/")));
            let generated = if library { Rc::default() } else { self.generated_in(&file, &inner) };
            if let Some(found) = module.names.get(name)
                && (found.public || inside)
            {
                let more = generated.names.get(name).map_or(When::Always, |n| n.when);
                return settle(&file, found, cfg.when(name).max(more));
            }
            if !library {
                match self.generates(&file, &inner, name) {
                    Generates::Yes(found) => return settle(&file, &found, cfg.when(name)),
                    Generates::Maybe(exact) => (unknown, unread, named) = (true, true, named || exact),
                    Generates::No => {}
                }
            }
            for next in module.globs.iter().chain(&generated.globs) {
                if !next.public && !inside {
                    continue;
                }
                if todo.len() < MAX_GLOB_STEPS {
                    let mut cfg = cfg.and(&next.cfg);
                    if let Some(more) = generated.glob_cfgs.get(&next.path) {
                        cfg = cfg.and(more);
                    }
                    todo.push((file.clone(), next.path.clone(), cfg));
                } else {
                    unknown = true;
                }
            }
            seen.push((file, inner));
        }
        if let Some(found) = renamed() {
            return (found, None);
        }
        if near && !sibling() {
            let found = if unread { self.by_name(importer, &import.spec) } else { None };
            if named && direct.is_some() && found.is_none() {
                return (Resolved::Uncertain(name.to_string()), None);
            }
            return (found.unwrap_or_else(|| Resolved::Package(name.to_string())), None);
        }
        if direct.is_none() {
            return (self.rust(importer, &import.spec), None);
        }
        let found = match self.rust(importer, &import.spec) {
            Resolved::Internal if !unknown || declared => Resolved::Package(name.to_string()),
            Resolved::Internal => Resolved::Uncertain(name.to_string()),
            found => found,
        };
        let external = matches!(&found, Resolved::Package(package) if package == name);
        (if named && external { Resolved::Uncertain(name.to_string()) } else { found }, None)
    }

    /// Macro gọi ở module `inner` của `file` có sinh ra tên `name` không.
    fn generates(&self, file: &str, inner: &str, name: &str) -> Generates {
        /// Tên dài hơn thế này thì không dò từng đoạn.
        const MAX_NAME: usize = 64;

        let found = self.generated_in(file, inner);
        if let Some(name) = found.names.get(name) {
            return Generates::Yes(name.clone());
        }
        // `gen! { redis }`, hay tên ghép: `gen! { Redis }` sinh `redis_pool`.
        let flat: String = name.chars().filter(|c| *c != '_').take(MAX_NAME).collect();
        if found.unread_names.contains(name) {
            Generates::Maybe(true)
        } else if found.pieced(&flat) {
            Generates::Maybe(false)
        } else {
            Generates::No
        }
    }

    fn generated_in(&self, file: &str, inner: &str) -> Rc<Generated> {
        /// Macro gọi macro sâu hơn thế này thì coi như không đọc được.
        const MAX_NESTED: usize = 16;

        let key = (file.to_string(), inner.to_string());
        if let Some(found) = self.generated.borrow().get(&key) {
            return Rc::clone(found);
        }
        let left = self.repo_fuel.get();
        let start = self.macro_fuel.borrow().get(file).copied().unwrap_or(crate::scan::MACRO_FUEL).min(left);
        let mut fuel = start;
        let mut out = Generated::default();
        let names = self.module_names_of(file);
        let mut todo: VecDeque<(Cow<MacroCall>, usize)> =
            names.modules.get(inner).map(|m| m.calls.iter().map(|c| (Cow::Borrowed(c), 0)).collect()).unwrap_or_default();
        while let Some((call, depth)) = todo.pop_front() {
            // Khai nhiều lần theo `#[cfg]`: gom mọi bản.
            let read = depth < MAX_NESTED && fuel > 0 && !call.long;
            let defs = if read { self.macro_defs(file, inner, &call.path, &mut fuel) } else { Rc::default() };
            let expanded: Vec<ModuleNames> =
                defs.iter().filter_map(|(d, own)| crate::scan::rust_expand(d, &call.args, own, &mut fuel)).collect();
            if expanded.is_empty() {
                out.unread(&call);
                continue;
            }
            for mut names in expanded {
                // Đường dẫn trong phần khai triển tính từ module có lời gọi.
                let place = |p: String| match p.strip_prefix("self::") {
                    Some(rest) => format!("{inner}::{rest}"),
                    None => p,
                };
                // `(module, điều kiện, pub)`: module của lời gọi, rồi
                // các `mod` lồng mà phần khai triển lấy tên ra bằng glob.
                let mut inside = vec![("self".to_string(), call.cfg.clone(), true)];
                while let Some((key, cfg, public)) = inside.pop() {
                    let Some(module) = names.modules.remove(&key) else { continue };
                    for (name, found) in module.names {
                        if key != "self" && !found.public {
                            continue;
                        }
                        let when = found.when.max(cfg.when(&name));
                        let found = ModuleName {
                            path: found.path.map(place),
                            when,
                            public: found.public && public,
                            split: found.split,
                            arms: found.arms.into_iter().map(place).collect(),
                            arm_terms: found.arm_terms,
                        };
                        // Bản luôn có thắng.
                        match out.names.entry(name) {
                            Entry::Vacant(slot) => drop(slot.insert(found)),
                            Entry::Occupied(mut slot) if when < slot.get().when => drop(slot.insert(found)),
                            Entry::Occupied(_) => {}
                        }
                    }
                    for glob in module.globs {
                        let cfg = cfg.and(&glob.cfg);
                        let public = glob.public && public;
                        let nested = if glob.path.starts_with("self::") { glob.path.clone() } else { format!("self::{}", glob.path) };
                        if names.modules.contains_key(&nested) {
                            inside.push((nested, cfg, public));
                            continue;
                        }
                        let path = place(glob.path);
                        if cfg != Cfg::default() {
                            out.glob_cfgs.insert(path.clone(), cfg.clone());
                        }
                        out.globs.push(Glob { path, public, cfg, terms: glob.terms });
                    }
                    for mut nested in module.calls {
                        nested.cfg = nested.cfg.and(&cfg);
                        todo.push_back((Cow::Owned(nested), depth + 1));
                    }
                }
            }
        }
        out.index_words();
        self.macro_fuel.borrow_mut().insert(file.to_string(), fuel);
        self.repo_fuel.set(left - (start - fuel));
        let out = Rc::new(out);
        self.generated.borrow_mut().insert(key, Rc::clone(&out));
        out
    }

    /// Các đường dẫn mà macro trong repo ghép từ tham số của lời gọi: `g!(redis)` với
    /// `$n::open()` trong thân `g!`. Tham số nằm ở `file`, nên đó là phụ thuộc của nó.
    /// `src` là mã của `file`.
    ///
    /// Mỗi import có `other_arm`, để một dòng đã báo cùng đích thì thôi.
    pub fn macro_imports(&self, lang: Lang, file: &str, src: &str) -> Vec<Import> {
        const MAX_IMPORTS: usize = 4096;

        if lang != Lang::Rust {
            return Vec::new();
        }
        let called = macros_called(src);
        // `use crate::t::gen as g;`.
        let renamed: HashSet<&str> = if called.is_empty() { HashSet::new() } else { words_after_as(src) };
        let own = self.crate_src(file);
        let mut near = vec![self.macros_under(&own)];
        near.extend(self.rust_crates.iter().filter(|c| c.src != own && self.names_crate(file, &c.name)).map(|c| self.macros_under(&c.src)));
        let here = src.contains("macro_rules").then(|| self.module_names_of(file));
        // Hỏi theo tên, để hầu hết file không phải đọc thêm gì.
        let may_glue = |name: &str| {
            renamed.contains(name)
                || near.iter().filter_map(|all| all.get(name)).flatten().any(|(_, m)| m.def.glues())
                || here.as_ref().and_then(|h| h.macros.get(name)).is_some_and(|defs| defs.iter().any(|m| m.def.glues()))
        };
        let wanted: HashSet<&str> = called.into_iter().filter(|name| may_glue(name)).collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        let left = self.glue_fuel.get();
        let start = crate::scan::MACRO_FUEL.min(left);
        let mut fuel = start;
        let mut out: Vec<Import> = Vec::new();
        // Nhiều lời gọi viết y hệt nhau: `g!(redis)` ở mỗi hàm.
        let mut seen: HashMap<String, Glued> = HashMap::new();
        for call in crate::scan::rust_glue_calls(src, |path| wanted.contains(path.rsplit("::").next().unwrap_or(path))) {
            let key = format!("{} {} {:?}", call.module, call.path, call.args.iter().map(|t| &t.tok).collect::<Vec<_>>());
            let (paths, whole) = match seen.entry(key) {
                Entry::Occupied(found) => found.into_mut(),
                Entry::Vacant(slot) => slot.insert(self.glued(file, &call, &mut fuel)),
            };
            for Pasted { path, rooted, at, globs, unsure } in paths.iter() {
                let Some(line) = call.args.get(at - 1).map(|t| t.line) else { continue };
                let Some((first, rest)) = path.split_once("::") else { continue };
                let Some(imports) = call.heads.get(first) else { continue };
                if *rooted {
                    out.push(Import { rooted: true, other_arm: true, ..Import::local(format!("::{path}"), line) });
                    continue;
                }
                // `super::*` tính từ module của lời gọi; import thì tính từ module của file.
                let outer = |g: &Glob| call.module != "self" && ["self", "super"].contains(&g.path.split("::").next().unwrap_or(""));
                let unsure = *unsure || globs.iter().any(outer);
                out.extend(imports.iter().map(|i| {
                    let globs = i.globs.iter().chain(globs).cloned().collect();
                    Import { spec: i.spec.replace(crate::scan::REST, rest), line, other_arm: true, globs, unsure, ..i.clone() }
                }));
            }
            if !*whole {
                let unsure = |(_, imports): (&String, &Vec<Import>)| {
                    let spec = |i: &Import| i.spec.replace(&format!("::{}", crate::scan::REST), "");
                    imports.iter().map(|i| Import { spec: spec(i), other_arm: true, unsure: true, ..i.clone() }).collect::<Vec<_>>()
                };
                // Chỉ tên đã khai trong `Cargo.toml` mà không câu `use` nào nói tới: tên khác
                // thì hoặc đã báo ở câu `use`, hoặc thường không phải crate.
                let declared = |i: &Import| {
                    i.spec.strip_prefix("::").is_some_and(|name| {
                        !matches!(name, "std" | "core" | "alloc" | "proc_macro" | "test") && self.names_crate(file, name)
                    })
                };
                let mut found: Vec<Import> = call.heads.iter().filter(|(name, _)| !call.fields.contains(*name)).flat_map(unsure).filter(declared).collect();
                found.sort_by(|a, b| (a.line, &a.spec).cmp(&(b.line, &b.spec)));
                out.extend(found);
            }
            if out.len() > MAX_IMPORTS {
                break;
            }
        }
        self.glue_fuel.set(left - (start - fuel));
        let mut seen = HashSet::new();
        out.retain(|i| seen.insert((i.line, i.spec.clone(), i.globs.clone(), i.shadow, i.unsure)));
        out
    }

    /// Đường dẫn mà một lời gọi macro viết ra, kể cả qua macro khác. `false` khi có
    /// phần không đọc được dù định nghĩa ở trong repo.
    fn glued(&self, file: &str, call: &GlueCall, fuel: &mut usize) -> Glued {
        const MAX_NESTED: usize = 128;

        let mut out = Vec::new();
        let mut whole = true;
        // Dòng của mỗi token là số thứ tự của nó, để kết quả dùng lại được cho lời gọi
        // giống hệt ở dòng khác.
        let args: Vec<Token> = call.args.iter().enumerate().map(|(i, t)| Token { tok: t.tok.clone(), line: i + 1 }).collect();
        let mut todo = VecDeque::from([(call.path.clone(), args, 0)]);
        while let Some((path, args, depth)) = todo.pop_front() {
            let defs = self.macro_defs(file, &call.module, &path, fuel);
            let defs = defs.iter().filter(|(d, _)| depth > 0 || d.glues());
            for (def, own) in defs {
                // Sâu hơn thì rustc cũng từ chối (`recursion_limit`).
                if depth > MAX_NESTED {
                    continue;
                }
                let found = if call.long { None } else { crate::scan::rust_written(def, &args, own, fuel) };
                let Some(found) = found else {
                    whole = false;
                    continue;
                };
                out.extend(found.paths);
                // Chỉ macro nhận một chữ của lời gọi mới ghép được gì từ nó.
                let passed = |args: &[Token]| args.iter().any(|t| t.line > 0);
                todo.extend(found.calls.into_iter().filter(|(_, args)| passed(args)).map(|(path, args)| (path, args, depth + 1)));
            }
        }
        (out, whole)
    }

    /// Các bản khai của macro viết là `path` trong module `inner` của `file`: ở
    /// chính file, rồi trong crate, rồi ở crate anh em mà `Cargo.toml` khai. Rỗng
    /// khi macro của crate ngoài, hay không biết chắc là bản nào.
    fn macro_defs(&self, file: &str, inner: &str, path: &str, fuel: &mut usize) -> MacroDefs {
        /// Số module được mở để tìm một macro, và giá của mỗi lần mở.
        const MAX_STEPS: usize = 64;
        const STEP_COST: usize = 100;

        let key = (file.to_string(), inner.to_string(), path.to_string());
        if let Some(found) = self.macro_defs.borrow().get(&key) {
            return Rc::clone(found);
        }
        let start = MAX_STEPS.min(*fuel / STEP_COST);
        let mut steps = start;
        let found = self.find_macro(file, inner, path, &mut steps);
        *fuel -= (start - steps) * STEP_COST;
        // `$crate` trong thân macro là crate khai nó.
        let root = |f: &str| self.crate_root(f).and_then(|r| r.file);
        let here = root(file);
        let own = |f: &str| {
            let src = self.crate_src(f);
            let other = self.rust_crates.iter().find(|c| c.src == src).filter(|_| f != file && root(f) != here);
            other.map_or_else(|| "crate".to_string(), |c| c.name.clone())
        };
        let found: MacroDefs = Rc::new(found.into_iter().map(|(f, def)| (def, own(&f))).collect());
        self.macro_defs.borrow_mut().insert(key, Rc::clone(&found));
        found
    }

    fn find_macro(&self, file: &str, inner: &str, path: &str, steps: &mut usize) -> FoundMacros {
        let names = self.module_names_of(file);
        let module = names.modules.get(inner);
        // Viết rõ nó ở đâu: `foo::gen!`, `t::gen!` với `mod t;`.
        if let Some((first, rest)) = path.split_once("::") {
            let known = module.and_then(|m| m.names.get(first)).and_then(|n| n.path.as_deref());
            let path = known.map_or_else(|| path.to_string(), |known| format!("{known}::{rest}"));
            return self.macro_at(file, inner, &path, steps).unwrap_or_default();
        }
        let here = self.macros_here(file, inner, path);
        if !here.is_empty() {
            return here;
        }
        // `use foo::gen;`, `use crate::t::gen as g;`.
        if let Some(written) = module.and_then(|m| m.names.get(path)).and_then(|n| n.path.as_deref())
            && written != format!("{inner}::{path}")
        {
            return self.macro_at(file, inner, written, steps).unwrap_or_default();
        }
        let above = self.macros_above(file, path);
        if !above.is_empty() {
            return above;
        }
        for glob in module.map(|m| &m.globs[..]).unwrap_or_default() {
            match self.macro_at(file, inner, &format!("{}::{path}", glob.path), steps) {
                Some(found) if !found.is_empty() => return found,
                _ => {}
            }
        }
        // `#[macro_use] extern crate anh_em;` ở gốc.
        let own = self.crate_src(file);
        let root = self.crate_root(file).and_then(|r| r.file).map(|r| self.module_names_of(&r));
        let Some(root) = root.as_ref().and_then(|r| r.modules.get("self")) else { return Vec::new() };
        self.rust_crates
            .iter()
            .filter(|c| c.src != own && root.names.contains_key(&c.name))
            .map(|c| self.macros_in(&c.src, path, |_, m| m.exported))
            .find(|f| !f.is_empty())
            .unwrap_or_default()
    }

    /// Macro mà đường dẫn `path`, viết ở module `inner` của `file`, chỉ tới; lần
    /// theo `pub use`. Rỗng: có tên đó mà không đọc được định nghĩa, như `pub use
    /// foo::gen;`. `None`: không có tên đó.
    fn macro_at(&self, file: &str, inner: &str, path: &str, steps: &mut usize) -> Option<FoundMacros> {
        let Some((module, name)) = path.rsplit_once("::") else {
            // `pub(crate) use gen;` ngay sau chỗ khai.
            let here = self.macros_here(file, inner, path);
            return Some(if here.is_empty() { self.macros_above(file, path) } else { here });
        };
        let (mut file, mut module) = (file.to_string(), module.to_string());
        let inner = loop {
            if *steps == 0 {
                return Some(Vec::new());
            }
            *steps -= 1;
            match self.glob_target(&file, &module) {
                GlobTarget::Module(f, inner) => {
                    file = f;
                    break inner;
                }
                GlobTarget::Alias(f, path) => (file, module) = (f, path),
                GlobTarget::Unknown => return Some(Vec::new()),
            }
        };
        let names = self.module_names_of(&file);
        let found = names.modules.get(&inner)?;
        // `mod gen;` cùng tên với macro thì không phải nó.
        if let Some(written) = found.names.get(name).and_then(|n| n.path.as_deref())
            && written != format!("{inner}::{name}")
        {
            return self.macro_at(&file, &inner, written, steps);
        }
        // `#[macro_export]` đưa macro ra gốc crate.
        if inner == "self" && self.is_root(&file) {
            let exported = self.macros_in(&self.crate_src(&file), name, |_, m| m.exported);
            if !exported.is_empty() {
                return Some(exported);
            }
        }
        let mut unread = false;
        for glob in found.globs.iter().filter(|g| g.public) {
            match self.macro_at(&file, &inner, &format!("{}::{name}", glob.path), steps) {
                Some(found) if !found.is_empty() => return Some(found),
                Some(_) => unread = true,
                None => {}
            }
        }
        unread.then(Vec::new)
    }

    /// Macro khai trong chính file, ở module `inner` hay module chứa nó. Không xét
    /// thứ tự viết.
    fn macros_here(&self, file: &str, inner: &str, name: &str) -> FoundMacros {
        let names = self.module_names_of(file);
        let within = |m: &MacroRules| {
            inner == m.module || inner.strip_prefix(&m.module).is_some_and(|r| r.starts_with("::"))
        };
        let found = names.macros.get(name).into_iter().flatten().filter(|m| within(m)).take(MAX_MACRO_DEFS);
        found.map(|m| (file.to_string(), Rc::clone(&m.def))).collect()
    }

    /// Macro khai ở file khác mà `file` thấy theo thứ tự viết: module chứa nó, hay
    /// `#[macro_use] mod`.
    fn macros_above(&self, file: &str, name: &str) -> FoundMacros {
        let above = self.ancestors(file);
        // Các bản khai của một file nằm liền nhau: hỏi một lần mỗi file.
        let last = RefCell::new((String::new(), false));
        let reaches = |f: &str| {
            if last.borrow().0 != f {
                let found = self.macro_reaches(f, &above);
                *last.borrow_mut() = (f.to_string(), found);
            }
            last.borrow().1
        };
        self.macros_in(&self.crate_src(file), name, |f, m| m.module == "self" && reaches(f))
    }

    /// Các bản khai `name` trong thư mục `src` mà `visible` nhận, khi chúng ở cùng
    /// một file. Ở nhiều file thì không biết là bản nào.
    fn macros_in(&self, src: &str, name: &str, visible: impl Fn(&str, &MacroRules) -> bool) -> FoundMacros {
        let index = self.macros_under(src);
        let all = index.get(name).into_iter().flatten();
        let found: Vec<_> = all.filter(|(f, m)| visible(f, m)).take(MAX_MACRO_DEFS).collect();
        if found.windows(2).any(|w| w[0].0 != w[1].0) {
            return Vec::new();
        }
        found.into_iter().map(|(f, m)| (f.clone(), Rc::clone(&m.def))).collect()
    }

    /// File của `file` và của mọi module chứa nó, tới file gốc của crate.
    fn ancestors(&self, file: &str) -> Vec<String> {
        const MAX_DEPTH: usize = 32;

        let mut out = vec![file.to_string()];
        while out.len() < MAX_DEPTH
            && let Some(up) = self.parent_module(&out[out.len() - 1])
        {
            out.push(up);
        }
        out
    }

    fn parent_module(&self, file: &str) -> Option<String> {
        if self.crate_root(file)?.file.as_deref() == Some(file) {
            return None;
        }
        match self.rust(file, "super") {
            Resolved::Path(up) if up != file && up.ends_with(".rs") => Some(up),
            _ => None,
        }
    }

    /// Macro khai ở `file` mà không `export` dùng được trong module chứa nó khi
    /// mọi `mod` trên đường đi có `#[macro_use]`; `above` là các file mà từ đó chỗ
    /// gọi thấy được macro.
    fn macro_reaches(&self, file: &str, above: &[String]) -> bool {
        self.ancestors(file)
            .iter()
            .try_for_each(|at| {
                if above.contains(at) {
                    return Err(true);
                }
                let dir = self.module_dir(at);
                let name = format!("self::{}", dir.rsplit('/').next().unwrap_or(&dir));
                let up = self.parent_module(at).ok_or(false)?;
                if self.module_names_of(&up).macro_use.contains(&name) { Ok(()) } else { Err(false) }
            })
            .is_err_and(|found| found)
    }

    /// Mọi `macro_rules!` trong một thư mục `src`, kèm file khai nó.
    fn macros_under(&self, src: &str) -> Rc<MacroIndex> {
        if let Some(found) = self.macros.borrow().get(src) {
            return Rc::clone(found);
        }
        let mut out = MacroIndex::new();
        self.rust_files(src, |rel| {
            if self.mods_of(&rel).macros {
                for (name, defs) in &self.module_names_of(&rel).macros {
                    out.entry(name.clone()).or_default().extend(defs.iter().map(|m| (rel.clone(), m.clone())));
                }
            }
        });
        let out = Rc::new(out);
        self.macros.borrow_mut().insert(src.to_string(), Rc::clone(&out));
        out
    }

    /// Mọi file `.rs` dưới một thư mục, trừ `target` và thư mục ẩn.
    /// `false` khi nhiều quá, và chưa đi hết.
    fn rust_files(&self, dir: &str, mut each: impl FnMut(String)) -> bool {
        // File khác cũng phải đọc tên: `assets/` có thể có hàng trăm nghìn file.
        const MAX_FILES: usize = 20_000;
        const MAX_ENTRIES: usize = 500_000;

        let mut entries_left = MAX_ENTRIES;
        let mut stack = vec![dir.to_string()];
        let mut seen = 0;
        while let Some(prefix) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(self.root.join(&prefix)) else { continue };
            for entry in entries.flatten() {
                let (Ok(name), Ok(kind)) = (entry.file_name().into_string(), entry.file_type()) else { continue };
                let is_dir = kind.is_dir();
                seen += usize::from(is_dir || name.ends_with(".rs"));
                entries_left -= 1;
                if seen > MAX_FILES || entries_left == 0 {
                    return false;
                }
                if name.starts_with('.') {
                    continue;
                }
                let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
                if is_dir && name != "target" && name != "node_modules" {
                    stack.push(rel);
                } else if kind.is_file() && name.ends_with(".rs") {
                    each(rel);
                }
            }
        }
        true
    }

    /// Module mà `use glob::*` viết trong `from` trỏ tới. [`Self::rust`] chỉ ra
    /// file; phần đuôi không có file riêng là một `mod` viết lồng, hay một tên
    /// khác của module ở nơi khác (`pub use real as prelude`).
    fn glob_target(&self, from: &str, glob: &str) -> GlobTarget {
        let key = (from.to_string(), glob.to_string());
        if let Some(found) = self.glob_targets.borrow().get(&key) {
            return found.clone();
        }
        let found = self.find_glob_target(from, glob);
        self.glob_targets.borrow_mut().insert(key, found.clone());
        found
    }

    fn find_glob_target(&self, from: &str, glob: &str) -> GlobTarget {
        if let Some(path) = glob.strip_prefix("::") {
            let name = path.split("::").next().unwrap_or(path);
            return if self.sibling(from, name).is_some() {
                GlobTarget::Alias(from.to_string(), path.to_string())
            } else if self.edition_2015(from) {
                GlobTarget::Alias(from.to_string(), format!("crate::{path}"))
            } else {
                GlobTarget::Unknown
            };
        }
        let mut parts: Vec<&str> = glob.split("::").collect();
        // Tên ở gốc crate: `rust` nhìn xuyên re-export, nên hỏi trước.
        let start = match parts[0] {
            "crate" => self.crate_root(from).and_then(|r| r.file),
            other => self.sibling(from, other).map(|c| format!("{}/lib.rs", c.src)),
        };
        let from_root = start.is_some();
        // `mod q; pub use q::*;`, `mod q { … } use q::*;`: tính từ module này.
        if !from_root
            && !matches!(parts[0], "self" | "super")
            && let Some(ModuleName { path: Some(path), .. }) =
                self.module_names_of(from).modules.get("self").and_then(|m| m.names.get(parts[0]))
            && path != parts[0]
        {
            return GlobTarget::Alias(from.to_string(), [&[path.as_str()], &parts[1..]].concat().join("::"));
        }
        if let Some(root) = &start
            && let Some(first) = parts.get(1)
            && let Some(path) = self.alias_in(root, "self", first)
        {
            return GlobTarget::Alias(root.clone(), [&[path.as_str()], &parts[2..]].concat().join("::"));
        }
        let Resolved::Path(file) = self.glob_module(from, glob) else { return GlobTarget::Unknown };
        // Crate anh em mà không ra module nào có file: tìm trong file gốc của nó.
        let file = match start {
            Some(root) if !file.ends_with(".rs") => root,
            _ if !file.ends_with(".rs") => return GlobTarget::Unknown,
            _ => file,
        };
        let skip = parts.iter().take_while(|p| matches!(**p, "self" | "super")).count().max(usize::from(from_root));
        parts.drain(..skip);
        // Bao nhiêu đoạn đầu đã là đường dẫn của chính file.
        let dir = self.module_dir(&file);
        let own: Vec<&str> = match self.crate_root(&file) {
            Some(r) => dir.strip_prefix(&r.dir).unwrap_or(&dir),
            None => &dir,
        }
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
        let used = (0..=parts.len().min(own.len())).rev().find(|k| own.ends_with(&parts[..*k])).unwrap_or(0);
        // `#[path]` cho file một tên khác tên module.
        let used = if used == 0 && !parts.is_empty() {
            let lead = &glob.split("::").collect::<Vec<_>>()[..skip];
            let reaches = |k: &usize| {
                let path = [lead, &parts[..*k]].concat().join("::");
                path.is_empty() || self.glob_module(from, &path) == Resolved::Path(file.clone())
            };
            (0..=parts.len()).find(reaches).unwrap_or(0)
        } else {
            used
        };
        let names = self.module_names_of(&file);
        let mut inner = "self".to_string();
        for (i, part) in parts.iter().enumerate().skip(used) {
            let next = format!("{inner}::{part}");
            if names.modules.contains_key(&next) {
                inner = next;
                continue;
            }
            return match self.alias_in(&file, &inner, part) {
                Some(path) => GlobTarget::Alias(file, [&[path.as_str()], &parts[i + 1..]].concat().join("::")),
                None => GlobTarget::Unknown,
            };
        }
        GlobTarget::Module(file, inner)
    }

    /// Từ edition 2018, `api::x` viết ở file không phải gốc crate, `api` không phải
    /// crate trong repo, thì `api` là tên trong phạm vi: tra từ gốc crate ra
    /// `src/api.rs` chỉ là trùng tên.
    fn in_scope_only(&self, file: &str, path: &str) -> bool {
        let first = path.split("::").next().unwrap_or(path);
        // `::redis` có đoạn đầu rỗng: chắc chắn là crate.
        !matches!(first, "" | "crate" | "self" | "super" | "std" | "core" | "alloc")
            && !self.is_root(file)
            && !self.edition_2015(file)
            && self.sibling(file, first).is_none()
    }

    /// Tra `spec` theo tên từ gốc crate: `api::x` ra `src/api/x.rs`. Là đoán, chỉ
    /// dùng khi không lần được `api` là gì: đoán vẫn hơn là im lặng.
    fn by_name(&self, importer: &str, spec: &str) -> Option<Resolved> {
        let root = self.crate_root(importer)?;
        self.rust_module(importer, &root.dir, &spec.split("::").collect::<Vec<_>>(), None, 0, at(root.file.as_deref()))
    }

    /// Như [`Self::by_name`], kèm số đoạn cuối không đưa tới file nào khác.
    fn by_name_left(&self, importer: &str, spec: &str) -> Option<(Resolved, usize)> {
        let root = self.crate_root(importer)?;
        let parts: Vec<_> = spec.split("::").collect();
        let find = |parts| self.rust_module(importer, &root.dir, parts, None, 0, at(root.file.as_deref()));
        let found = find(&parts)?;
        let same = |n: &usize| find(&parts[..parts.len() - n]).as_ref() == Some(&found);
        let left = (1..parts.len()).take_while(same).count();
        Some((found, left))
    }

    /// `name` ở đầu một đường dẫn viết trong `file` là crate ngoài repo.
    fn is_external(&self, file: &str, name: &str) -> bool {
        // `::redis` có đoạn đầu rỗng.
        !matches!(name, "crate" | "self" | "super")
            && (matches!(name, "" | "std" | "core" | "alloc") || self.near_crate(file, name))
            && self.sibling(file, name).is_none()
    }

    fn is_root(&self, file: &str) -> bool {
        self.crate_root(file).and_then(|r| r.file).as_deref() == Some(file)
    }

    /// Đích của `path::rest` viết trong `file`, cho một câu `use` của `importer`.
    /// Lần qua các tên trung gian mà `path` đi qua: `use super::api;`, `pub use
    /// crate::api;` ở `prelude.rs`.
    /// `mod` viết lồng không có file riêng nên cả tên bên trong nó cũng được lần
    /// tiếp.
    fn through(&self, importer: &str, file: &str, path: &str, rest: &str) -> Reach {
        self.follow(importer, file, path, rest, &Terms::default(), None)
    }

    /// Như [`Self::through`], nhưng gặp tên khai ở nhiều nhánh `cfg` thì đi theo mọi
    /// nhánh: `out` nhận file mà mỗi nhánh dẫn tới. Không qua tên nào như thế thì
    /// không thêm gì, vì [`Self::through`] đã nói đủ.
    /// `terms`: điều kiện `cfg` của tên đã đưa tới `path`.
    fn every_arm(&self, importer: &str, file: &str, path: &str, rest: &str, terms: &Terms, out: &mut Vec<String>) {
        if self.has_arms.get() {
            let terms = crate::scan::both_terms(terms, &self.known_terms(importer));
            self.follow(importer, file, path, rest, &terms, Some(out));
        }
    }

    fn follow(
        &self,
        importer: &str,
        file: &str,
        path: &str,
        rest: &str,
        terms: &Terms,
        mut arms: Option<&mut Vec<String>>,
    ) -> Reach {
        let (mut is_module, mut broken) = (false, false);
        // Đích mà một câu `use` khác trong `importer` đã tính.
        let mut reported = None;
        // Điều kiện khi đi tiếp theo một nhánh của tên khai ở `own`; `None` khi nhánh đó
        // không bao giờ có cùng những nhánh đã qua. Crate khác thì cờ khác.
        let root = |f: &str| self.crate_root(f).and_then(|r| r.file);
        let along = |terms: &Terms, own: &str, arm: &Terms| {
            if own != importer && root(own) != root(importer) {
                return Some(Terms::default());
            }
            (!crate::scan::exclusive(terms, arm)).then(|| crate::scan::both_terms(terms, arm))
        };
        // `(file, đường dẫn module, phần còn lại, tới từ glob, đã qua tên nhiều nhánh,
        // điều kiện của các nhánh đã qua)`.
        let mut todo = VecDeque::from([(file.to_string(), path.to_string(), rest, false, false, terms.clone())]);
        let mut seen: HashMap<(String, String, usize, bool), Vec<Terms>> = HashMap::new();
        // `pub use alloc::alloc;`: đường dẫn của nhánh lại mở đầu bằng chính tên đó, nên
        // mỗi tên chỉ rẽ một lần.
        let mut forks: HashMap<_, Vec<Terms>> = HashMap::new();
        let mut unwrapped = HashSet::new();
        while let Some((file, path, rest, globbed, forked, terms)) = todo.pop_front() {
            let fork = if arms.is_some() { self.fork(&file, &path) } else { None };
            let mut itself = false;
            if let Some((name, next)) = fork {
                if let Some(terms) = widen(forks.entry((name, rest.len())).or_default(), terms.clone()) {
                    for (file, path, arm) in next {
                        let Some(terms) = along(&terms, &file, &arm) else { continue };
                        if todo.len() < MAX_THROUGH && self.step() {
                            todo.push_back((file, path, rest, globbed, true, terms));
                        }
                    }
                    continue;
                }
                // Nhánh `mod k { … }` của chính tên vừa rẽ.
                itself = true;
            }
            let at = if itself && let GlobTarget::Module(own, inner) = self.glob_target(&file, &path) {
                ModuleAt::Module(Rc::new(Place { file: file.clone(), path: path.clone(), own, inner }))
            } else {
                self.module_at(&file, &path)
            };
            if arms.is_some() && matches!(at, ModuleAt::Broken) {
                // Tên nhiều nhánh nằm sau một glob: `use crate::prelude::k;`.
                // `pub use k::sys::k;` làm đường dẫn dài thêm mãi. [`Self::split_at`]
                // cũng chỉ đọc ngần ấy đoạn.
                let short = path.split("::").nth(MAX_PARTS).is_none();
                if short && unwrapped.len() < MAX_THROUGH && unwrapped.insert((file.clone(), path.clone(), rest.len(), terms.clone())) {
                    for (file, path) in self.unwrap_name(&file, &path) {
                        if todo.len() < MAX_THROUGH && self.step() {
                            todo.push_back((file, path, rest, globbed, forked, terms.clone()));
                        }
                    }
                }
                continue;
            }
            let at = match at {
                ModuleAt::Module(at) => at,
                ModuleAt::NotModule => continue,
                ModuleAt::Broken => {
                    broken = true;
                    continue;
                }
            };
            let Place { file, path, own, inner } = &*at;
            is_module = true;
            // Hai module có thể `use` lẫn nhau.
            let Some(terms) = widen(seen.entry((own.clone(), inner.clone(), rest.len(), forked)).or_default(), terms) else { continue };
            let (first, tail) = rest.split_once("::").unwrap_or((rest, ""));
            let names = self.module_names_of(own);
            let Some(module) = names.modules.get(inner) else {
                broken = true;
                continue;
            };
            let name = module.names.get(first);
            if inner == "self" && (!globbed || name.is_some() || !module.calls.is_empty()) {
                let found = self.rust(file, &join_path(path, rest));
                // Glob có thể không đưa vào tên này.
                if !globbed || name.is_some() || found != Resolved::Path(own.clone()) {
                    if let Some(arms) = arms.as_deref_mut() {
                        if forked && reported.as_ref() != Some(&found) {
                            arms.extend(found.path());
                        }
                        continue;
                    }
                    return if reported.as_ref() == Some(&found) { Reach::Nothing } else { Reach::Found(found) };
                }
            }
            match name {
                Some(name) if name.split => {
                    if arms.is_none() {
                        return Reach::Broken;
                    }
                    todo.extend(name.arms.iter().zip(&name.arm_terms).filter_map(|(path, arm)| {
                        Some((own.clone(), path.clone(), tail, false, true, along(&terms, own, arm)?))
                    }));
                }
                Some(ModuleName { path: Some(next), .. }) => {
                    if own == importer {
                        reported = Some(self.rust(own, next));
                    }
                    todo.push_back((own.clone(), next.clone(), tail, false, forked, terms));
                }
                Some(_) if arms.is_some() => {}
                Some(_) => return Reach::Nothing,
                None => {
                    // Macro có thể đã sinh ra tên này.
                    broken |= module.includes || !module.calls.is_empty() || module.globs.len() > MAX_THROUGH;
                    for glob in module.globs.iter().take(MAX_THROUGH) {
                        if todo.len() < MAX_THROUGH && self.step() {
                            todo.push_back((own.clone(), glob.path.clone(), rest, true, forked, terms.clone()));
                        } else {
                            broken = true;
                            break;
                        }
                    }
                }
            }
        }
        match (broken, is_module) {
            (true, _) => Reach::Broken,
            (false, true) => Reach::Nothing,
            (false, false) => Reach::NotModule,
        }
    }

    /// Một bước của [`Self::find_module_at`]: nơi `path` trỏ tới, hay các glob có thể
    /// đã đưa đoạn cuối của nó vào.
    fn unwrap_name(&self, file: &str, path: &str) -> Vec<(String, String)> {
        match self.glob_target(file, path) {
            GlobTarget::Alias(file, path) => return vec![(file, path)],
            GlobTarget::Module(..) => return Vec::new(),
            GlobTarget::Unknown => {}
        }
        let (parent, last) = path.rsplit_once("::").unwrap_or(("self", path));
        match self.glob_target(file, parent) {
            GlobTarget::Alias(file, parent) => vec![(file, join_path(&parent, last))],
            GlobTarget::Module(own, inner) => {
                let names = self.module_names_of(&own);
                let module = names.modules.get(&inner).filter(|m| !m.names.contains_key(last));
                let globs = module.into_iter().flat_map(|m| m.globs.iter().take(MAX_THROUGH));
                globs.map(|glob| (own.clone(), join_path(&glob.path, last))).collect()
            }
            GlobTarget::Unknown => Vec::new(),
        }
    }

    /// Khi `path` đi qua một tên khai ở nhiều nhánh `cfg`: đường dẫn theo từng nhánh.
    /// Kèm chỗ khai tên đó: `(file, module, tên)`.
    #[allow(clippy::type_complexity)]
    fn fork(&self, file: &str, path: &str) -> Option<((String, String, String), Vec<(String, String, Terms)>)> {
        const MAX_ALIASES: usize = 32;

        let (mut file, mut path) = (file.to_string(), path.to_string());
        for _ in 0..MAX_ALIASES {
            // `pub use k as j;` với `k` khai ở nhiều nhánh ngay trong file.
            let first = path.split("::").next().unwrap_or(&path);
            let names = self.module_names_of(&file);
            let here = names.modules.get("self").and_then(|m| m.names.get(first)).is_some_and(|n| !n.arms.is_empty());
            let here = here.then(|| (file.clone(), "self".to_string(), 0));
            if let Some((own, inner, at)) = here.or_else(|| self.split_at(&file, &path)) {
                let rest = path.split("::").skip(at + 1).collect::<Vec<_>>().join("::");
                let names = self.module_names_of(&own);
                let name = path.split("::").nth(at)?;
                let ModuleName { arms, arm_terms, .. } = names.modules.get(&inner)?.names.get(name)?;
                let next = arms.iter().zip(arm_terms).map(|(arm, terms)| (own.clone(), join_path(arm, &rest), terms.clone())).collect();
                return (!arms.is_empty()).then(|| ((own.clone(), inner.clone(), name.to_string()), next));
            }
            match self.glob_target(&file, &path) {
                GlobTarget::Alias(next, target) => (file, path) = (next, target),
                _ => return None,
            }
        }
        None
    }

    /// Một bước của [`Self::through`]; `false` khi cả lần quét đã đi quá nhiều.
    fn step(&self) -> bool {
        const MAX_STEPS: usize = 1_000_000;

        if self.in_arm.get() {
            self.arm_steps.set(self.arm_steps.get() + 1);
            return !self.arms_spent();
        }
        let steps = self.through_steps.get();
        self.through_steps.set(steps + 1);
        steps < MAX_STEPS
    }

    /// Chạy `f` bằng ngân sách riêng khi nó đi theo một nhánh `cfg` khác, để không lấy
    /// mất phần của đích chính.
    fn on_arm<T>(&self, arm: bool, f: impl FnOnce() -> T) -> T {
        let outer = self.in_arm.replace(arm || self.in_arm.get());
        let out = f();
        self.in_arm.set(outer);
        out
    }

    /// Sang file khác thì ngân sách của nhánh khác tính lại từ đầu.
    fn arms_of(&self, importer: &str) {
        if *self.arm_file.borrow() != importer {
            self.arm_file.replace(importer.to_string());
            self.arm_steps.set(0);
        }
    }

    fn arms_spent(&self) -> bool {
        const MAX_STEPS: usize = 200_000;

        self.arm_steps.get() > MAX_STEPS
    }

    /// Module mà `path` viết trong `file` trỏ tới, sau mọi tên trung gian và glob.
    fn module_at(&self, file: &str, path: &str) -> ModuleAt {
        let key = (file.to_string(), path.to_string());
        if let Some(found) = self.modules_at.borrow().get(&key) {
            return found.clone();
        }
        let found = self.find_module_at(file, path);
        // Dở dang vì nhánh khác hết ngân sách thì không để lại cho đích chính.
        if !self.in_arm.get() || !self.arms_spent() {
            self.modules_at.borrow_mut().insert(key, found.clone());
        }
        found
    }

    fn find_module_at(&self, file: &str, path: &str) -> ModuleAt {
        /// Số tên nối tiếp nhau. `use a::x as b; use b::x as c; …` làm đường dẫn dài
        /// thêm ở mỗi tên.
        const MAX_ALIASES: usize = 32;

        let mut broken = false;
        let mut aliases = 0;
        let mut todo = VecDeque::from([(file.to_string(), path.to_string())]);
        let mut seen: HashSet<(String, String)> = HashSet::new();
        while let Some((file, path)) = todo.pop_front() {
            if !seen.insert((file.clone(), path.clone())) {
                continue;
            }
            if seen.len() > MAX_THROUGH || self.is_split(&file, &path) {
                return ModuleAt::Broken;
            }
            match self.glob_target(&file, &path) {
                GlobTarget::Module(own, inner) => return ModuleAt::Module(Rc::new(Place { file, path, own, inner })),
                GlobTarget::Alias(file, path) => {
                    aliases += 1;
                    if aliases > MAX_ALIASES {
                        return ModuleAt::Broken;
                    }
                    todo.push_back((file, path));
                    continue;
                }
                GlobTarget::Unknown => {}
            }
            if self.is_external(&file, path.split("::").next().unwrap_or(&path)) {
                continue;
            }
            // `crate::prelude::api` với `pub use crate::*;` ở `prelude.rs`.
            let Some((parent, last)) = path.rsplit_once("::") else {
                broken = true;
                continue;
            };
            match self.glob_target(&file, parent) {
                GlobTarget::Alias(file, parent) => todo.push_back((file, join_path(&parent, last))),
                GlobTarget::Module(own, inner) => {
                    let names = self.module_names_of(&own);
                    let Some(module) = names.modules.get(&inner) else {
                        broken = true;
                        continue;
                    };
                    match module.names.get(last) {
                        // Kiểu khai tại chỗ.
                        Some(ModuleName { path: None, .. }) => continue,
                        // `mod x;` mà không ra file: đặt bằng `#[path]`.
                        Some(_) => broken = true,
                        None => {
                            // Không phải kiểu, module hay `use`: là hàm, hằng.
                            broken |= module.includes || !module.calls.is_empty() || module.globs.len() > MAX_THROUGH;
                            for glob in module.globs.iter().take(MAX_THROUGH) {
                                if todo.len() < MAX_THROUGH && self.step() {
                                    todo.push_back((own.clone(), join_path(&glob.path, last)));
                                } else {
                                    broken = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                GlobTarget::Unknown => broken = true,
            }
        }
        if broken { ModuleAt::Broken } else { ModuleAt::NotModule }
    }

    /// `path` đi qua một tên có hai đường dẫn ở hai nhánh `cfg`.
    fn is_split(&self, file: &str, path: &str) -> bool {
        self.split_at(file, path).is_some()
    }

    /// Chỗ `path` đi qua một tên như thế: file và module khai nó, và nó là đoạn thứ
    /// mấy của `path`.
    fn split_at(&self, file: &str, path: &str) -> Option<(String, String, usize)> {
        let parts: Vec<&str> = path.split("::").take(MAX_PARTS).collect();
        for at in 1..parts.len() {
            let GlobTarget::Module(own, inner) = self.glob_target(file, &parts[..at].join("::")) else { return None };
            let names = self.module_names_of(&own);
            if names.modules.get(&inner).and_then(|m| m.names.get(parts[at])).is_some_and(|n| n.split) {
                return Some((own, inner, at));
            }
        }
        None
    }

    /// Đường dẫn mà `name` đại diện trong module `inner` của `file`, khi đó là
    /// tên nhập bằng `use`, không phải module con.
    fn alias_in(&self, file: &str, inner: &str, name: &str) -> Option<String> {
        let names = self.module_names_of(file);
        let path = names.modules.get(inner)?.names.get(name)?.path.clone()?;
        (path != format!("{inner}::{name}")).then_some(path)
    }

    fn glob_module(&self, from: &str, glob: &str) -> Resolved {
        let key = (from.to_string(), glob.to_string());
        if let Some(found) = self.glob_modules.borrow().get(&key) {
            return found.clone();
        }
        // Không nhìn xuyên re-export ở file gốc: nơi gọi tự lần tên đó.
        let found = self.rust_at(from, glob, MAX_REEXPORT_DEPTH);
        self.glob_modules.borrow_mut().insert(key, found.clone());
        found
    }

    fn module_names_of(&self, file: &str) -> Rc<ModuleNames> {
        if let Some(found) = self.module_names.borrow().get(file) {
            return Rc::clone(found);
        }
        let text = crate::read_config(&self.root.join(file)).unwrap_or_default();
        let found = Rc::new(crate::scan::rust_module_names(crate::strip_bom(&text)));
        if !self.has_arms.get() && found.modules.values().any(|m| m.names.values().any(|n| !n.arms.is_empty())) {
            self.has_arms.set(true);
        }
        self.module_names.borrow_mut().insert(file.to_string(), Rc::clone(&found));
        found
    }

    fn rust_at(&self, importer: &str, spec: &str, depth: usize) -> Resolved {
        self.rust_seen(importer, importer, spec, depth)
    }

    /// `spec` viết trong `importer`, nhìn từ `viewer`: `lib.rs` có `pub use sys::Conn;` mà
    /// `sys` đặt ở hai file theo `cfg`, thì file nằm trong một nhánh chỉ thấy nhánh đó.
    fn rust_seen(&self, viewer: &str, importer: &str, spec: &str, depth: usize) -> Resolved {
        // `::a::b` chỉ có thể là crate `a`. Bộ quét ghi mọi đường dẫn viết
        // thẳng `a::b()` theo dạng này, dù `a` có thể tới từ `use super::*`:
        // không phải crate mà `Cargo.toml` khai thì không có cạnh, và không
        // đoán sang module trùng tên ở gốc crate.
        let spec = match spec.strip_prefix("::") {
            Some(rest) => {
                let name = rest.split("::").next().unwrap_or_default();
                if !self.names_crate(importer, name) {
                    // Edition 2015: `::a::b` tính từ gốc crate.
                    return match self.crate_root(importer) {
                        Some(r) if self.edition_2015(importer) => {
                            let parts: Vec<&str> = rest.split("::").collect();
                            self.rust_module(viewer, &r.dir, &parts, None, depth, at(r.file.as_deref())).unwrap_or(Resolved::Internal)
                        }
                        _ => Resolved::Internal,
                    };
                }
                if self.sibling(importer, name).is_none() {
                    return Resolved::Package(name.to_string());
                }
                rest
            }
            None => spec,
        };
        // `split` luôn trả ít nhất một phần tử, kể cả với chuỗi rỗng.
        let mut parts: Vec<&str> = spec.split("::").collect();
        let root = self.crate_root(importer);
        // Module mà phần còn lại của đường dẫn tính từ đó.
        let mut from;

        let base = match parts[0] {
            "crate" => {
                parts.remove(0);
                // File dùng chung cho nhiều crate — `tests/common/mod.rs` — thì
                // không biết `crate::` là crate nào. Không đoán.
                match &root {
                    Some(r) => {
                        from = at(r.file.as_deref());
                        r.dir.clone()
                    }
                    None => return Resolved::Internal,
                }
            }
            "self" => {
                parts.remove(0);
                from = at(Some(importer));
                self.module_dir(importer)
            }
            "super" => {
                let mut d = self.module_dir(importer);
                from = at(Some(importer));
                while parts.first() == Some(&"super") {
                    parts.remove(0);
                    // File không nằm ở chỗ thường lệ: module chứa nó là nơi viết `#[path]`.
                    let outer = from.as_ref().and_then(|(file, inner)| match inner.rsplit_once("::") {
                        Some((outer, _)) => Some((file.clone(), outer.to_string())),
                        None => self.mounted(file).map(|m| (m.file, m.inner)),
                    });
                    if let Some((file, inner)) = outer {
                        d = self.inner_dir(&file, &inner);
                        from = Some((file, inner));
                        continue;
                    }
                    d = match d.rsplit_once('/') {
                        Some((up, _)) => up.to_string(),
                        None if !d.is_empty() => String::new(),
                        None => return Resolved::Internal,
                    };
                    from = at(self.dir_module(&d, root.as_ref()).as_deref());
                }
                d
            }
            "std" | "core" | "alloc" => return Resolved::Package(parts[0].to_string()),
            // Crate anh em trong workspace, rồi tới edition 2015 cho phép
            // `use some_module::x` trỏ vào chính crate. Hết hai cách đó mới
            // coi là crate bên ngoài.
            other => {
                if let Some(c) = self.sibling(importer, other) {
                    let src = c.src.clone();
                    let viewer = if viewer == importer { self.viewer(importer, other) } else { viewer };
                    parts.remove(0);
                    let lib = self.package_roots(&self.package_dir(&format!("{src}/lib.rs"))).iter().find(|r| r.lib && r.dir == src).map(|r| r.file.clone());
                    return match self.rust_module(viewer, &src, &parts, None, depth, at(lib.as_deref())) {
                        Some(found) => found,
                        // Crate anh em có thật nhưng không lần ra module: đích
                        // vẫn là crate đó, lấy chính thư mục src của nó.
                        None => Resolved::Path(src),
                    };
                }
                // Không dùng file gốc ở đây: `serde::X` không có module file
                // nào thì là crate ngoài, không phải một item ở gốc crate.
                let (base, file) = root.map_or_else(|| (self.crate_src(importer), None), |r| (r.dir, r.file));
                // Có `src/redis.rs` mà file này không khai `mod redis;` thì
                // `redis` đã khai trong `Cargo.toml` vẫn là crate.
                let child = || {
                    if !self.is_root(importer) {
                        return false;
                    }
                    let names = self.module_names_of(importer);
                    let path = names.modules.get("self").and_then(|m| m.names.get(other)).and_then(|n| n.path.as_ref());
                    path.is_some_and(|p| p.strip_prefix("self::") == Some(other))
                };
                return self
                    .rust_module(viewer, &base, &parts, None, depth, at(file.as_deref()))
                    .filter(|_| self.edition_2015(importer) || !self.near_crate(importer, other) || child())
                    .unwrap_or_else(|| Resolved::Package(other.to_string()));
            }
        };
        // Không ra file nào nghĩa là `mod` viết lồng trong một file không phải
        // gốc crate — không có cạnh để vẽ.
        self.rust_module(viewer, &base, &parts, root.as_ref(), depth, from).unwrap_or(Resolved::Internal)
    }

    /// Đoạn cuối của `use` thường là tên item chứ không phải module, và không
    /// biết trước có bao nhiêu đoạn như vậy. Thử từ đường dẫn dài nhất xuống
    /// ngắn nhất, lấy cái đầu tiên ra file.
    ///
    /// Tới chính thư mục gốc crate thì module là file gốc — `lib.rs`, không
    /// phải `src.rs` hay `src/mod.rs` — và tên còn lại là một item ở gốc. Xem
    /// [`Resolver::root_item`].
    fn rust_module(
        &self,
        importer: &str,
        base: &str,
        parts: &[&str],
        root: Option<&CrateRoot>,
        depth: usize,
        from: Option<(String, String)>,
    ) -> Option<Resolved> {
        if let Some(found) = self.module_file(importer, base, parts, from.clone()) {
            return Some(Resolved::Path(found));
        }
        // Không đoạn nào là module: đích là chính `base` — `use super::Import`
        // trỏ vào module cha.
        // `super` của file mà một binary đặt bằng `#[path]`: file gốc của binary đó.
        if let Some((file, _)) = from.as_ref().filter(|(file, inner)| root.is_some() && inner == "self" && self.is_root(file)) {
            return Some(self.root_item(importer, file, parts, depth));
        }
        if let Some(r) = root
            && r.dir == base
            && from.as_ref().is_none_or(|(file, inner)| r.file.as_ref() == Some(file) && inner == "self")
        {
            return r.file.as_deref().map(|f| self.root_item(importer, f, parts, depth));
        }
        // `self`, `super` của một file đặt bằng `#[path]`.
        if let Some((file, _)) = from.filter(|_| root.is_some()) {
            return Some(Resolved::Path(file));
        }
        if base.is_empty() { None } else { self.first_file([format!("{base}.rs"), format!("{base}/mod.rs")]).map(Resolved::Path) }
    }

    /// File của module dài nhất trên đường `parts`, đi từ thư mục `base`. `from`
    /// là module ở đó: file, và module trong file. `importer` là file viết đường dẫn.
    fn module_file(&self, importer: &str, base: &str, parts: &[&str], from: Option<(String, String)>) -> Option<String> {
        // Đi từ ngắn tới dài và dừng ở thư mục không có thật: file của đoạn
        // sau nằm trong thư mục của đoạn trước, nên chi phí theo độ sâu thật
        // của cây thư mục, không theo số đoạn mà người viết bịa ra.
        let mut path = base.to_string();
        let mut longest = None;
        let (file, mut inner) = from.unzip();
        let mut placements = file.as_deref().map(|f| self.placements_of(f)).unwrap_or_default();
        for (i, part) in parts.iter().enumerate() {
            let outer = inner.take().unwrap_or_else(|| "self".to_string());
            let name = format!("{outer}::{part}");
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            // File đặt bằng `#[path]` nằm cùng thư mục với module con, nên `mod lib { … }`
            // trong nó dễ trùng tên một file chẳng liên quan.
            let nested = i == 0
                && longest.is_none()
                && file.as_deref().is_some_and(|f| {
                    self.mounted(f).is_some_and(|m| m.by_path) && self.module_names_of(f).modules.contains_key(&name)
                });
            let usual = || if nested { None } else { self.first_file([format!("{path}.rs"), format!("{path}/mod.rs")]) };
            let next = match placements.get(&name) {
                Some(Placement { dir: Some(dir), .. }) => {
                    path.clone_from(dir);
                    inner = Some(name);
                    continue;
                }
                Some(placement) => {
                    let usual = if placement.plain { usual() } else { None };
                    let here = self.presence(importer);
                    let mut places: Vec<String> = usual.iter().cloned().collect();
                    places.extend(placement.files.iter().filter(|(f, _)| self.exists(f)).map(|(f, _)| f.clone()));
                    // Nơi viết đường dẫn chỉ có mặt cùng một trong các file đó.
                    if places.len() > 1 {
                        if let Some(own) = places.iter().find(|f| here.chain.contains(*f)).cloned() {
                            places = vec![own];
                        } else if places.iter().any(|f| self.may_coexist(importer, f)) {
                            places.retain(|f| self.may_coexist(importer, f));
                        }
                    }
                    let mut places = places.into_iter();
                    let Some(first) = places.next() else { break };
                    for other in places {
                        self.has_others.set(true);
                        if self.gathers() {
                            let found = self.module_file(importer, dir_of(&other), &parts[i + 1..], at(Some(&other)));
                            self.other_place(Resolved::Path(found.unwrap_or(other)));
                        }
                    }
                    if usual.as_ref() != Some(&first) {
                        path = dir_of(&first).to_string();
                    }
                    Some(first)
                }
                None => usual(),
            };
            match next {
                Some(next) => {
                    placements = self.placements_of(&next);
                    longest = Some(next);
                }
                None => inner = Some(name),
            }
            if placements.is_empty() && !self.dir_exists(&path) {
                break;
            }
        }
        longest
    }

    /// File của module có thư mục `dir`.
    fn dir_module(&self, dir: &str, root: Option<&CrateRoot>) -> Option<String> {
        match root {
            Some(r) if r.dir == dir => r.file.clone(),
            _ if dir.is_empty() => None,
            _ => self.first_file([format!("{dir}.rs"), format!("{dir}/mod.rs")]),
        }
    }

    /// `file` có viết `mod name;` không: thân ở file khác, không phải `mod name { … }`,
    /// chú thích hay chuỗi. `m!{ mod name }`: dấu `;` do macro thêm.
    fn declares(&self, file: &str, name: &str) -> bool {
        if !self.mods_of(file).names.contains(name) {
            return false;
        }
        if let Some(found) = self.declared.borrow().get(file) {
            return found.contains(name);
        }
        let text = crate::read_config(&self.root.join(file)).unwrap_or_default();
        let toks = Lang::Rust.tokens(&text);
        let found: HashSet<String> = toks
            .windows(3)
            .filter_map(|t| match (&t[0].tok, &t[1].tok, &t[2].tok) {
                (Tok::Word(word), Tok::Word(name), next) if word == "mod" && *next != Tok::Punct('{') => Some(name.trim_start_matches("r#").to_string()),
                _ => None,
            })
            .collect();
        let has = found.contains(name);
        self.declared.borrow_mut().insert(file.to_string(), found);
        has
    }

    fn mods_of(&self, file: &str) -> Rc<FileMods> {
        if let Some(found) = self.file_mods.borrow().get(file) {
            return Rc::clone(found);
        }
        let text = crate::read_config(&self.root.join(file)).unwrap_or_default();
        let found = Rc::new(FileMods { names: mods_in(&text), places: may_place(&text), macros: text.contains("macro_rules") });
        self.file_mods.borrow_mut().insert(file.to_string(), Rc::clone(&found));
        found
    }

    fn placements_of(&self, file: &str) -> Placements {
        if let Some(found) = self.placements.borrow().get(file) {
            return Rc::clone(found);
        }
        let mut out = HashMap::new();
        if self.mods_of(file).places {
            let names = self.module_names_of(file);
            // `mod a { #[path = "p"] mod b { … } }`: module ngoài trước.
            let mut modules: Vec<_> = names.modules.iter().filter(|(_, m)| !m.placed.is_empty()).collect();
            modules.sort_by_key(|(inner, _)| inner.len());
            for (inner, module) in modules {
                let base = if inner == "self" { dir_of(file).to_string() } else { self.inline_dir(file, inner, &out) };
                for (name, placed) in &module.placed {
                    let files: Vec<_> = placed.files.iter().filter_map(|(f, t)| Some((place(&base, f)?, t.clone()))).collect();
                    let dir = if placed.inline { files.first().map(|(dir, _)| dir.clone()) } else { None };
                    if !placed.inline || dir.is_some() {
                        out.insert(format!("{inner}::{name}"), Placement { files, plain: placed.plain, dir });
                    }
                }
            }
        }
        let out = Rc::new(out);
        self.placements.borrow_mut().insert(file.to_string(), Rc::clone(&out));
        out
    }

    /// Thư mục chứa module con của module `inner` trong `file`.
    fn inner_dir(&self, file: &str, inner: &str) -> String {
        if inner == "self" { self.module_dir(file) } else { self.inline_dir(file, inner, &self.placements_of(file)) }
    }

    fn inline_dir(&self, file: &str, inner: &str, placements: &HashMap<String, Placement>) -> String {
        let mut dir = self.module_dir(file);
        let mut at = "self".to_string();
        for part in inner.split("::").skip(1) {
            at = format!("{at}::{part}");
            dir = match placements.get(&at).and_then(|p| p.dir.clone()) {
                Some(placed) => placed,
                None if dir.is_empty() => part.to_string(),
                None => format!("{dir}/{part}"),
            };
        }
        dir
    }

    /// Module chứa `file`, khi `file` không nằm ở chỗ mà tên module nói: nó, hay
    /// module chứa nó, đặt bằng `#[path]`.
    fn mounted(&self, file: &str) -> Option<Mount> {
        if let Some(found) = self.mounted.borrow().get(file) {
            return found.clone();
        }
        let found = self.find_mounted(file);
        self.mounted.borrow_mut().insert(file.to_string(), found.clone());
        found
    }

    fn find_mounted(&self, file: &str) -> Option<Mount> {
        let root = self.crate_root(file)?;
        if root.file.as_deref() == Some(file) {
            return None;
        }
        let own = module_dir(file);
        let (up, stem) = own.rsplit_once('/').unwrap_or(("", &own));
        let declares = |f: &str| f != file && self.declares(f, stem);
        if self.dir_module(up, Some(&root)).is_some_and(|parent| declares(&parent)) {
            return None;
        }
        let mounts = self.mounts_under(&root.dir);
        if let Some((parent, inner, terms)) = mounts.at.get(file) {
            return Some(Mount { file: parent.clone(), inner: inner.clone(), by_path: true, terms: terms.clone() });
        }
        let parent = mounts.in_dir.get(up)?.iter().find(|f| declares(f))?;
        let terms = self.mod_terms(parent, "self", stem);
        Some(Mount { file: parent.clone(), inner: "self".to_string(), by_path: false, terms })
    }

    /// Điều kiện `cfg` của `mod name` viết trong module `inner` của `file`, kể cả của
    /// các `mod` viết lồng chứa nó.
    fn mod_terms(&self, file: &str, inner: &str, name: &str) -> Terms {
        let names = self.module_names_of(file);
        let mut out = Terms::default();
        let mut module = "self".to_string();
        for part in inner.split("::").skip(1).chain((!name.is_empty()).then_some(name)) {
            if let Some(terms) = names.modules.get(&module).and_then(|m| m.mods.get(part)) {
                out = crate::scan::both_terms(&out, terms);
            }
            module = format!("{module}::{part}");
        }
        out
    }

    fn presence(&self, file: &str) -> Rc<Presence> {
        const MAX_DEPTH: usize = 64;

        if let Some(found) = self.presence.borrow().get(file) {
            return Rc::clone(found);
        }
        // `(file, điều kiện của `mod` đưa nó vào)`, từ `file` lên gốc crate.
        let mut path: Vec<(String, Terms)> = Vec::new();
        let mut by_path = false;
        let mut at = file.to_string();
        while path.len() < MAX_DEPTH && path.iter().all(|(known, _)| *known != at) {
            let Some(root) = self.crate_root(&at).filter(|r| r.file.as_deref() != Some(&at)) else {
                path.push((at, Terms::default()));
                break;
            };
            let (parent, terms) = match self.mounted(&at) {
                Some(m) => {
                    by_path = true;
                    let outer = self.mod_terms(&m.file, &m.inner, "");
                    (Some(m.file), crate::scan::both_terms(&outer, &m.terms))
                }
                None => {
                    let own = module_dir(&at);
                    let (up, stem) = own.rsplit_once('/').unwrap_or(("", &own));
                    let parent = self.dir_module(up, Some(&root));
                    let terms = parent.as_ref().map(|p| self.mod_terms(p, "self", stem));
                    (parent, terms.unwrap_or_default())
                }
            };
            path.push((at, terms));
            let Some(parent) = parent else { break };
            at = parent;
        }
        let matters = by_path || path.iter().any(|(_, terms)| !terms.is_empty());
        let top = path.last().map(|(file, _)| file.clone()).unwrap_or_default();
        let mut out = Presence { top, ..Presence::default() };
        let mut sure = true;
        for (file, terms) in path {
            // Từ đây lên có hơn một đường, mỗi đường một điều kiện.
            let sites = if matters { self.mounts_of(&file) } else { Some(Sites::One) };
            out.chain.insert(file);
            match sites {
                // `crate::` ở mỗi crate là một nơi khác, mà ta chỉ tra một: không loại nhánh nào.
                Some(Sites::ManyCrates) => {
                    out.terms = Terms::default();
                    break;
                }
                Some(Sites::Many) => break,
                _ => {}
            }
            sure &= sites.is_some();
            if sure {
                out.terms = crate::scan::both_terms(&out.terms, &terms);
            }
        }
        let out = Rc::new(out);
        self.presence.borrow_mut().insert(file.to_string(), Rc::clone(&out));
        out
    }

    /// Số `mod` có thân là `file`, tính cả các crate khác trong repo. `None` khi repo lớn
    /// quá nên không đọc được hết.
    fn mounts_of(&self, file: &str) -> Option<Sites> {
        let sites = self.path_sites.get_or_init(|| {
            let mut files = Vec::new();
            if !self.rust_files("", |file| files.push(file)) {
                return None;
            }
            let mut out = PathSites::default();
            for file in files.iter().filter(|f| self.mods_of(f).places) {
                for (name, placement) in self.placements_of(file).iter().filter(|(_, p)| p.dir.is_none()) {
                    // Cùng một `mod` mà có lúc không có `#[path]` thì vẫn là một chỗ.
                    for (target, _) in &placement.files {
                        out.at.entry(target.clone()).or_default().insert((file.clone(), name.clone()));
                    }
                }
            }
            for file in out.at.keys() {
                for name in &self.mods_of(file).names {
                    out.plain.entry((dir_of(file).to_string(), name.clone())).or_default().push(file.clone());
                }
            }
            Some(out)
        });
        let sites = sites.as_ref()?;
        let mut found = sites.at.get(file).cloned().unwrap_or_default();
        // `mod net;` ở chỗ thường lệ: `lib.rs` và `main.rs` cùng khai nó, hay `sys/a.rs`
        // và `sys/b.rs` đều đặt bằng `#[path]`.
        let own = module_dir(file);
        let (up, stem) = own.rsplit_once('/').unwrap_or(("", &own));
        let root = self.crate_root(file);
        let mut parents: Vec<String> = sites.plain.get(&(up.to_string(), stem.to_string())).cloned().unwrap_or_default();
        match root.filter(|r| r.dir == up) {
            Some(_) => parents.extend(self.package_roots(&self.package_dir(file)).iter().filter(|r| r.dir == up).map(|r| r.file.clone())),
            None => parents.extend(self.dir_module(up, None)),
        }
        let declares = |f: &String| f != file && self.declares(f, stem);
        found.extend(parents.into_iter().filter(declares).map(|f| (f, format!("self::{stem}"))));
        if found.len() < 2 {
            return Some(Sites::One);
        }
        let mut crates = found.iter().map(|(f, _)| self.crate_root(f).and_then(|r| r.file));
        let first = crates.next();
        Some(if crates.all(|c| Some(c) == first) { Sites::Many } else { Sites::ManyCrates })
    }

    fn mounts_under(&self, dir: &str) -> Rc<Mounts> {
        if let Some(found) = self.mounts.borrow().get(dir) {
            return Rc::clone(found);
        }
        let mut files = Vec::new();
        self.rust_files(dir, |file| files.push(file));
        files.retain(|f| self.mods_of(f).places);
        // File đặt ở nhiều crate: tính theo crate có thư mục đó trước.
        files.sort_by_cached_key(|f| (self.crate_root(f).is_none_or(|r| r.dir != dir), f.clone()));
        // Đường dẫn viết trong `mod` lồng tính từ thư mục của file chứa nó, mà file đó
        // cũng có thể đặt bằng `#[path]`: tầng ngoài cùng trước.
        let mut out = Mounts::default();
        for file in &files {
            let names = self.module_names_of(file);
            for placed in names.modules.get("self").iter().flat_map(|m| m.placed.values()).filter(|p| !p.inline) {
                for (target, terms) in placed.files.iter().filter_map(|(f, t)| Some((place(dir_of(file), f)?, t))) {
                    out.add(target, file, "self", terms);
                }
            }
        }
        self.mounts.borrow_mut().insert(dir.to_string(), Rc::new(out));
        self.mounted.borrow_mut().clear();
        let mut out = Mounts::default();
        for file in &files {
            let placements = self.placements_of(file);
            let mut all: Vec<_> = placements.iter().filter(|(_, p)| p.dir.is_none()).collect();
            all.sort_unstable_by_key(|(name, _)| *name);
            for (name, placement) in all {
                let inner = name.rsplit_once("::").map_or("self", |(inner, _)| inner);
                placement.files.iter().for_each(|(target, terms)| out.add(target.clone(), file, inner, terms));
            }
        }
        let out = Rc::new(out);
        self.mounts.borrow_mut().insert(dir.to_string(), Rc::clone(&out));
        self.mounted.borrow_mut().clear();
        out
    }

    /// `name` là một item ở gốc crate. Đích là nơi nó được định nghĩa: viết
    /// thẳng trong file gốc thì là file gốc; do file gốc nhập vào bằng `use` —
    /// `pub use error::Error` — thì là nơi `use` đó trỏ tới.
    ///
    /// Không nhìn xuyên thì file gốc thành chỗ rửa phụ thuộc: `deny Scan ->
    /// Model` lách được bằng `use crate::Document`, vì `Document` đi qua
    /// `lib.rs`. Ở tokio, 56 trên 67 câu `use crate::<item gốc>` là re-export.
    fn root_item(&self, importer: &str, root_file: &str, parts: &[&str], depth: usize) -> Resolved {
        if let Some((name, rest)) = parts.split_first()
            && depth < MAX_REEXPORT_DEPTH
        {
            let bindings = self.bindings_of(root_file);
            if let Some((_, spec)) = bindings.iter().find(|(bound, _)| bound == name) {
                let found = self.rust_seen(importer, root_file, &join_path(self.bare_crate(root_file, spec), &rest.join("::")), depth + 1);
                if matches!(found, Resolved::Path(_) | Resolved::Package(_)) {
                    return found;
                }
            } else {
                let mut found = (*self.root_inside(root_file, parts, depth)).clone();
                // `mod unix;` và `pub use windows::*;` ở hai nhánh của một `cfg_if!`: file
                // trong `unix` không bao giờ thấy tên của `windows`.
                // Không còn đích nào thì tên đó khai ở một chỗ không đọc được.
                if !found.is_empty() {
                    let own = self.crate_root(importer).and_then(|r| r.file).as_deref() == Some(root_file)
                        || self.presence(importer).top == root_file;
                    let here = self.known_terms(importer);
                    found.retain(|(found, terms)| {
                        let present = |target: &str| target == importer || self.may_coexist(importer, target);
                        let apart = if own { crate::scan::exclusive(terms, &here) } else { crate::scan::needs_test(terms) };
                        !apart && found.clone().path().is_none_or(|p| present(&p))
                    });
                }
                let found: Vec<Resolved> = found.into_iter().map(|(found, _)| found).collect();
                // Chỉ file mới gom được là đích khác, nên crate đứng trước.
                let first = found.iter().position(|f| matches!(f, Resolved::Package(_))).unwrap_or(0);
                for (_, other) in found.iter().enumerate().filter(|(i, _)| *i != first) {
                    self.other_place(other.clone());
                }
                if let Some(found) = found.get(first) {
                    return found.clone();
                }
            }
        }
        Resolved::Path(root_file.to_string())
    }

    /// `pub use ::redis::X;` với `redis` không khai trong `Cargo.toml`.
    fn bare_crate<'a>(&self, file: &str, spec: &'a str) -> &'a str {
        match spec.strip_prefix("::") {
            Some(rest) if !self.names_crate(file, rest.split("::").next().unwrap_or(rest)) => rest,
            _ => spec,
        }
    }

    /// Nơi khai `parts`, đường dẫn tính từ gốc crate, khi đoạn đầu không phải một
    /// module có file hay một tên mà file gốc nhập bằng `use`: nó tới từ một glob của
    /// file gốc, hay là một `mod` viết lồng ở đó. Nhiều đích khi mỗi nhánh `cfg` một
    /// nơi; rỗng khi không tìm ra.
    fn root_inside(&self, root_file: &str, parts: &[&str], depth: usize) -> Rc<Vec<(Resolved, Terms)>> {
        let key = (root_file.to_string(), parts.join("::"));
        // Kết quả ở tầng sâu hơn có thể thiếu.
        let whole = depth == 0 && self.others.borrow().is_none() && !self.in_arm.get();
        if whole && let Some(found) = self.root_items.borrow().get(&key) {
            return Rc::clone(found);
        }
        let mut out: Vec<(Resolved, Terms)> = Vec::new();
        // `(file, module, số đoạn đã đi, thấy cả tên riêng tư, điều kiện)`.
        let mut todo = VecDeque::from([(root_file.to_string(), "self".to_string(), 0, true, Terms::default())]);
        let mut seen = HashSet::new();
        while let Some((file, inner, at, private, terms)) = todo.pop_front() {
            if !seen.insert((file.clone(), inner.clone(), at, terms.clone())) {
                continue;
            }
            if seen.len() > MAX_GLOB_STEPS || !self.step() {
                break;
            }
            let names = self.module_names_of(&file);
            let Some(module) = names.modules.get(&inner) else { continue };
            let mut add = |found: Resolved, terms: &Terms| {
                if !matches!(found, Resolved::Path(_) | Resolved::Package(_)) {
                    return;
                }
                match out.iter_mut().find(|(known, _)| *known == found) {
                    Some((_, known)) => *known = crate::scan::shared_terms(known, terms),
                    None => out.push((found, terms.clone())),
                }
            };
            let Some(first) = parts.get(at) else {
                add(Resolved::Path(file), &terms);
                continue;
            };
            let rest = parts[at + 1..].join("::");
            if let Some(name) = module.names.get(*first).filter(|n| n.public || private) {
                let paths = if name.arms.is_empty() { name.path.as_slice() } else { &name.arms };
                if paths.is_empty() {
                    add(Resolved::Path(file.clone()), &terms);
                }
                let mut arms = name.arm_terms.iter();
                for path in paths {
                    let terms = arms.next().map_or_else(|| terms.clone(), |arm| crate::scan::both_terms(&terms, arm));
                    let path = in_module(&names, &inner, path);
                    if names.modules.contains_key(&path) {
                        todo.push_back((file.clone(), path, at + 1, true, terms));
                    } else {
                        add(self.rust_at(&file, &join_path(self.bare_crate(&file, &path), &rest), depth + 1), &terms);
                    }
                }
            } else if module.items.get(*first).is_some_and(|public| *public || private) {
                add(Resolved::Path(file), &terms);
            } else {
                for glob in module.globs.iter().filter(|g| g.public || private).take(MAX_GLOB_STEPS) {
                    if let Some((file, inner)) = self.glob_place(&file, &glob.path) {
                        let terms = crate::scan::both_terms(&terms, &glob.terms);
                        for other in self.alternatives(&file) {
                            todo.push_back((other, inner.clone(), at, false, terms.clone()));
                        }
                        todo.push_back((file, inner, at, false, terms));
                    }
                }
            }
        }
        let out = Rc::new(out);
        if whole {
            self.root_items.borrow_mut().insert(key, Rc::clone(&out));
        }
        out
    }

    /// Các file khác mà cùng một `mod` đặt bằng `#[path]`: `sys/windows.rs` khi `file` là
    /// `sys/unix.rs`.
    fn alternatives(&self, file: &str) -> Vec<String> {
        let Some(mount) = self.mounted(file).filter(|m| m.by_path) else { return Vec::new() };
        let known = self.alternatives.borrow().get(&mount.file).cloned();
        let all = known.unwrap_or_else(|| {
            let mut all = Alternatives::new();
            for (name, placement) in self.placements_of(&mount.file).iter().filter(|(_, p)| p.files.len() > 1) {
                let Some((inner, _)) = name.rsplit_once("::") else { continue };
                for (file, _) in &placement.files {
                    let others = placement.files.iter().map(|(f, _)| f).filter(|f| *f != file && self.exists(f));
                    all.entry((inner.to_string(), file.clone())).or_default().extend(others.cloned());
                }
            }
            for others in all.values_mut() {
                others.sort_unstable();
                others.dedup();
            }
            let all = Rc::new(all);
            self.alternatives.borrow_mut().insert(mount.file.clone(), Rc::clone(&all));
            all
        });
        all.get(&(mount.inner, file.to_string())).cloned().unwrap_or_default()
    }

    /// File và module mà `glob` viết trong `file` trỏ tới, sau mọi tên trung gian.
    fn glob_place(&self, file: &str, glob: &str) -> Option<(String, String)> {
        const MAX_ALIASES: usize = 32;

        let (mut file, mut glob) = (file.to_string(), glob.to_string());
        for _ in 0..MAX_ALIASES {
            match self.glob_target(&file, &glob) {
                GlobTarget::Module(file, inner) => return Some((file, inner)),
                GlobTarget::Alias(next, path) => (file, glob) = (next, path),
                GlobTarget::Unknown => return None,
            }
        }
        None
    }

    /// Như [`Self::root_item`], cho một item khai ở nhiều nhánh `cfg` của file gốc:
    /// `#[cfg(unix)] pub use sys::Conn; #[cfg(windows)] pub use win::Conn;`.
    fn root_arms(&self, importer: &str, spec: &str, out: &mut Vec<String>) {
        let parts: Vec<&str> = spec.split("::").collect();
        let up = parts.iter().take_while(|p| matches!(**p, "crate" | "self" | "super")).count();
        let Some(name) = parts.get(up).filter(|_| up > 0) else { return };
        // `super` của file mà một binary đặt bằng `#[path]` là gốc của binary đó.
        let Some(root) = self.rust(importer, &parts[..up].join("::")).path().filter(|f| self.is_root(f)) else { return };
        let names = self.module_names_of(&root);
        let Some(found) = names.modules.get("self").and_then(|m| m.names.get(*name)) else { return };
        if found.arms.is_empty() {
            return;
        }
        let rest = parts[up + 1..].join("::");
        let here = self.known_terms(importer);
        let arms = found.arms.iter().zip(&found.arm_terms).filter(|(_, t)| !crate::scan::exclusive(t, &here));
        out.extend(arms.filter_map(|(arm, _)| self.rust_seen(importer, &root, &join_path(arm, &rest), 1).path()));
    }

    fn bindings_of(&self, file: &str) -> Bindings {
        if let Some(found) = self.root_bindings.borrow().get(file) {
            return Rc::clone(found);
        }
        let text = crate::read_config(&self.root.join(file)).unwrap_or_default();
        let found = Rc::new(crate::scan::rust_bindings(crate::strip_bom(&text)));
        self.root_bindings.borrow_mut().insert(file.to_string(), Rc::clone(&found));
        found
    }

    /// Thư mục chứa module con của file này: `src/order.rs` và
    /// `src/order/mod.rs` đều là `src/order`. File gốc crate thì khác — module
    /// con của `src/lib.rs` nằm ở `src/`, không phải `src/lib/`.
    fn module_dir(&self, importer: &str) -> String {
        match self.crate_root(importer) {
            Some(CrateRoot { file: Some(f), dir }) if f == importer => dir,
            _ if self.mounted(importer).is_some_and(|m| m.by_path) => dir_of(importer).to_string(),
            _ => module_dir(importer),
        }
    }

    /// Crate chứa `importer`.
    ///
    /// Mỗi file gốc — thư viện, từng binary, từng test tích hợp, từng ví dụ —
    /// là một crate riêng, và `crate::` trong đó trỏ về gốc của chính nó. Một
    /// file không phải gốc thuộc về gốc có thư mục là tiền tố dài nhất của nó.
    /// `lib.rs` và `main.rs` cùng nằm trong `src/` thì module thuộc thư viện.
    /// Nhiều gốc chung một thư mục mà không cái nào là thư viện — `tests/` có
    /// mười file test và một `tests/common/` dùng chung — thì không đoán.
    fn crate_root(&self, importer: &str) -> Option<CrateRoot> {
        if importer == OUTSIDE {
            return None;
        }
        if let Some(found) = self.crate_of.borrow().get(importer) {
            return found.clone();
        }
        let found = self.find_crate_root(importer);
        self.crate_of.borrow_mut().insert(importer.to_string(), found.clone());
        found
    }

    fn find_crate_root(&self, importer: &str) -> Option<CrateRoot> {
        let pkg = self.package_dir(importer);
        let at = |rel: &str| if pkg.is_empty() { rel.to_string() } else { format!("{pkg}/{rel}") };

        // `build.rs` là một crate, nhưng không sở hữu thư mục nào.
        if importer == at("build.rs") {
            return Some(CrateRoot { file: Some(importer.to_string()), dir: pkg });
        }
        let roots = self.package_roots(&pkg);
        if let Some(r) = roots.iter().find(|r| r.file == importer) {
            return Some(CrateRoot { file: Some(r.file.clone()), dir: r.dir.clone() });
        }
        let inside = |dir: &str| dir.is_empty() || importer.starts_with(&format!("{dir}/"));
        if let Some(longest) = roots.iter().filter(|r| inside(&r.dir)).map(|r| r.dir.len()).max() {
            let same: Vec<&RootFile> =
                roots.iter().filter(|r| inside(&r.dir) && r.dir.len() == longest).collect();
            let pick = match same.as_slice() {
                [one] => Some(*one),
                many => many.iter().find(|r| r.lib).copied(),
            };
            return pick.map(|r| CrateRoot { file: Some(r.file.clone()), dir: r.dir.clone() });
        }
        // Không có gốc nào ở chỗ quen thuộc: vẫn tìm module trong `src/`.
        let src = at("src");
        inside(&src).then_some(CrateRoot { file: None, dir: src })
    }

    /// `name` có phải crate mà gói chứa `importer` dùng được không: thư viện
    /// chuẩn, chính gói đó, hay một dependency khai trong `Cargo.toml` của nó.
    fn names_crate(&self, importer: &str, name: &str) -> bool {
        if matches!(name, "std" | "core" | "alloc" | "proc_macro" | "test") {
            return true;
        }
        let src = self.crate_src(importer);
        if let Some(found) = self.rust_deps.borrow().get(&src) {
            return found.contains(name);
        }
        let mut names = cargo_crates(&self.root.join(dir_of(&src)).join("Cargo.toml"));
        // Crate anh em đặt `[lib] name` khác tên gói: mã gọi bằng tên thư viện.
        names.extend(self.rust_crates.iter().filter(|c| names.contains(&c.package)).map(|c| c.name.clone()).collect::<Vec<_>>());
        let yes = names.contains(name);
        self.rust_deps.borrow_mut().insert(src, names);
        yes
    }

    /// Crate trong repo mà mã ở `importer` gọi là `name`, kể cả khi `Cargo.toml`
    /// đặt tên khác: `kit = { package = "other-kit", path = "../kit" }`.
    fn sibling(&self, importer: &str, name: &str) -> Option<&RustCrate> {
        self.rust_crates.iter().find(|c| c.name == name).or_else(|| {
            // Không có `path` thì là bản trên crates.io, dù trùng tên gói.
            let local = self.renamed_packages(importer, name).into_iter().find(|r| r.local)?;
            self.rust_crates.iter().find(|c| c.package == local.package)
        })
    }

    /// Tên gói của dependency mà mã gọi là `name`, khi `Cargo.toml` đặt tên khác:
    /// `crossterm_0_29 = { package = "crossterm" }`.
    pub fn rust_packages(&self, importer: &str, name: &str) -> Vec<String> {
        self.renamed_packages(importer, name).into_iter().map(|r| r.package).collect()
    }

    fn renamed_packages(&self, importer: &str, name: &str) -> Vec<Renamed> {
        let src = self.crate_src(importer);
        if let Some(found) = self.rust_packages.borrow().get(&src) {
            return found.get(name).cloned().unwrap_or_default();
        }
        let mut dir = dir_of(&src).to_string();
        let Renames { mut packages, inherited, .. } = cargo_renames(&self.root.join(&dir).join("Cargo.toml"));
        // `crossterm_0_29.workspace = true`: khai ở `Cargo.toml` của workspace.
        while !inherited.is_empty() {
            let Renames { workspace, .. } = cargo_renames(&self.root.join(&dir).join("Cargo.toml"));
            if let Some(shared) = workspace {
                packages.extend(shared.into_iter().filter(|(key, _)| inherited.contains(key)));
                break;
            }
            if dir.is_empty() {
                break;
            }
            dir = dir_of(&dir).to_string();
        }
        let found = packages.get(name).cloned().unwrap_or_default();
        self.rust_packages.borrow_mut().insert(src, Rc::new(packages));
        found
    }

    /// `Cargo.toml` khai một gói mang tên gần giống `name`: thư viện của `md-5`
    /// tên `md5`, của `rust-crypto` tên `crypto`. Tên thư viện chỉ có trong mã
    /// nguồn của gói đó nên đây là đoán, chỉ dùng khi `name` cũng có thể tới từ
    /// một glob không đọc được.
    fn near_crate(&self, importer: &str, name: &str) -> bool {
        let flat = |s: &str| s.replace('_', "");
        self.names_crate(importer, name) || {
            let wanted = flat(name);
            self.rust_deps.borrow().get(&self.crate_src(importer)).is_some_and(|deps| {
                deps.iter().any(|dep| {
                    flat(dep) == wanted
                        || ["rust_", "rs_"].iter().filter_map(|p| dep.strip_prefix(p)).any(|d| flat(d) == wanted)
                        || ["_rust", "_rs"].iter().filter_map(|p| dep.strip_suffix(p)).any(|d| flat(d) == wanted)
                })
            })
        }
    }

    /// Gói chứa `importer` dùng edition 2015: khai vậy, hay không khai gì.
    fn edition_2015(&self, importer: &str) -> bool {
        let src = self.crate_src(importer);
        *self.edition_2015.borrow_mut().entry(src).or_insert_with_key(|src| {
            let manifest = self.root.join(dir_of(src)).join("Cargo.toml");
            table_name(&manifest, "[package]").is_some()
                && table_value(&manifest, "[package]", "edition").is_none_or(|e| e == "2015")
                && table_value(&manifest, "[package]", "edition.workspace").is_none()
        })
    }

    /// Mọi file gốc crate của gói ở `pkg`, đã lọc còn những file có thật.
    fn package_roots(&self, pkg: &str) -> Rc<Vec<RootFile>> {
        if let Some(found) = self.rust_roots.borrow().get(pkg) {
            return Rc::clone(found);
        }
        let at = |rel: &str| if pkg.is_empty() { rel.to_string() } else { format!("{pkg}/{rel}") };
        let mut candidates: Vec<(String, bool)> = Vec::new();
        // Đường dẫn khai trong `Cargo.toml` trước — ripgrep đặt binary chính ở
        // `crates/core/main.rs`, và gói đó không có `src/` nào.
        for (kind, path) in cargo_targets(&self.root.join(at("Cargo.toml"))) {
            if let Some(file) = normalize(&at(&path)) {
                candidates.push((file, kind == "lib"));
            }
        }
        candidates.push((at("src/lib.rs"), true));
        candidates.push((at("src/main.rs"), false));
        for dir in ["src/bin", "tests", "examples", "benches"] {
            let Ok(entries) = std::fs::read_dir(self.root.join(at(dir))) else { continue };
            let mut names: Vec<(String, bool)> = entries
                .flatten()
                .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().is_dir())))
                .collect();
            // Thứ tự của `read_dir` phụ thuộc hệ thống file.
            names.sort();
            for (name, is_dir) in names {
                if is_dir {
                    candidates.push((at(&format!("{dir}/{name}/main.rs")), false));
                } else if name.ends_with(".rs") {
                    candidates.push((at(&format!("{dir}/{name}")), false));
                }
            }
        }

        let mut roots: Vec<RootFile> = Vec::new();
        for (file, lib) in candidates {
            if roots.iter().any(|r| r.file == file) || !self.exists(&file) {
                continue;
            }
            roots.push(RootFile { dir: dir_of(&file).to_string(), file, lib });
        }
        let roots = Rc::new(roots);
        self.rust_roots.borrow_mut().insert(pkg.to_string(), Rc::clone(&roots));
        roots
    }

    /// Thư mục `src` của crate chứa file này. Đi ngược lên tìm `Cargo.toml` để
    /// workspace nhiều crate cũng đúng.
    /// Thư mục có `Cargo.toml` gần `file` nhất.
    fn package_dir(&self, file: &str) -> String {
        let src = self.crate_src(file);
        src.strip_suffix("src").unwrap_or(&src).trim_end_matches('/').to_string()
    }

    fn crate_src(&self, importer: &str) -> String {
        let mut dir: Vec<&str> = dir_of(importer).split('/').filter(|s| !s.is_empty()).collect();
        loop {
            let here = dir.join("/");
            let manifest =
                if here.is_empty() { "Cargo.toml".to_string() } else { format!("{here}/Cargo.toml") };
            if self.exists(&manifest) {
                return if here.is_empty() { "src".into() } else { format!("{here}/src") };
            }
            if dir.pop().is_none() {
                return "src".into();
            }
        }
    }

    // ---- Go ----

    fn go(&self, spec: &str) -> Resolved {
        // Dài nhất trước, nên `x/api/v3` thắng `x` khi cả hai cùng khớp.
        for (module, dir) in self.go_modules.get_or_init(|| find_go_modules(&self.root)) {
            let rest = if spec == module {
                ""
            } else if let Some(rest) = spec.strip_prefix(&format!("{module}/")) {
                rest
            } else {
                continue;
            };
            let target = match (dir.is_empty(), rest.is_empty()) {
                (true, _) => rest.to_string(),
                (false, true) => dir.clone(),
                (false, false) => format!("{dir}/{rest}"),
            };
            // Import của Go trỏ tới cả package, nên đích là một thư mục.
            return if target.is_empty() || self.dir_exists(&target) {
                Resolved::Path(target)
            } else {
                Resolved::Missing
            };
        }
        Resolved::Package(spec.to_string())
    }
}

// ---- Java ----

impl Resolver {
    /// `a.b.C` (và `a.b.C.Inner`, `a.b.C.m` của import tĩnh) là file
    /// `a/b/C.java` khai `package a.b;`, dưới một gốc nguồn bất kỳ:
    /// `src/main/java` của Maven, Gradle, `src` của Bazel hay Ant. Không đoán
    /// gốc nguồn theo quy ước: đường dẫn phải kết thúc bằng `a/b/C.java`, và
    /// câu `package` trong file phải đúng `a.b` — `x/a/b/C.java` khai
    /// `package x.a.b;` không phải `a.b.C`. `a.b.*` là thư mục của package.
    ///
    /// Không có trong repo thì là gói ngoài (JDK, Maven). Có ở nhiều module
    /// thì `Missing`: classpath mới quyết lớp nào thắng, archctl không đoán.
    fn java(&self, importer: &str, spec: &str) -> Resolved {
        let body = spec.strip_suffix(".*").unwrap_or(spec);
        if self.java.get_or_init(|| JavaIndex::read(&self.root)).overflow {
            return Resolved::Missing;
        }
        match self.java_pick(importer, spec) {
            None => Resolved::Package(body.to_string()),
            Some(Pick::Internal) => Resolved::Internal,
            Some(Pick::One(path)) => Resolved::Path(path),
            Some(Pick::Many(_)) => Resolved::Missing,
            Some(Pick::None) => Resolved::Package(body.to_string()),
        }
    }

    fn java_pick(&self, importer: &str, spec: &str) -> Option<Pick> {
        let (body, wild) = match spec.strip_suffix(".*") {
            Some(body) => (body, true),
            None => (spec, false),
        };
        let segs: Vec<&str> = body.split('.').collect();
        if segs.iter().any(|s| s.is_empty()) {
            return None;
        }
        // Package là các đoạn đầu viết thường, như quy ước đặt tên của Java.
        let lower = segs.iter().take_while(|s| s.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')).count();
        let (package, class) = if lower < segs.len() {
            (&segs[..lower], Some(segs[lower]))
        } else if wild {
            (&segs[..], None)
        } else {
            // `import a.b.c;`: lớp tên viết thường.
            (&segs[..segs.len() - 1], segs.last().copied())
        };
        // Không import được lớp của package mặc định.
        if package.is_empty() {
            return None;
        }
        let dotted = package.join(".");
        let dir = package.join("/");
        let index = self.java.get_or_init(|| JavaIndex::read(&self.root));
        let found = match class {
            Some(class) => {
                let tail = format!("{dir}/{class}.java");
                let matched: Vec<(String, String)> = index
                    .by_name
                    .get(&format!("{class}.java"))
                    .into_iter()
                    .flatten()
                    .filter_map(|f| Some((f.clone(), source_root(f, &tail)?)))
                    .collect();
                let packages: Vec<Option<String>> = matched.iter().map(|(f, _)| self.java_package(f)).collect();
                // Đường dẫn khớp mà không đọc được câu `package`: không biết có
                // phải lớp này không, nên không coi là gói ngoài.
                let unknown = packages.iter().any(Option::is_none);
                let candidates: Vec<(String, String)> = matched
                    .into_iter()
                    .zip(packages)
                    .filter(|(_, p)| p.as_deref() == Some(dotted.as_str()))
                    .map(|(c, _)| c)
                    .collect();
                match pick_java(importer, candidates) {
                    Pick::None if unknown => Pick::Many(Vec::new()),
                    pick => pick,
                }
            }
            None => {
                let last = package[package.len() - 1];
                let candidates: Vec<(String, String)> = index
                    .by_dir
                    .get(last)
                    .into_iter()
                    .flatten()
                    .filter_map(|(d, sample)| Some((d.clone(), sample, source_root_dir(d, &dir)?)))
                    .filter(|(_, sample, _)| self.java_package(sample).as_deref() == Some(dotted.as_str()))
                    .map(|(_, sample, root)| (sample.clone(), root))
                    .collect();
                // Đích là một file của package (không phải thư mục), để luật
                // `at core/**/*.java` cũng khớp. Package có ở nhiều module thì
                // import này không tự thành cạnh: tên trần dùng qua nó là tham
                // chiếu, phân giải từng lớp (TM-71).
                match pick_java(importer, candidates) {
                    Pick::Many(_) => Pick::Internal,
                    pick => pick,
                }
            }
        };
        Some(found)
    }

    /// Các file mà `spec` có thể trỏ tới khi [`Resolver::java`] ra `Missing`
    /// vì có ở nhiều chỗ: nơi gọi xem chúng có cùng một component không
    /// (biến thể `src/debug`, `src/release` của Android).
    pub fn java_candidates(&self, importer: &str, spec: &str) -> Vec<String> {
        match self.java_pick(importer, spec) {
            Some(Pick::Many(c)) => c,
            _ => Vec::new(),
        }
    }

    /// Ứng viên đầu tiên của một tham chiếu Java ra file trong repo; tên đầy
    /// đủ (`a.b.Lớp`) ra gói ngoài thì cũng trả, để so với `external`.
    pub fn java_ref(&self, importer: &str, r: &crate::scan::Ref) -> Option<String> {
        // `Missing` (có ở nhiều module) cũng trả: nơi gọi báo nó như với
        // import, không bỏ im lặng; trừ khi chỉ mục chạm trần (mọi tên đều thế).
        if self.java.get_or_init(|| JavaIndex::read(&self.root)).overflow {
            return None;
        }
        for spec in &r.specs {
            match self.java(importer, spec) {
                Resolved::Path(_) | Resolved::Missing => return Some(spec.clone()),
                Resolved::Package(_) if r.qualified => return Some(spec.clone()),
                _ => {}
            }
        }
        None
    }

    /// Câu `package` của một file Java. Đọc một lần.
    fn java_package(&self, file: &str) -> Option<String> {
        if let Some(known) = self.java_packages.borrow().get(file) {
            return known.clone();
        }
        // Thường câu `package` ở đầu; license dài thì đọc tiếp tới trần cỡ file.
        let read = |max: u64| read_prefix(&self.root.join(file), max).and_then(|src| crate::scan::java_package(&Lang::Java.tokens(&crate::scan::source_view(file, &src))));
        let found = read(1 << 16).or_else(|| {
            let big = std::fs::metadata(self.root.join(file)).is_ok_and(|m| m.len() > 1 << 16);
            if big { read(crate::base::MAX_FILE_BYTES) } else { None }
        });
        self.java_packages.borrow_mut().insert(file.to_string(), found.clone());
        found
    }
}

enum Pick {
    One(String),
    /// Nhiều ứng viên còn lại sau khi lọc.
    Many(Vec<String>),
    /// `import p.*` của package có ở nhiều module: không tự thành cạnh.
    Internal,
    None,
}

/// Chọn một trong các file (hay thư mục) cùng tên đầy đủ, kèm gốc nguồn của
/// từng cái. Gốc test (`src/test/java`) thường không nằm trên classpath của
/// module khác, nên có bản ngoài test thì bỏ bản test của module khác; chỉ có
/// bản test (tiện ích test dùng chung, như `core/test/…/Asserts.java` của
/// guice) thì vẫn là nó. Còn nhiều hơn một thì ưu tiên gốc chứa file gọi; vẫn
/// nhiều thì không đoán.
fn pick_java(importer: &str, mut candidates: Vec<(String, String)>) -> Pick {
    let inside = |root: &str| root.is_empty() || importer.starts_with(&format!("{root}/"));
    let is_test = |root: &str| root.split('/').any(|p| p == "test" || p == "tests");
    if candidates.iter().any(|(_, root)| !is_test(root) || inside(root)) {
        candidates.retain(|(_, root)| !is_test(root) || inside(root));
    }
    candidates.sort();
    candidates.dedup();
    if candidates.len() > 1 {
        let own: Vec<_> = candidates.iter().filter(|(_, root)| inside(root)).cloned().collect();
        if own.len() == 1 {
            candidates = own;
        }
    }
    match candidates.len() {
        0 => Pick::None,
        1 => Pick::One(candidates.remove(0).0),
        _ => Pick::Many(candidates.into_iter().map(|(f, _)| f).collect()),
    }
}

/// Gốc nguồn của `file` nếu nó kết thúc đúng bằng `tail` (theo đoạn đường dẫn).
fn source_root(file: &str, tail: &str) -> Option<String> {
    if file == tail {
        return Some(String::new());
    }
    file.strip_suffix(tail)?.strip_suffix('/').map(str::to_string)
}

fn source_root_dir(dir: &str, tail: &str) -> Option<String> {
    source_root(dir, tail)
}

/// File `.java` của repo: theo tên file, và thư mục chứa file Java theo tên
/// thư mục (kèm một file mẫu để đọc câu `package`). Chạm trần thì rỗng và
/// `overflow`: dừng giữa chừng thì kết quả tuỳ thứ tự `read_dir`.
#[derive(Default)]
struct JavaIndex {
    by_name: HashMap<String, Vec<String>>,
    by_dir: HashMap<String, Vec<(String, String)>>,
    /// Chạm trần: không biết lớp nào có trong repo, nên mọi import là chưa
    /// phân giải được, không phải gói ngoài (TM-72).
    overflow: bool,
}

impl JavaIndex {
    /// Cùng danh sách file mà `check` quét (bỏ `target/`, `build/` khi
    /// `.gitignore` bỏ, mẫu của `.archignore`…): bản sao do build sinh ra
    /// không được biến một import thật thành "có ở nhiều module".
    fn read(root: &Path) -> Self {
        const MAX_FILES: usize = 200_000;
        let mut index = JavaIndex::default();
        let files = crate::scan::walk::source_files(root, &crate::read_ignores(root));
        let mut seen = 0;
        let mut samples: HashMap<String, String> = HashMap::new();
        for rel in files.into_iter().filter(|f| f.ends_with(".java")) {
            seen += 1;
            if seen > MAX_FILES {
                return JavaIndex { overflow: true, ..JavaIndex::default() };
            }
            let (dir, name) = match rel.rsplit_once('/') {
                Some((d, n)) => (d.to_string(), n.to_string()),
                None => (String::new(), rel.clone()),
            };
            let sample = samples.entry(dir).or_insert_with(|| rel.clone());
            if rel < *sample {
                *sample = rel.clone();
            }
            index.by_name.entry(name).or_default().push(rel);
        }
        let mut dirs: Vec<(String, String)> = samples.into_iter().collect();
        dirs.sort();
        for (dir, sample) in dirs {
            let last = dir.rsplit('/').next().unwrap_or("").to_string();
            index.by_dir.entry(last).or_default().push((dir, sample));
        }
        index
    }
}

/// Một crate trong repo. Tên viết như trong mã, tức với gạch dưới.
struct RustCrate {
    /// Tên thư viện: `[lib] name`, không có thì là tên gói.
    name: String,
    package: String,
    src: String,
}

/// Quét `Cargo.toml` để biết workspace có những crate nào. Chỉ cần tên gói,
/// nên đọc bằng cách dò dòng thay vì kéo thêm một thư viện TOML.
fn find_rust_crates(root: &Path) -> Vec<RustCrate> {
    let mut out = Vec::new();
    collect_manifests(root, "", 0, &mut out);
    out
}

fn collect_manifests(root: &Path, prefix: &str, depth: usize, out: &mut Vec<RustCrate>) {
    const MAX_DEPTH: usize = 4;
    const SKIP: &[&str] = &["target", "node_modules", ".git", ".arch", "vendor"];

    if depth > MAX_DEPTH {
        return;
    }
    let dir = if prefix.is_empty() { root.to_path_buf() } else { root.join(prefix) };
    let manifest = dir.join("Cargo.toml");
    if let Some(package) = table_name(&manifest, "[package]") {
        let src = if prefix.is_empty() { "src".to_string() } else { format!("{prefix}/src") };
        if root.join(&src).is_dir() {
            // `use` viết tên crate với gạch dưới, Cargo.toml viết gạch nối.
            let name = table_name(&manifest, "[lib]").unwrap_or_else(|| package.clone());
            out.push(RustCrate { name: name.replace('-', "_"), package: package.replace('-', "_"), src });
        }
    }
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        if SKIP.contains(&name.as_str()) || name.starts_with('.') {
            continue;
        }
        // `file_type` không theo symlink: `x -> /` không được kéo việc đọc ra ngoài repo.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let next = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            collect_manifests(root, &next, depth + 1, out);
        }
    }
}

/// `(loại, đường dẫn)` của mỗi target khai đường dẫn riêng trong `Cargo.toml`:
/// `[lib]`, `[[bin]]`, `[[test]]`, `[[example]]`, `[[bench]]`.
fn cargo_targets(manifest: &Path) -> Vec<(&'static str, String)> {
    let Some(text) = crate::read_config(manifest) else { return Vec::new() };
    let mut kind = None;
    let mut out = Vec::new();
    for line in crate::strip_bom(&text).lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            kind = match line {
                "[lib]" => Some("lib"),
                "[[bin]]" => Some("bin"),
                "[[test]]" => Some("test"),
                "[[example]]" => Some("example"),
                "[[bench]]" => Some("bench"),
                _ => None,
            };
            continue;
        }
        if let Some(kind) = kind
            && let Some(value) = line.strip_prefix("path")
            && let Some(value) = value.trim_start().strip_prefix('=')
        {
            let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
            if !value.is_empty() {
                out.push((kind, value.to_string()));
            }
        }
    }
    out
}

/// Tên crate, viết như trong mã, mà gói này dùng được: chính nó và mọi mục
/// trong các bảng `dependencies` (kể cả `dev-`, `build-`, `target.'…'.`), viết
/// `a = "1"`, `a.workspace = true` hay `[dependencies.a]`.
fn cargo_crates(manifest: &Path) -> HashSet<String> {
    let mut out: HashSet<String> = table_name(manifest, "[package]").into_iter().collect();
    let text = crate::read_config(manifest).unwrap_or_default();
    let mut in_deps = false;
    for line in crate::strip_bom(&text).lines() {
        let line = line.trim();
        if let Some(table) = line.strip_prefix('[') {
            // `[ dependencies . redis ]` cũng hợp lệ.
            let table: String = table.split(']').next().unwrap_or_default().split_whitespace().collect();
            in_deps = table.ends_with("dependencies");
            if let Some((head, name)) = table.rsplit_once('.')
                && head.ends_with("dependencies")
            {
                out.insert(name.trim_matches(['"', '\'']).to_string());
            }
        } else if in_deps && let Some((key, _)) = line.split_once('=') {
            let key = key.split('.').next().unwrap_or_default().trim();
            out.insert(key.trim_matches(['"', '\'']).to_string());
        }
    }
    out.into_iter().map(|n| n.replace('-', "_")).collect()
}

/// Một dependency đổi tên.
#[derive(Debug, Clone, PartialEq)]
struct Renamed {
    /// Tên gói, viết như trong mã.
    package: String,
    /// Có `path`.
    local: bool,
}

type Packages = HashMap<String, Vec<Renamed>>;

#[derive(Default)]
struct Renames {
    /// Tên trong mã → các gói: mỗi `[target.'…'.dependencies]` khai được một gói.
    packages: Packages,
    /// Tên khai bằng `workspace = true`.
    inherited: HashSet<String>,
    /// Như `packages`, của `[workspace.dependencies]`; `None` khi không có bảng đó.
    workspace: Option<Packages>,
}

/// Các dependency mà `Cargo.toml` gọi bằng tên khác tên gói.
fn cargo_renames(manifest: &Path) -> Renames {
    let text = crate::read_config(manifest).unwrap_or_default();
    let mut out = Renames::default();
    let code = |s: &str| s.trim().trim_matches(['"', '\'']).replace('-', "_");
    // `(bảng của workspace, tên)`; tên là `None` khi mỗi dòng là một dependency.
    let mut table: Option<(bool, Option<String>)> = None;
    // `(của workspace, tên)` → các trường đã đọc trong bảng đang mở.
    let mut open: Vec<(bool, String, Option<String>, bool)> = Vec::new();
    let flush = |open: &mut Vec<(bool, String, Option<String>, bool)>, out: &mut Renames| {
        for (shared, name, package, local) in open.drain(..) {
            let Some(package) = package else { continue };
            let to = if shared { out.workspace.get_or_insert_default() } else { &mut out.packages };
            to.entry(name).or_default().push(Renamed { package, local });
        }
    };
    for line in toml_lines(crate::strip_bom(&text)) {
        let line = line.trim();
        if let Some(head) = line.strip_prefix('[') {
            flush(&mut open, &mut out);
            let head: String = head.split(']').next().unwrap_or_default().split_whitespace().collect();
            let shared = head.starts_with("workspace.");
            table = if head.ends_with("dependencies") {
                Some((shared, None))
            } else {
                head.rsplit_once('.').filter(|(h, _)| h.ends_with("dependencies")).map(|(_, name)| (shared, Some(code(name))))
            };
            if shared && table.is_some() {
                out.workspace.get_or_insert_default();
            }
            continue;
        }
        let (Some((shared, dependency)), Some((key, value))) = (&table, line.split_once('=')) else { continue };
        let (name, fields) = match dependency {
            Some(name) => (name.clone(), format!("{key}={value}")),
            // `a.package = "b"`, `a = { package = "b" }`.
            None => match key.split_once('.') {
                Some((name, field)) => (code(name), format!("{field}={value}")),
                None => (code(key), value.to_string()),
            },
        };
        // Các khoá của một dependency (`a.version`, `a.package`) viết liền nhau.
        if open.last().is_none_or(|(_, last, ..)| *last != name) {
            open.push((*shared, name.clone(), None, false));
        }
        let Some((_, _, package, local)) = open.last_mut() else { continue };
        for field in fields.split(['{', ',', '}']) {
            let Some((key, value)) = field.split_once('=') else { continue };
            match key.trim().trim_matches(['"', '\'']) {
                "package" => *package = Some(code(value)),
                "path" => *local = true,
                "workspace" if value.trim() == "true" => drop(out.inherited.insert(name.clone())),
                _ => {}
            }
        }
    }
    flush(&mut open, &mut out);
    out
}

/// Từng mục của một file TOML: bỏ chú thích, gộp mảng và bảng viết nhiều dòng.
fn toml_lines(text: &str) -> Vec<String> {
    /// Một mục dài hơn thế này là ngoặc không đóng.
    const MAX_LINES: usize = 1_000;
    /// Tên gói trên crates.io dài tối đa 64.
    const MAX_VALUE: usize = 80;

    let mut out = Vec::new();
    let mut entry = String::new();
    let (mut level, mut lines) = (0usize, 0);
    // Đang trong chuỗi `"""…"""` hay '''…'''. Chữ trong đó bị bỏ, trừ khi nó ngắn như
    // một giá trị thường: `package = """redis"""`.
    let mut long: Option<&str> = None;
    let mut inside = String::new();
    for line in text.lines() {
        let mut quote = None;
        let mut escaped = false;
        let mut skip = 0;
        for (i, c) in line.char_indices() {
            if i < skip {
                continue;
            }
            if let Some(end) = long {
                if escaped {
                    escaped = false;
                } else if c == '\\' && end == "\"\"\"" {
                    escaped = true;
                    inside.push(c);
                } else if line[i..].starts_with(end) {
                    (long, skip) = (None, i + end.len());
                    // Xuống dòng ngay sau dấu mở không thuộc về chuỗi.
                    let value = inside.strip_prefix('\n').unwrap_or(&inside);
                    if value.len() <= MAX_VALUE && !value.contains(['\n', '"', '\'', '\\']) {
                        entry.extend(['"', '"']);
                        entry.insert_str(entry.len() - 1, value);
                    }
                    continue;
                }
                if inside.len() <= MAX_VALUE + 1 {
                    inside.push(c);
                }
                continue;
            }
            if quote.is_none()
                && let Some(end) = ["\"\"\"", "'''"].into_iter().find(|q| line[i..].starts_with(q))
            {
                (long, skip) = (Some(end), i + end.len());
                inside.clear();
                continue;
            }
            match quote {
                Some(_) if escaped => escaped = false,
                Some('"') if c == '\\' => escaped = true,
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '#' => break,
                    '"' | '\'' => quote = Some(c),
                    '[' | '{' => level += 1,
                    ']' | '}' => level = level.saturating_sub(1),
                    _ => {}
                },
            }
            entry.push(c);
        }
        if long.is_some() && inside.len() <= MAX_VALUE + 1 {
            inside.push('\n');
        }
        // Chuỗi `"""…"""` dài bao nhiêu cũng được.
        lines += usize::from(long.is_none());
        if (level > 0 || long.is_some()) && lines < MAX_LINES {
            entry.push(' ');
            continue;
        }
        out.push(std::mem::take(&mut entry));
        (level, lines, long) = (0, 0, None);
    }
    out.push(entry);
    out
}

/// Khoá `name` của một bảng: `[package]` hay `[lib]`.
fn table_name(manifest: &Path, table: &str) -> Option<String> {
    table_value(manifest, table, "name")
}

fn table_value(manifest: &Path, table: &str, wanted: &str) -> Option<String> {
    let text = crate::read_config(manifest)?;
    let text = crate::strip_bom(&text);
    let mut in_table = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            in_table = line == table;
            continue;
        }
        if in_table
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == wanted
        {
            return Some(value.trim().trim_matches(['"', '\'']).to_string())
                .filter(|v| !v.is_empty());
        }
    }
    None
}

/// Phần giữa mà `*` bắt được. Mẫu không có `*` thì phải khớp đúng y nguyên.
fn capture<'a>(spec: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    if prefix.len() + suffix.len() > spec.len() {
        return None;
    }
    spec.strip_prefix(prefix)?.strip_suffix(suffix)
}

/// File có nằm trong phạm vi của thư mục cấu hình không.
fn within(dir: &str, path: &str) -> bool {
    dir.is_empty() || path.starts_with(&format!("{dir}/"))
}

/// Tên gói trong mọi `package.json` của dự án. Bỏ qua gói ở ngay gốc: tên đó
/// ứng với cả repo nên nó sẽ nuốt mọi import.
fn find_npm_packages(root: &Path) -> Vec<(String, String)> {
    let mut dirs = Vec::new();
    collect_dirs_with(root, "", 0, &["package.json"], &mut dirs);
    let mut out: Vec<(String, String)> = dirs
        .iter()
        .filter(|dir| !dir.is_empty())
        .filter_map(|dir| {
            let path = root.join(dir).join("package.json");
            let text = crate::read_config(&path)?;
            let name = jsonc::parse(&text)?.get("name")?.as_str()?.to_string();
            (!name.is_empty()).then_some((name, dir.clone()))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn find_ts_configs(root: &Path) -> Vec<TsConfig> {
    let mut dirs = Vec::new();
    collect_dirs_with(root, "", 0, &["tsconfig.json"], &mut dirs);
    let mut out: Vec<TsConfig> =
        dirs.iter().filter_map(|dir| read_ts_config(root, dir)).collect();
    // Gần nhất trước: thư mục sâu hơn thắng thư mục nông hơn.
    out.sort_by_key(|c| std::cmp::Reverse(c.dir.len()));
    out
}

fn read_ts_config(root: &Path, dir: &str) -> Option<TsConfig> {
    const MAX_EXTENDS: usize = 4;

    // `extends` tạo chuỗi cấu hình; con thắng cha. Đi từ gốc chuỗi xuống.
    let mut chain: Vec<jsonc::Value> = Vec::new();
    let mut current = dir.to_string();
    for _ in 0..MAX_EXTENDS {
        let path = if current.is_empty() {
            "tsconfig.json".to_string()
        } else {
            format!("{current}/tsconfig.json")
        };
        let Some(value) = crate::read_config(&root.join(&path)).and_then(|s| jsonc::parse(&s))
        else {
            break;
        };
        let parent = value.get("extends").and_then(jsonc::Value::as_str).map(str::to_string);
        chain.push(value);
        match parent.and_then(|p| join(&current, p.trim_end_matches(".json"))) {
            Some(next) => current = next.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string()),
            None => break,
        }
    }

    let mut base = dir.to_string();
    let mut patterns = Vec::new();
    for value in chain.iter().rev() {
        if let Some(url) = value.get_path(&["compilerOptions", "baseUrl"]).and_then(jsonc::Value::as_str)
            && let Some(joined) = join(dir, url)
        {
            base = joined;
        }
        if let Some(fields) =
            value.get_path(&["compilerOptions", "paths"]).and_then(jsonc::Value::as_object)
        {
            patterns.clear();
            for (pattern, targets) in fields {
                let (prefix, suffix) = match pattern.split_once('*') {
                    Some((p, s)) => (p.to_string(), s.to_string()),
                    None => (pattern.clone(), String::new()),
                };
                let targets: Vec<String> = targets
                    .as_array()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect();
                if !targets.is_empty() {
                    patterns.push((prefix, suffix, targets));
                }
            }
        }
    }
    (!patterns.is_empty()).then_some(TsConfig { dir: dir.to_string(), base, patterns })
}

/// Thư mục chứa ít nhất một file có tên trong `names`, quét tới độ sâu giới
/// hạn. Nhiều tên trong một lượt: đường hook `check <file>` trả cho mỗi lượt
/// quét cây, và bốn lượt cho bốn dấu hiệu của Python từng làm nó chậm gấp ba.
fn collect_dirs_with(root: &Path, prefix: &str, depth: usize, names: &[&str], out: &mut Vec<String>) {
    const MAX_DEPTH: usize = 4;
    const SKIP: &[&str] = &["target", "node_modules", ".git", ".arch", "vendor", "dist"];

    if depth > MAX_DEPTH {
        return;
    }
    let dir = if prefix.is_empty() { root.to_path_buf() } else { root.join(prefix) };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let mut marked = false;
    let mut children = Vec::new();
    for entry in entries.flatten() {
        let Ok(child) = entry.file_name().into_string() else { continue };
        // `file_type` không theo symlink và không tốn thêm một lần `stat`.
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_file() && names.contains(&child.as_str()) {
            marked = true;
        } else if kind.is_dir() && !SKIP.contains(&child.as_str()) && !child.starts_with('.') {
            children.push(child);
        }
    }
    if marked {
        out.push(prefix.to_string());
    }
    for child in children {
        let next = if prefix.is_empty() { child } else { format!("{prefix}/{child}") };
        collect_dirs_with(root, &next, depth + 1, names, out);
    }
}

/// Đường dẫn không đuôi mà import tương đối `from .<rest>` trỏ tới, tính từ
/// file gọi. `None` khi số dấu chấm đi lên quá gốc repo.
fn relative_stem(importer: &str, rest: &str) -> Option<String> {
    let extra_dots = rest.len() - rest.trim_start_matches('.').len();
    let module = rest.trim_start_matches('.');
    let mut base: Vec<&str> = dir_of(importer).split('/').filter(|s| !s.is_empty()).collect();
    for _ in 0..extra_dots {
        base.pop()?;
    }
    let mut prefix = base.join("/");
    if !module.is_empty() {
        let tail = module.replace('.', "/");
        prefix = if prefix.is_empty() { tail } else { format!("{prefix}/{tail}") };
    }
    Some(prefix)
}

/// Tên cấp cao nhất → `(package, thư mục gốc)` có tên đó, theo thứ tự
/// package rồi gốc, `src/`, `lib/` của nó.
type PyRoots = HashMap<String, Vec<(String, String)>>;

/// Thư mục mà một chương trình Python trong repo có thể chạy từ đó: gốc repo,
/// và mọi thư mục đánh dấu một package (`pyproject.toml`, `setup.py`,
/// `setup.cfg`) hay một dự án Django (`manage.py`).
///
/// Đọc mỗi thư mục gốc một lần rồi lập bảng theo tên: monorepo có hàng chục
/// gốc, mỗi file hàng chục import, và phần lớn import là thư viện ngoài —
/// hỏi hệ thống file cho từng cặp thì `check` của langchain chậm gấp năm.
fn find_py_projects(root: &Path) -> Vec<String> {
    let mut projects = vec![String::new()];
    let markers = ["pyproject.toml", "setup.py", "setup.cfg", "manage.py"];
    collect_dirs_with(root, "", 0, &markers, &mut projects);
    projects.sort();
    projects.dedup();
    projects
}

fn find_py_roots(root: &Path, projects: &[String]) -> PyRoots {
    let mut out: PyRoots = HashMap::new();
    for project in projects {
        let p = if project.is_empty() { String::new() } else { format!("{project}/") };
        let mut bases = vec![p.clone(), format!("{p}src/"), format!("{p}lib/")];
        let declared = read_bounded(&root.join(format!("{p}pyproject.toml")), 1 << 20)
            .map(|text| pyproject_bases(&text))
            .unwrap_or_default();
        for d in declared {
            let base = format!("{p}{d}/");
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
        for base in bases {
            let Ok(entries) = std::fs::read_dir(root.join(&base)) else { continue };
            let mut names: Vec<String> = entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let stem = PY_MODULE_SUFFIXES
                        .iter()
                        .filter(|s| !s.contains('/'))
                        .find_map(|s| name.strip_suffix(s))
                        .map(str::to_string);
                    stem.or_else(|| e.file_type().ok()?.is_dir().then_some(name))
                })
                .collect();
            names.sort();
            names.dedup();
            for name in names {
                out.entry(name).or_default().push((project.clone(), base.clone()));
            }
        }
    }
    out
}

/// Thư mục chứa gói mà `pyproject.toml` khai, tương đối với project: mã không
/// nằm ở gốc, `src/` hay `lib/` thì cấu hình build nói nó ở đâu.
///
/// - hatch: `[tool.hatch.build.targets.wheel]` `sources = ["backend"]`, hay
///   `packages = ["backend/pkg"]` (thư mục cha của gói);
/// - setuptools: `[tool.setuptools.packages.find]` `where = ["backend"]`, và
///   `package-dir = {"" = "backend"}`;
/// - poetry: `packages = [{ include = "pkg", from = "backend" }]`.
///
/// Đọc theo dòng, đủ cho cách viết thường gặp; không phải bộ đọc TOML. Đường
/// dẫn ra khỏi project hay tuyệt đối thì bỏ.
fn pyproject_bases(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut section = String::new();
    let strings = |s: &str| -> Vec<String> {
        let mut v = Vec::new();
        let mut rest = s;
        while let Some(a) = rest.find(['"', '\'']) {
            let q = rest.as_bytes()[a] as char;
            let Some(b) = rest[a + 1..].find(q) else { break };
            v.push(rest[a + 1..a + 1 + b].to_string());
            rest = &rest[a + 1 + b + 1..];
        }
        v
    };
    for raw in text.lines() {
        let line = raw.split(" #").next().unwrap_or(raw).trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim_matches(['[', ']']).trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        let found: Vec<String> = match (section.as_str(), key) {
            ("tool.hatch.build.targets.wheel" | "tool.hatch.build", "sources") => {
                // `sources = ["backend"]`, hay bảng `{"src/x" = "x"}`: lấy vế trái.
                let items = strings(value);
                if value.trim_start().starts_with('{') { items.into_iter().step_by(2).collect() } else { items }
            }
            ("tool.hatch.build.targets.wheel", "packages") => {
                strings(value).iter().filter_map(|p| p.rsplit_once('/').map(|(d, _)| d.to_string())).collect()
            }
            ("tool.setuptools.packages.find", "where") => strings(value),
            ("tool.setuptools", "package-dir") | ("tool.setuptools.package-dir", "\"\"") => {
                let items = strings(value);
                match key {
                    "package-dir" => items.chunks(2).filter(|c| c[0].is_empty()).filter_map(|c| c.get(1).cloned()).collect(),
                    _ => items,
                }
            }
            ("tool.poetry", "packages") => {
                let mut v = Vec::new();
                let mut rest = value;
                while let Some(at) = rest.find("from") {
                    let tail = &rest[at + 4..];
                    if let Some(s) = tail.trim_start().strip_prefix('=').and_then(|t| strings(t).into_iter().next()) {
                        v.push(s);
                    }
                    rest = tail;
                }
                v
            }
            _ => continue,
        };
        for d in found {
            // Kiểm đường dẫn tuyệt đối trước khi bỏ `/` cuối: `/etc` không
            // được thành `etc`.
            let absolute = d.starts_with('/');
            let d = d.trim_end_matches('/').to_string();
            let safe = !absolute
                && !d.is_empty()
                && !d.contains('\\')
                && d.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..");
            if safe && !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

/// Extension Python mà `setup.py` khai: `CppExtension("pkg._C", ["a.cpp"])`,
/// `CUDAExtension(name="amp_C", sources=[…])`, cả qua biến (`extension =
/// CUDAExtension` rồi `extension("pkg._C", sources)`).
///
/// Đó là cách duy nhất biết `TORCH_EXTENSION_NAME` mang tên gì: khi biên dịch
/// từng file nguồn, `torch.utils.cpp_extension` đặt nó bằng đoạn cuối của tên
/// extension chứa file đó. Tên đặt qua biến (`name=ext_name`) thì không đọc.
#[derive(Debug, Default)]
pub struct Extensions {
    /// Tên đầy đủ → file nguồn (tương đối với gốc repo) khi danh sách nguồn
    /// viết thẳng; `None` khi nó tính lúc chạy (`glob`, biến).
    declared: HashMap<String, Option<Vec<String>>>,
    /// File nguồn → tên đầy đủ của extension liệt kê nó. Chuỗi rỗng là file
    /// có trong hai extension: không biết mang tên nào.
    by_source: HashMap<String, String>,
}

impl Extensions {
    fn read(root: &Path, projects: &[String]) -> Self {
        // `setup.py` thật vài chục KB. Trần mỗi file và trần tổng: đọc nó nằm
        // trên đường hook, và số file theo số project, không bị chặn.
        const MAX_SETUP_BYTES: u64 = 1 << 20;
        const MAX_TOTAL_BYTES: u64 = 8 << 20;
        let mut out = Extensions::default();
        let mut total = 0u64;
        for project in projects {
            let dir = if project.is_empty() { String::new() } else { format!("{project}/") };
            let Some(src) = read_bounded(&root.join(format!("{dir}setup.py")), MAX_SETUP_BYTES) else {
                continue;
            };
            total += src.len() as u64;
            if total > MAX_TOTAL_BYTES {
                break;
            }
            for (name, sources) in parse_setup(&Lang::Python.tokens(&src)) {
                let sources = sources.map(|s| {
                    s.iter().map(|f| format!("{dir}{}", f.trim_start_matches("./"))).collect::<Vec<_>>()
                });
                match out.declared.entry(name) {
                    // Cùng một tên khai ở hai nhánh `if`: gộp nguồn, và một
                    // bên không biết nguồn thì cả hai không biết.
                    std::collections::hash_map::Entry::Occupied(mut e) => match (e.get_mut(), sources) {
                        (Some(known), Some(more)) => known.extend(more),
                        (known, _) => *known = None,
                    },
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(sources);
                    }
                }
            }
        }
        for (name, sources) in &out.declared {
            for file in sources.iter().flatten() {
                out.by_source
                    .entry(file.clone())
                    .and_modify(|owner| {
                        if owner != name {
                            owner.clear();
                        }
                    })
                    .or_insert_with(|| name.clone());
            }
        }
        out
    }

    /// `full` (`amp_C`, `pkg._C`) có phải tên một extension của dự án không.
    pub fn declares(&self, full: &str) -> bool {
        self.declared.contains_key(full)
    }

    /// Tên mà `TORCH_EXTENSION_NAME` mang khi biên dịch `file`: đoạn cuối của
    /// tên extension có `file` trong danh sách nguồn. Không có thì chỉ khi dự
    /// án khai đúng một extension và nguồn của nó tính lúc chạy. Nhiều
    /// extension mà không biết file thuộc cái nào thì không đoán.
    pub fn for_source(&self, file: &str) -> Option<&str> {
        let full = match self.by_source.get(file) {
            Some(owner) if owner.is_empty() => return None,
            Some(owner) => owner.as_str(),
            None => match self.declared.iter().next() {
                Some((name, None)) if self.declared.len() == 1 => name.as_str(),
                _ => return None,
            },
        };
        Some(full.rsplit('.').next().unwrap_or(full))
    }
}

/// Nội dung một file thường, nếu nó không quá `max` byte. Không theo được tới
/// thiết bị hay FIFO: `setup.py -> /dev/zero` có kích thước 0 theo metadata
/// nhưng đọc mãi không hết, và git commit được symlink.
fn read_bounded(path: &Path, max: u64) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut src = String::new();
    file.take(max + 1).read_to_string(&mut src).ok()?;
    (src.len() as u64 <= max).then_some(src)
}

/// Phần đầu của một file thường (không theo symlink ở bước liệt kê), tối đa
/// `max` byte; byte lạ hay ký tự bị cắt đôi ở cuối thành ký tự thay thế.
fn read_prefix(path: &Path, max: u64) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Các lời gọi dựng extension trong một `setup.py`: `(tên, nguồn nếu viết thẳng)`.
///
/// Tuyến tính theo số token, kể cả với `E(E(E(…)))` lồng sâu: `setup.py` là
/// input không tin được, và đọc nó nằm trên đường hook.
fn parse_setup(toks: &[Token]) -> Vec<(String, Option<Vec<String>>)> {
    let is_ext = |w: &str| w.rsplit('.').next().is_some_and(|last| last.ends_with("Extension"));
    let closing = matching_brackets(toks);
    // `extension = CUDAExtension`
    let aliases: HashSet<&str> = toks
        .windows(3)
        .filter_map(|w| match (&w[0].tok, &w[1].tok, &w[2].tok) {
            (Tok::Word(a), Tok::Punct('='), Tok::Word(b)) if is_ext(b) => Some(a.as_str()),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for i in 0..toks.len() {
        let Tok::Word(callee) = &toks[i].tok else { continue };
        if !(is_ext(callee) || aliases.contains(&callee.as_str()))
            || toks.get(i + 1).map(|t| &t.tok) != Some(&Tok::Punct('('))
            // `class CMakeExtension(Extension):` là định nghĩa, không phải lời gọi.
            || i.checked_sub(1).is_some_and(|k| matches!(&toks[k].tok, Tok::Word(w) if w == "class" || w == "def"))
        {
            continue;
        }
        let (mut name, mut sources, mut position) = (None, None, 0);
        for arg in call_args(toks, &closing, i + 1) {
            match arg {
                [Token { tok: Tok::Word(key), .. }, Token { tok: Tok::Punct('='), .. }, value @ ..] => {
                    match key.as_str() {
                        "name" => name = single_str(value),
                        "sources" => sources = str_list(value),
                        _ => {}
                    }
                }
                _ => {
                    match position {
                        0 => name = name.or_else(|| single_str(arg)),
                        1 => sources = sources.or_else(|| str_list(arg)),
                        _ => {}
                    }
                    position += 1;
                }
            }
        }
        if let Some(name) = name {
            out.push((name, sources));
        }
    }
    out
}

/// Với mỗi dấu mở ngoặc, vị trí dấu đóng của nó; `usize::MAX` khi không đóng.
/// Một lượt, bằng stack.
fn matching_brackets(toks: &[Token]) -> Vec<usize> {
    let mut out = vec![usize::MAX; toks.len()];
    let mut open: Vec<usize> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.tok {
            Tok::Punct('(' | '[' | '{') => open.push(i),
            Tok::Punct(')' | ']' | '}') => {
                if let Some(o) = open.pop() {
                    out[o] = i;
                }
            }
            _ => {}
        }
    }
    out
}

/// Đối số cấp ngoài cùng của lời gọi có `(` ở `open`, cắt theo dấu phẩy. Nhảy
/// qua cả nhóm ngoặc lồng bên trong thay vì đi từng token, nên tổng công của
/// mọi lời gọi là tuyến tính. Lời gọi không đóng thì không có đối số nào.
fn call_args<'a>(toks: &'a [Token], closing: &[usize], open: usize) -> Vec<&'a [Token]> {
    let close = closing[open];
    if close == usize::MAX {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (mut i, mut start) = (open + 1, open + 1);
    while i < close {
        match toks[i].tok {
            Tok::Punct('(' | '[' | '{') if closing[i] != usize::MAX => i = closing[i] + 1,
            Tok::Punct(',') => {
                out.push(&toks[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < close {
        out.push(&toks[start..close]);
    }
    out
}

fn single_str(arg: &[Token]) -> Option<String> {
    match arg {
        [Token { tok: Tok::Str(s), .. }] => Some(s.clone()),
        _ => None,
    }
}

/// `["a.cpp", "b.cu"]`, chỉ khi mọi phần tử là chuỗi viết thẳng.
fn str_list(arg: &[Token]) -> Option<Vec<String>> {
    let [Token { tok: Tok::Punct('['), .. }, inner @ .., Token { tok: Tok::Punct(']'), .. }] = arg else {
        return None;
    };
    let mut out = Vec::new();
    for (k, t) in inner.iter().enumerate() {
        match (&t.tok, k % 2) {
            (Tok::Str(s), 0) => out.push(s.clone()),
            (Tok::Punct(','), 1) => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Thư mục chứa mã vendor của bên thứ ba.
const VENDOR_DIRS: &[&str] = &["deps", "third_party", "thirdparty", "3rdparty", "external"];

/// Phần đường dẫn đứng trước thư mục vendor đầu tiên, kèm `/` cuối: cây sở
/// hữu bản vendor đó. `None` nếu `path` không nằm trong thư mục vendor nào.
///
/// Header vendor chỉ thuộc về cây chứa nó. glfw đặt mỗi phiên bản ở một thư
/// mục; v3.2 vendor `deps/vulkan/vulkan.h`, v3.3 thì dùng bản của hệ thống.
/// Không có giới hạn này thì `<vulkan/vulkan.h>` của v3.3 khớp tên duy nhất
/// vào bản của v3.2. `deps/` ở gốc như redis có cây sở hữu là cả repo.
fn vendored_owner(path: &str) -> Option<&str> {
    let mut at = 0;
    for part in path.split('/') {
        if VENDOR_DIRS.contains(&part) {
            return Some(&path[..at]);
        }
        at += part.len() + 1;
    }
    None
}

/// File C/C++ trong repo, gom theo tên file. Chạm giới hạn thì trả bảng rỗng,
/// tức là không đoán: dừng giữa chừng thì bảng tuỳ thứ tự `read_dir`, và
/// "duy nhất" trên máy này có thể là "hai file" trên máy kia.
fn find_c_files(root: &Path) -> HashMap<String, Vec<String>> {
    const MAX_FILES: usize = 200_000;
    const SKIP: &[&str] = &["target", "node_modules", ".git", ".arch", "dist"];
    const EXTS: &[&str] =
        &["h", "hh", "hpp", "hxx", "inl", "inc", "c", "cc", "cpp", "cxx", "def", "ipp", "tcc", "cu", "cuh"];

    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut stack = vec![String::new()];
    let mut seen = 0;
    while let Some(prefix) = stack.pop() {
        let dir = if prefix.is_empty() { root.to_path_buf() } else { root.join(&prefix) };
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            if name.starts_with('.') || SKIP.contains(&name.as_str()) {
                continue;
            }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                stack.push(rel);
            } else if kind.is_file()
                && name.rsplit_once('.').is_some_and(|(_, ext)| EXTS.contains(&ext))
            {
                out.entry(name).or_default().push(rel);
                seen += 1;
                if seen >= MAX_FILES {
                    return HashMap::new();
                }
            }
        }
    }
    out
}

/// Mọi `go.mod` trong repo. Bỏ những cái nằm trong `testdata`: công cụ Go bỏ
/// qua thư mục đó, nên module khai trong ấy không phải module thật.
fn find_go_modules(root: &Path) -> Vec<(String, String)> {
    let mut dirs = Vec::new();
    collect_dirs_with(root, "", 0, &["go.mod"], &mut dirs);
    let mut out: Vec<(String, String)> = dirs
        .into_iter()
        .filter(|dir| !dir.split('/').any(|part| part == "testdata"))
        .filter_map(|dir| {
            let text = crate::read_config(&root.join(&dir).join("go.mod"))?;
            let module = crate::strip_bom(&text)
                .lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix("module "))?
                .trim()
                .trim_matches('"')
                .to_string();
            (!module.is_empty()).then_some((module, dir))
        })
        .collect();
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.cmp(b)));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn is_relative(spec: &str) -> bool {
    spec.starts_with("./") || spec.starts_with("../") || spec == "." || spec == ".."
}

/// Gốc tìm module (dạng `a/b/`, rỗng là gốc repo) cho thư mục `dir` mà file
/// `importer` thêm vào `sys.path`. `None` khi nó ra ngoài repo.
fn sys_path_base(importer: &str, dir: &str) -> Option<String> {
    let mut segs: Vec<&str> = dir_of(importer).split('/').filter(|s| !s.is_empty()).collect();
    for part in dir.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segs.pop()?;
            }
            p => segs.push(p),
        }
    }
    Some(segs.iter().map(|s| format!("{s}/")).collect())
}

pub(crate) fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Ghi rằng đã tới một chỗ với điều kiện `terms`. `None` khi các lần trước đã tính cả lần
/// này. Tới bằng nhiều điều kiện quá thì bỏ điều kiện: n tên nối nhau, mỗi tên hai
/// nhánh, có 2^n cách tới tên cuối.
fn widen(known: &mut Vec<Terms>, terms: Terms) -> Option<Terms> {
    const MAX_WAYS: usize = 3;

    if known.iter().any(|k| k.iter().all(|t| terms.contains(t))) {
        return None;
    }
    let terms = if known.len() < MAX_WAYS { terms } else { Terms::default() };
    known.push(terms.clone());
    Some(terms)
}

impl Mounts {
    /// Hai chỗ cùng đặt một file thì tính theo chỗ đầu.
    fn add(&mut self, target: String, file: &str, inner: &str, terms: &Terms) {
        if target == file {
            return;
        }
        if let Some((parent, module, known)) = self.at.get_mut(&target) {
            let same = parent == file && module == inner;
            *known = if same { crate::scan::shared_terms(known, terms) } else { Terms::default() };
            return;
        }
        self.in_dir.entry(dir_of(&target).to_string()).or_default().push(target.clone());
        self.at.insert(target, (file.to_string(), inner.to_string(), terms.clone()));
    }
}

/// Module của chính `file`.
fn at(file: Option<&str>) -> Option<(String, String)> {
    file.map(|f| (f.to_string(), "self".to_string()))
}

/// File mà `#[path = "written"]` chỉ tới, tính từ thư mục `base`. `None` khi nó ở
/// ngoài repo.
fn place(base: &str, written: &str) -> Option<String> {
    let written = written.replace('\\', "/");
    let absolute = written.starts_with('/') || written.contains(':');
    if absolute { None } else { join(base, &written) }
}

/// `x::Y` viết trong module `inner`, với `mod x;` hay `use a::x;` ở đó, tính lại từ
/// module của file.
fn in_module(names: &ModuleNames, inner: &str, path: &str) -> String {
    let first = path.split("::").next().unwrap_or(path);
    let known = names.modules.get(inner).and_then(|m| m.names.get(first)).and_then(|n| n.path.as_deref());
    match known {
        Some(known) if known != path && known.split("::").next() != Some(first) => format!("{known}{}", &path[first.len()..]),
        _ => path.to_string(),
    }
}

/// Tên đứng sau mỗi chữ `mod` trong `text`, kể cả trong chú thích.
fn mods_in(text: &str) -> HashSet<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices("mod")
        .filter(|(at, _)| !text[..*at].ends_with(word))
        .filter_map(|(at, _)| text[at + 3..].strip_prefix(char::is_whitespace))
        .map(|rest| rest.trim_start().trim_start_matches("r#"))
        .map(|rest| rest.split(|c| !word(c)).next().unwrap_or_default().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Tên các macro được gọi trong `src`, đọc theo chữ.
fn macros_called(src: &str) -> HashSet<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    src.match_indices('!')
        .filter(|(at, _)| src[at + 1..].trim_start().starts_with(['(', '[', '{']))
        .filter_map(|(at, _)| {
            let before = src[..at].trim_end();
            before.rsplit(|c| !word(c)).next().filter(|name| !name.is_empty() && !crate::scan::is_plain_macro(name))
        })
        .collect()
}

/// Các chữ đứng ngay sau ` as `.
fn words_after_as(src: &str) -> HashSet<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    src.match_indices(" as ").filter_map(|(at, _)| src[at + 4..].split(|c| !word(c)).next()).filter(|w| !w.is_empty()).collect()
}

/// `path = "…"` có xuất hiện trong `text` không.
fn may_place(text: &str) -> bool {
    text.match_indices("path").any(|(at, _)| {
        let value = text[at + 4..].trim_start().strip_prefix('=').map(str::trim_start);
        value.is_some_and(|v| v.starts_with(['"', 'r', '/']))
    })
}

/// Thư mục mà module của file này sở hữu: `a/b.rs` và `a/b/mod.rs` đều là
/// `a/b`.
fn module_dir(importer: &str) -> String {
    match importer.strip_suffix("/mod.rs") {
        Some(dir) => dir.to_string(),
        None => importer.strip_suffix(".rs").unwrap_or(importer).to_string(),
    }
}

pub(crate) fn join(dir: &str, spec: &str) -> Option<String> {
    let joined = if dir.is_empty() { spec.to_string() } else { format!("{dir}/{spec}") };
    normalize(&joined)
}

/// Gộp `.` và `..`. Trả về `None` nếu vượt ra ngoài gốc dự án.
pub(crate) fn normalize(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            s => out.push(s),
        }
    }
    Some(out.join("/"))
}

/// `@scope/name/sub` → `@scope/name`; `pkg/sub` → `pkg`.
fn npm_package(spec: &str) -> String {
    let mut parts = spec.split('/');
    let first = parts.next().unwrap_or(spec);
    match (first.starts_with('@'), parts.next()) {
        (true, Some(second)) => format!("{first}/{second}"),
        _ => first.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Đi theo nhánh `cfg` khác mà lấy vào ngân sách chung thì file quét sau mất
    /// phụ thuộc, không có gì báo.
    #[test]
    fn nhanh_cfg_khac_khong_lay_ngan_sach_cua_dich_chinh() {
        let root = std::env::temp_dir().join(format!("archctl-ngan-sach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let globs = "pub use crate::w::g0::*;\npub use crate::w::g1::*;\n";
        let a = "#[cfg(unix)] use crate::p as k;\n#[cfg(windows)] use crate::q as k;\nuse k::t1;\nuse t1::Y;\n";
        for (file, text) in [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"),
            ("src/lib.rs", "mod a; mod b; mod p; mod q; mod w;"),
            ("src/w/mod.rs", "pub mod g0; pub mod g1;"),
            ("src/w/g0.rs", "pub mod t0 { pub struct Y; }"),
            ("src/w/g1.rs", "pub mod t1 { pub struct Y; }"),
            ("src/p.rs", globs),
            ("src/q.rs", globs),
            ("src/a.rs", a),
            ("src/b.rs", a),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let resolver = Resolver::new(&root);
        let imports = Lang::Rust.scan_file("src/a.rs", a, &HashSet::new(), &[]).imports;
        let walk = |import: &Import| {
            let base = resolver.resolve(Lang::Rust, "src/a.rs", import);
            resolver.own_targets(Lang::Rust, "src/a.rs", import, &base);
        };
        imports.iter().filter(|i| !i.other_arm).for_each(walk);
        let before = resolver.through_steps.get();
        imports.iter().filter(|i| i.other_arm).for_each(walk);
        for import in &imports {
            resolver.arm_targets("src/a.rs", import);
        }
        assert!(resolver.arm_steps.get() > 0, "ca này phải đi theo nhánh khác");
        // Một file dùng cạn phần của nó thì file sau vẫn được đi theo nhánh khác.
        let arms = |file: &str| {
            let others = imports.iter().filter(|i| i.other_arm);
            others.filter(|i| matches!(resolver.resolve(Lang::Rust, file, i), Resolved::Path(_))).count()
        };
        let all = arms("src/a.rs");
        resolver.arm_steps.set(usize::MAX / 2);
        assert_eq!(arms("src/a.rs"), 0);
        assert!(all > 0 && arms("src/b.rs") == all, "`src/b.rs` mất nhánh khác vì file quét trước");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(resolver.through_steps.get(), before);
    }

    #[test]
    fn goc_goi_khai_trong_pyproject() {
        let hatch = "[project]\nname = \"x\"\n[tool.hatch.build.targets.wheel]\nsources = [\"backend\"]\n";
        assert_eq!(pyproject_bases(hatch), ["backend"]);
        let hatch_pkgs = "[tool.hatch.build.targets.wheel]\npackages = [\"python/pkg\", \"python/other\"]\n";
        assert_eq!(pyproject_bases(hatch_pkgs), ["python"]);
        let find = "[tool.setuptools.packages.find]\nwhere = [\"py\"]  # comment\n";
        assert_eq!(pyproject_bases(find), ["py"]);
        let dir = "[tool.setuptools]\npackage-dir = {\"\" = \"code\"}\n";
        assert_eq!(pyproject_bases(dir), ["code"]);
        let poetry = "[tool.poetry]\npackages = [{ include = \"app\", from = \"service\" }]\n";
        assert_eq!(pyproject_bases(poetry), ["service"]);
        let escape = "[tool.hatch.build.targets.wheel]\nsources = [\"../outside\", \"/etc\", \"ok/./x\"]\n";
        assert!(pyproject_bases(escape).is_empty(), "đường dẫn ra ngoài project bị bỏ");
        assert!(pyproject_bases("[tool.other]\nsources = [\"x\"]\n").is_empty());
    }

    #[test]
    fn goi_npm_thuong_va_co_pham_vi() {
        assert_eq!(npm_package("stripe/lib/webhook"), "stripe");
        assert_eq!(npm_package("@scope/pkg/sub"), "@scope/pkg");
    }

    #[test]
    fn gop_dau_cham() {
        assert_eq!(normalize("src/a/../b/./c").as_deref(), Some("src/b/c"));
        assert_eq!(normalize("src/../.."), None);
    }

    #[test]
    fn thu_muc_module_cua_rust() {
        assert_eq!(module_dir("src/order/mod.rs"), "src/order");
        assert_eq!(module_dir("src/order/create.rs"), "src/order/create");
    }
}
