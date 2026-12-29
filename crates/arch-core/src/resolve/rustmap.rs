//! Tên trong mã Rust trỏ đi đâu, lần theo cả crate như rustc.
//!
//! Mỗi crate là một cây module dựng từ file gốc. Một file đặt ở nhiều chỗ (`src/lib.rs`
//! và `src/main.rs` cùng `mod util;`, hay `#[path]` ở hai nhánh `cfg`) thì có nhiều
//! module, mỗi module thuộc một crate và một điều kiện; đích của một đường dẫn là gộp
//! các đích tính từ từng module đó.
//!
//! Tên trong một module là một phương trình: khai tại chỗ, `use` trỏ tới đâu, và mọi tên
//! của các module mà `use …::*` đưa vào. Các module gọi vòng nhau nên giải tới điểm bất
//! động, chỉ cho những tên được hỏi. Nghiệm nhỏ nhất là duy nhất, nên kết quả không tùy
//! file nào được kiểm trước.

use super::rustbare::{Bare, Kind, Spaces, bare_names};
use super::{Dependency, Resolved, Resolver, dir_of, join};
use crate::scan::lexer::{Tok, Token};
use crate::scan::rustcfg::{ALWAYS, Cond, Conds, NEVER};
use crate::base::read_in;
use crate::scan::rustitems::{MAX_SAME, self, Call, Code, Decl, MAX_ARGS, PathRef, RustFile, Seen, Space, UsePath, What, Written};
use crate::scan::rustmacro::{self, group_end};
use crate::scan::{MACRO_FUEL, MacroDef, join_paths, macro_fuel, mentions, names_test, rust_tokens};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

type ModId = usize;
type Name = Rc<str>;

struct Module {
    /// Rỗng ở gốc crate.
    name: Name,
    /// Rỗng khi không có file: gốc của gói không có `lib.rs`.
    file: Rc<str>,
    source: Rc<RustFile>,
    scope: usize,
    parent: Option<ModId>,
    root: ModId,
    /// Điều kiện để file này có mặt ở chỗ này.
    cond: Cond,
    /// Có hơn một khi `#[cfg_attr(…, path = "…")]` đứng trước một `mod x { … }` bọc ngoài.
    places: Rc<[Place]>,
    /// Nhìn từ crate khác, nên không bao giờ có `cfg(test)`.
    outside: bool,
}

/// Thư mục của các module con.
#[derive(Clone)]
struct Place {
    /// Nơi tìm file của `mod x;`.
    dir: String,
    /// Nơi `#[path]` tính từ đó.
    path_dir: String,
    cond: Cond,
}

impl Place {
    fn only(dir: String, path_dir: String) -> Rc<[Place]> {
        Rc::new([Place { dir, path_dir, cond: ALWAYS }])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    /// Chính crate đó.
    Whole,
    /// Một tên viết thường trong crate: module hay hàm.
    Lower,
    Upper,
}

#[derive(Debug, Clone, PartialEq)]
enum To {
    Module(ModId),
    /// Item khai trong module đó; `true` là giá trị (`fn`, `const`), không đứng trước `::` được.
    Item(ModId, bool),
    Crate(Name, Part),
    /// Có thể là crate này, có thể không.
    Unsure(Name),
    /// Một macro không khai triển được nhận tên module này: có thể nó dùng, có thể không.
    Given(ModId),
    /// Tên này có thể tới từ một chỗ không đọc được: `use serde::*`.
    Open,
    /// Có thể do một macro không đọc được sinh ra. `true`: tên này đứng ở chỗ của một tên
    /// module; `false`: chỉ ghép được từ chữ trong đó.
    Made(bool),
}

impl To {
    fn is_vague(&self) -> bool {
        matches!(self, To::Open | To::Made(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Binding {
    to: To,
    cond: Cond,
    /// Chỉ module này và các module trong nó thấy; `None` là ai cũng thấy.
    seen_by: Option<ModId>,
    /// Qua `use …::*`.
    glob: bool,
    /// Chỉ tính khi không có đích nào chắc hơn.
    guess: bool,
    unless: Option<Unless>,
    /// Suy ra từ chỗ không thấy tên nào khác; xem [`Table`].
    late: bool,
}

/// Lúc đang giải thì chưa biết `name` có trong `module` không, và giá trị của một ô chỉ thêm
/// chứ không bớt. Nên đích "không thấy nó thì là chỗ này" ghi kèm chính câu hỏi đó, giải
/// xong mới biết có tính hay không.
#[derive(Debug, Clone, PartialEq)]
struct Unless {
    module: ModId,
    name: Name,
    outside: bool,
    /// Hàm, hằng cùng tên cũng tính là thấy.
    values: bool,
    /// Chỉ xét những gì khai tại chỗ, không xét tên từ glob: `use a::net; use b::*;` thì `net`
    /// của `b` bị che, trừ khi `a::net` chỉ là hàm hay macro. `Some(true)`: tên lấy từ gói
    /// ngoài cũng tính là che.
    written: Option<bool>,
}

/// Các phương trình đã lập, và nghiệm của chúng.
///
/// Giải làm hai chặng. Chặng đầu chỉ đi theo những gì mã có viết: khai báo, `use`, glob.
/// Xong hết mới tới chặng sau, thêm những gì suy từ chỗ *không thấy*: tên này không ai khai
/// nên là một crate, module kia không có tên đó. Trộn lẫn thì một ô tính sớm, khi ô nó cần
/// còn rỗng, sẽ kết luận khác ô tính muộn, và kết quả tùy file nào được hỏi trước.
#[derive(Default)]
struct Table {
    entries: Vec<Entry>,
    keys: HashMap<(ModId, Name, bool), usize>,
    /// `(ô được dùng, ô dùng nó)`.
    edges: HashSet<(usize, usize)>,
    /// Theo chặng.
    queues: [VecDeque<usize>; 2],
    /// Số câu hỏi đã hết lượt mà chưa giải xong.
    unsolved: usize,
}

struct Entry {
    module: ModId,
    name: Name,
    /// Chỉ những gì module ngoài thấy được.
    outside: bool,
    found: Rc<Vec<Binding>>,
    /// Các ô phải tính lại khi ô này đổi.
    users: Vec<usize>,
    /// Đang đợi ở hàng của chặng nào.
    waiting: [bool; 2],
}

/// Tên của ô gom mọi `use …::*` của một module.
const GLOBS: &str = "*";

/// Tên nào có thể tới từ module nào, để khỏi đi vào những module không có nó. Chỉ là phép
/// lọc: thừa thì tốn giờ, không đổi kết quả.
#[derive(Default)]
struct Carriers {
    listed: HashSet<ModId>,
    /// Crate đã có đủ `declared`, `named`, `loose`, mà chưa biết các `use …::*` tới đâu.
    indexed: HashSet<ModId>,
    named: HashSet<(u64, ModId)>,
    /// Module có thể có mọi tên, kể cả nhờ một `use …::*`; `true` là nhìn từ ngoài cũng thấy.
    loose: HashMap<ModId, bool>,
    /// Mã băm của tên → các module khai nó; `true` là khai công khai.
    declared: HashMap<u64, Vec<(ModId, bool)>>,
    /// Module có thể có mọi tên.
    wild: Vec<(ModId, bool)>,
    /// Module → các module có `use nó::*`; `true` là `pub use`.
    fans: HashMap<ModId, Vec<(ModId, bool)>>,
    /// Như `fans`, chỉ kể module mà module khác lại `use nó::*`. Số còn lại thì hỏi ngược ở
    /// `feeds`, vì một file có thể có hàng nghìn module như vậy và mỗi tên sẽ đi qua tất cả.
    relays: HashMap<ModId, Vec<(ModId, bool)>>,
    /// Module không ai `use nó::*` → các module mà nó `use …::*`.
    feeds: HashMap<ModId, Vec<(ModId, bool)>>,
    /// Module mà mọi `use …::*` đều là `crate::*`, hay đều là `super::*`: tên nào không khai
    /// ở nó thì module kia đã có, khỏi hỏi ngược lại.
    echoes: HashMap<ModId, ModId>,
    /// Mã băm của tên → module có thể có nó → ngoài module đó có thấy không.
    known: HashMap<u64, HashMap<ModId, bool>>,
    any: HashMap<ModId, bool>,
}

/// Một phần mã của module: chính nó, hay phần khai triển của một lời gọi macro.
struct Piece {
    source: Rc<RustFile>,
    scope: usize,
    /// Điều kiện của lời gọi, tính trong file.
    cond: Cond,
    /// Lời gọi đã khai triển được, và ở điều kiện nào: tên bọc trong nó thì lấy ở phần
    /// khai triển. Ngoài điều kiện ấy thì `m!` là macro khác, vd. `cfg_select!` của std.
    replaced: HashMap<usize, Cond>,
    /// Lời gọi biết định nghĩa mà không khai triển được: tên bọc trong nó có thể khác.
    doubtful: HashSet<usize>,
}

impl Piece {
    fn plain(source: &Rc<RustFile>, scope: usize) -> Piece {
        Piece { source: Rc::clone(source), scope, cond: ALWAYS, replaced: HashMap::new(), doubtful: HashSet::new() }
    }

    /// Thứ bọc trong lời gọi `call` có đúng như đã viết không.
    fn keeps(&self, call: Option<usize>) -> bool {
        call.is_none_or(|c| !self.replaced.contains_key(&c) && !self.doubtful.contains(&c))
    }

    /// Điều kiện để thứ khai ở `cond`, bọc trong lời gọi `call`, đúng như đã viết.
    fn written(&self, call: Option<usize>, cond: Cond, conds: &mut Conds) -> Cond {
        let Some(taken) = call.and_then(|c| self.replaced.get(&c)) else { return cond };
        let rest = conds.not(*taken);
        conds.and(cond, rest)
    }
}

struct Glued {
    source: Rc<RustFile>,
    /// Vị trí của nó trong [`Pieces::all`], nếu nó khai gì.
    piece: Option<usize>,
    /// Dòng gọi, khi `super::…` trong thân macro là của chỗ gọi; không thì 0.
    line: usize,
    cond: Cond,
}

#[derive(Default)]
struct Pieces {
    /// Phần đầu là mã viết sẵn của module.
    all: Vec<Piece>,
    /// Các phần khai triển ghép tham số thành đường dẫn.
    glued: Vec<Glued>,
    /// Lời gọi không khai triển được.
    unread: Vec<Call>,
    unread_names: HashMap<String, Cond>,
    words: Words,
    /// Số bước còn lại, chia cho các module viết trong phần khai triển.
    left: usize,
}

/// Các chữ mà một tên có thể được ghép từ đó: viết thường, bỏ `_`, xếp thứ tự, bỏ chữ
/// có chữ khác là phần đầu của nó. `true`: chữ gốc viết khác, như `Redis`.
#[derive(Default)]
struct Words(Vec<(String, bool)>);

/// Nơi một đoạn mã được đọc: một file, hay phần khai triển của macro gọi ở `up`.
struct Env {
    source: Rc<RustFile>,
    up: Option<(Rc<Env>, usize)>,
    /// Điều kiện của lời gọi macro đã sinh ra đoạn mã.
    cond: Cond,
}

#[derive(Clone)]
struct Def {
    def: Rc<MacroDef>,
    /// Gốc của crate khai nó.
    root: ModId,
    /// Module khai nó.
    at: ModId,
    cond: Cond,
    /// Khoảng trong file mà nó có hiệu lực, khi cùng module có bản khai lại.
    from: usize,
    until: usize,
}

type Defs = Rc<Vec<Def>>;
type Macros = Rc<HashMap<String, Vec<Def>>>;

#[derive(PartialEq, Eq, Hash)]
enum Key {
    /// `(gốc, nhìn từ crate khác)`.
    Root(String, bool),
    /// `(cha, đoạn mã, phạm vi)`.
    Inline(ModId, usize, usize),
    File(ModId, String, Cond),
    /// File không `mod` nào khai.
    Orphan(String),
    /// Thư mục không có file module.
    Bare(Option<ModId>, String),
}

#[derive(Default)]
pub struct State {
    conds: Conds,
    files: HashMap<String, Rc<RustFile>>,
    /// Token của vài file đọc gần nhất.
    lexed: VecDeque<(String, Rc<Code>)>,
    modules: Vec<Module>,
    ids: HashMap<Key, ModId>,
    /// `[có khai triển macro, không]`.
    tables: [Table; 2],
    /// Cùng thứ tự với `tables`.
    carriers: [Carriers; 2],
    /// Crate gặp giữa chừng, chưa vào `carriers`.
    unlisted: Vec<ModId>,
    pieces: HashMap<(ModId, bool), Rc<Pieces>>,
    /// Macro mà mã trong module gọi được bằng tên trần, chưa kể của module ngoài.
    macros: HashMap<ModId, Macros>,
    exported: HashMap<ModId, Macros>,
    named: HashMap<(ModId, String), Defs>,
    /// Biến thể mà `use E::*` đưa vào mỗi module: `(nơi khai enum, điều kiện, ai thấy)`.
    variants: HashMap<ModId, Rc<Variants>>,
    used_names: HashMap<ModId, Rc<HashSet<u64>>>,
    /// Theo [`Map::renamed_in`].
    renamed: HashMap<(ModId, u64), Rc<Vec<Renamed>>>,
    /// Module và tên mà [`Map::variants_of`] chắc chắn không có gì.
    no_variant: HashSet<(ModId, u64)>,
    /// Theo module, tên, và chỗ hỏi có ở trong module đó không.
    constructors: HashMap<(ModId, u64, bool), Option<bool>>,
    /// Tên này ở module này có phải một `const` không.
    constants: HashMap<(ModId, String), bool>,
    /// Gói → file → các module của file đó.
    placed: HashMap<String, Placed>,
    /// File đặt bằng `#[path]` ở ngoài gói đặt nó.
    mounted: Option<Placed>,
    /// Số đường dẫn còn được lần trong thân hàm, cho một câu hỏi và cho cả file.
    walks: usize,
    file_walks: usize,
    /// Số bước đã khai triển macro cho cả repo.
    macro_spent: usize,
    /// Trong file đang đọc, mọi chữ trước vị trí này đã được báo là không khai triển được.
    unread_to: usize,
    /// Trong file đang đọc, các đích mà câu `use` nào đó đã báo.
    used: HashSet<Resolved>,
    /// File đang đọc chạm một trần cho mã đối kháng, nên có thể còn đích chưa thấy.
    cut: bool,
    /// Đường dẫn × module đã xét, ở các file là nhiều module.
    views: usize,
    /// Như `cut`, mà ở phần dùng chung: file đọc sau lấy lại kết quả đã cụt.
    cut_shared: bool,
}

/// Biến thể mà một module có nhờ `use E::*`, viết ở nó hay ở các module nó lấy glob.
#[derive(Default)]
struct Variants {
    all: HashMap<String, Vec<Variant>>,
    /// Các module đó, khi nào và ai thấy: `pub use a::Red;` ở chúng cũng có thể là một biến thể.
    through: Vec<(ModId, Cond, Option<ModId>)>,
}

#[derive(Clone, PartialEq)]
struct Variant {
    at: ModId,
    cond: Cond,
    seen_by: Option<ModId>,
    /// `pub use a::Red;` đích danh ở chính module đang hỏi: che mọi tên tới từ glob.
    named: bool,
    /// Là một kiểu (`Red { a: 1 }`), là một giá trị (`Red`, `Red(1)`).
    spaces: Spaces,
}

#[derive(Clone)]
struct Renamed {
    written: ModId,
    path: UsePath,
    cond: Cond,
    seen_by: Option<ModId>,
}
type Placed = Rc<HashMap<String, Vec<ModId>>>;

/// Một đích đang lần dở.
#[derive(Debug, Clone, PartialEq)]
struct Way {
    to: To,
    cond: Cond,
    guess: bool,
    unless: Option<Unless>,
    late: bool,
}

impl Way {
    fn sure(to: To, cond: Cond) -> Way {
        Way { to, cond, guess: false, unless: None, late: false }
    }

    fn guess(to: To, cond: Cond) -> Way {
        Way { guess: true, ..Way::sure(to, cond) }
    }
}

/// Cách tra một tên.
#[derive(Clone, Copy)]
struct Asking<'a> {
    /// Trong câu `use`: tên từ glob không che được crate đã khai (rustc báo lỗi mơ hồ).
    line: bool,
    /// Đường dẫn của chính câu `use` đang giải.
    own: Option<&'a UsePath>,
    /// Ô đang giải; `None` khi hỏi từ ngoài.
    user: Option<usize>,
    /// Được kết luận từ chỗ không thấy tên nào. Hỏi từ ngoài thì luôn được.
    late: bool,
    /// Không khai triển macro: dùng khi đang tìm chính các macro.
    plain: bool,
    /// Module viết đường dẫn: nó thấy được gì thì tùy nó ở đâu.
    from: ModId,
    /// Thứ mà file đang viết nhập từ chỗ khác thì đi tới chỗ đó.
    through: bool,
    /// Không gian tên của đoạn cuối.
    space: Space,
}

const OUTSIDE: Asking =
    Asking { line: false, own: None, user: None, late: true, plain: false, from: 0, through: false, space: Space::Any };

/// Số đích giữ cho một tên. Mã thật nhiều nhất vài chục, mỗi hệ điều hành một module.
const MAX_WAYS: usize = 256;
/// Số lượt tính cho một câu hỏi. Mã thật dùng vài trăm.
const MAX_TURNS: usize = 200_000;
/// Số câu hỏi được phép hết lượt; sau đó mỗi câu chỉ còn [`FEW_TURNS`]. Hàng trăm module
/// `pub use` lẫn nhau thì câu nào cũng hết lượt khi chưa biết tên nào ở module nào.
const MAX_UNSOLVED: usize = 2;
const FEW_TURNS: usize = 5_000;
const MANY_UNSOLVED: usize = 40;
const LAST_TURNS: usize = 200;
/// Macro gọi macro sâu hơn thế này ở tầng module thì coi như không đọc được, như rustc.
const MAX_NESTED: usize = 128;
/// Số đường dẫn được lần khi tra một tên qua các `use` trong thân hàm. Ba glob mỗi tầng,
/// mười hai tầng lồng nhau là nửa triệu đường; mã thật dùng vài đường.
const MAX_WALKS: usize = 2_000;
const FILE_WALKS: usize = 200_000;

impl Resolver {
    /// Mọi phụ thuộc mà file Rust này viết ra.
    pub(super) fn rust_deps(&self, file: &str) -> Vec<Dependency> {
        Map { r: self, s: &mut self.rust_map.borrow_mut() }.deps(file)
    }

    /// Đích của đường dẫn `spec` viết trong một câu `use` ở đầu `file`.
    pub(super) fn rust(&self, file: &str, spec: &str) -> Resolved {
        let mut map = Map { r: self, s: &mut self.rust_map.borrow_mut() };
        map.s.file_walks = FILE_WALKS;
        let env = Rc::new(Env { source: map.source(file), up: None, cond: ALWAYS });
        let target = UsePath { path: spec.trim_start_matches("::").to_string(), rooted: spec.starts_with("::"), external: false };
        let r = PathRef::new(target, Written::Use, 0, 0, ALWAYS);
        let mut ways = Vec::new();
        for m in map.modules_of(file) {
            ways.extend(map.targets(m, &env, &r, false));
        }
        map.settle(ways, "").into_iter().next().unwrap_or(Resolved::Internal)
    }
}

/// Tổng số tên trần × glob phải tra ở một file; mã sinh bằng máy cũng không tới.
const MAX_BARE: usize = 2_000_000;

struct Map<'a> {
    r: &'a Resolver,
    s: &'a mut State,
}

impl Words {
    /// Chữ ngắn hơn thế này thì tên nào cũng chứa.
    const MIN: usize = 3;

    fn of(words: HashMap<String, bool>) -> Self {
        let mut words: Vec<_> = words.into_iter().collect();
        words.sort_unstable();
        let mut out: Vec<(String, bool)> = Vec::new();
        for (word, changed) in words {
            if out.last().is_none_or(|(last, _)| !word.starts_with(last)) {
                out.push((word, changed));
            }
        }
        Words(out)
    }

    fn collect(args: &[Token], out: &mut HashMap<String, bool>) {
        for t in args {
            if let Tok::Word(w) = &t.tok
                && !w.contains("::")
                && w.len() >= Self::MIN
            {
                let flat = w.replace('_', "").to_lowercase();
                let changed = flat != *w;
                *out.entry(flat).or_default() |= changed;
            }
        }
    }

    /// `name` có thể ghép từ một trong các chữ đó.
    fn may_make(&self, name: &str) -> bool {
        const MAX_NAME: usize = 64;
        if self.0.is_empty() {
            return false;
        }
        let name: String = name.chars().filter(|c| *c != '_').take(MAX_NAME).collect();
        name.char_indices().any(|(at, _)| {
            let rest = &name[at..];
            let next = self.0.partition_point(|(w, _)| w.as_str() <= rest);
            next.checked_sub(1).map(|k| &self.0[k]).is_some_and(|(w, changed)| {
                rest.starts_with(w.as_str()) && (*changed || w.len() < name.len())
            })
        })
    }
}

impl Map<'_> {
    // ---- Cây module ----

    fn source(&mut self, file: &str) -> Rc<RustFile> {
        if let Some(found) = self.s.files.get(file) {
            return Rc::clone(found);
        }
        let package = self.r.package_dir(file);
        let code = self.tokens_of(file);
        let source = Rc::new(rustitems::read(&code.toks, &package, &mut self.s.conds, false));
        self.s.files.insert(file.to_string(), Rc::clone(&source));
        source
    }

    /// File quá cỡ, hay có symlink trên đường tới nó, thì coi như rỗng: vẫn là một đích, mà
    /// không biết trong đó có gì.
    fn tokens_of(&mut self, file: &str) -> Rc<Code> {
        const KEPT: usize = 8;
        if let Some((_, code)) = self.s.lexed.iter().find(|(f, _)| f == file) {
            return Rc::clone(code);
        }
        let src = read_in(&self.r.root, file, crate::base::MAX_FILE_BYTES).unwrap_or_default();
        let code = Rc::new(Code::new(rust_tokens(crate::strip_bom(&src))));
        self.s.lexed.push_front((file.to_string(), Rc::clone(&code)));
        self.s.lexed.truncate(KEPT);
        code
    }

    /// Điều kiện `local` viết trong file của `m`, cộng điều kiện để có `m`.
    fn when(&mut self, m: ModId, local: Cond) -> Cond {
        let Module { cond, outside, .. } = self.s.modules[m];
        let local = if outside { self.s.conds.untested(local) } else { local };
        self.s.conds.and(cond, local)
    }

    fn add(&mut self, key: Key, module: Module) -> ModId {
        self.s.modules.push(module);
        let id = self.s.modules.len() - 1;
        self.s.ids.insert(key, id);
        id
    }

    /// Gốc của một crate. `outside`: xem [`Module::outside`].
    fn root(&mut self, file: &str, outside: bool) -> ModId {
        let key = Key::Root(file.to_string(), outside);
        if let Some(found) = self.s.ids.get(&key) {
            return *found;
        }
        let package = self.r.package_dir(file);
        let own = file.strip_prefix(&package).unwrap_or(file).trim_start_matches('/');
        let cond = if own.starts_with("tests/") { self.s.conds.atom("test", "") } else { ALWAYS };
        let source = self.source(file);
        let cond = self.whole(&source, cond, outside);
        let root = self.s.modules.len();
        let dir = dir_of(file).to_string();
        self.add(key, Module { name: "".into(), file: file.into(), source, scope: 0, parent: None, root, cond, places: Place::only(dir.clone(), dir), outside })
    }

    /// `cond`, cộng `#![cfg(…)]` ở đầu file.
    fn whole(&mut self, source: &RustFile, cond: Cond, outside: bool) -> Cond {
        let own = source.scopes[0].cond;
        let own = if outside { self.s.conds.untested(own) } else { own };
        self.s.conds.and(cond, own)
    }

    /// `mod x { … }` ở phạm vi `scope` của `source`, một phần mã của `parent`.
    fn inline(&mut self, parent: ModId, source: &Rc<RustFile>, scope: usize, cond: Cond) -> ModId {
        let key = Key::Inline(parent, Rc::as_ptr(source) as usize, scope);
        if let Some(found) = self.s.ids.get(&key) {
            return *found;
        }
        let cond = self.when(parent, cond);
        let name = source.scopes[scope].inline.last().cloned().unwrap_or_default();
        let places = self.inner_places(parent, &name, &source.scopes[scope].path);
        let p = &self.s.modules[parent];
        let module = Module {
            name: name.as_str().into(),
            file: Rc::clone(&p.file),
            source: Rc::clone(source),
            scope,
            parent: Some(parent),
            root: p.root,
            cond,
            places,
            outside: p.outside,
        };
        self.add(key, module)
    }

    /// Thư mục của các module con của `mod name { … }` viết trong `parent`.
    fn inner_places(&mut self, parent: ModId, name: &str, (paths, usual): &(Vec<(String, Cond)>, Cond)) -> Rc<[Place]> {
        const MAX_PLACES: usize = 64;
        let name = name.trim_start_matches("r#");
        let outer = Rc::clone(&self.s.modules[parent].places);
        let mut out: Vec<Place> = Vec::new();
        for p in outer.iter() {
            for (own, when) in paths.iter().map(|(own, when)| (Some(own), *when)).chain([(None, *usual)]) {
                let when = self.when(parent, when);
                let cond = self.s.conds.and(p.cond, when);
                let dir = match own {
                    Some(own) if own.is_empty() || own == "." => p.path_dir.clone(),
                    // Ra ngoài repo: module con của nó không có ở đây.
                    Some(own) => match join(&p.path_dir, own) {
                        Some(dir) => dir,
                        None => continue,
                    },
                    None if p.dir.is_empty() => name.to_string(),
                    None => format!("{}/{name}", p.dir),
                };
                if let Some(same) = out.iter_mut().find(|o| o.dir == dir) {
                    same.cond = self.s.conds.or(same.cond, cond);
                } else if cond != NEVER {
                    if out.len() >= MAX_PLACES {
                        self.s.cut_shared = true;
                        return out.into();
                    }
                    out.push(Place { path_dir: dir.clone(), dir, cond });
                }
            }
        }
        out.into()
    }

    fn file_child(&mut self, parent: ModId, name: &str, file: &str, by_path: bool, cond: Cond) -> Option<ModId> {
        const MAX_DEEP: usize = 256;
        let key = Key::File(parent, file.to_string(), cond);
        if let Some(found) = self.s.ids.get(&key) {
            return Some(*found);
        }
        // `#[path = "a.rs"] mod a;` viết trong chính `a.rs`: rustc cũng từ chối.
        let mut up = Some(parent);
        for _ in 0..MAX_DEEP {
            let Some(at) = up else { break };
            if &*self.s.modules[at].file == file && self.s.modules[at].scope == 0 {
                return None;
            }
            up = self.s.modules[at].parent;
        }
        self.s.cut_shared |= up.is_some() && cond != NEVER;
        if up.is_some() || cond == NEVER {
            return None;
        }
        let source = self.source(file);
        let cond = self.whole(&source, cond, self.s.modules[parent].outside);
        if cond == NEVER {
            return None;
        }
        let path_dir = dir_of(file).to_string();
        let dir = match file.strip_suffix("/mod.rs") {
            _ if by_path => path_dir.clone(),
            Some(dir) => dir.to_string(),
            None => file.strip_suffix(".rs").unwrap_or(file).to_string(),
        };
        let Module { root, outside, .. } = self.s.modules[parent];
        let name = Name::from(name);
        Some(self.add(key, Module { name, file: file.into(), source, scope: 0, parent: Some(parent), root, cond, places: Place::only(dir, path_dir), outside }))
    }

    /// Các module mà `decl` khai, kèm điều kiện (tính từ gốc crate).
    fn declared(&mut self, parent: ModId, name: &str, piece: &Piece, decl: &Decl) -> Vec<(ModId, Cond)> {
        let local = self.s.conds.and(piece.cond, decl.cond);
        let cond = self.when(parent, local);
        match &decl.what {
            What::Inline(scope) => vec![(self.inline(parent, &piece.source, *scope, piece.cond), cond)],
            What::File { files, usual, .. } => {
                let mut out = Vec::new();
                let places = Rc::clone(&self.s.modules[parent].places);
                for (file, when) in files {
                    let when = self.when(parent, *when);
                    let when = self.s.conds.and(cond, when);
                    for place in places.iter() {
                        let when = self.s.conds.and(place.cond, when);
                        let at = join(&place.path_dir, file).filter(|f| self.r.exists(f));
                        out.extend(at.and_then(|f| self.file_child(parent, name, &f, true, when)));
                    }
                }
                let when = self.when(parent, *usual);
                let when = self.s.conds.and(cond, when);
                for place in places.iter() {
                    let when = self.s.conds.and(place.cond, when);
                    let at = self.usual_file(place, name);
                    out.extend(at.and_then(|f| self.file_child(parent, name, &f, false, when)));
                }
                out.into_iter().map(|m| (m, self.s.modules[m].cond)).collect()
            }
            _ => Vec::new(),
        }
    }

    fn usual_file(&self, Place { dir, .. }: &Place, name: &str) -> Option<String> {
        let name = name.trim_start_matches("r#");
        let at = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
        self.r.first_file([format!("{at}.rs"), format!("{at}/mod.rs")])
    }

    /// `x.rs` có đó mà không thấy `mod x;`: chưa viết, hay nằm trong chỗ không đọc được.
    fn unlisted(&mut self, m: ModId, name: &str, plain: bool) -> Option<ModId> {
        let file = self.s.modules[m].places.iter().find_map(|place| self.usual_file(place, name))?;
        let pieces = self.pieces(m, plain);
        let known = pieces.all.iter().any(|p| {
            let decls = p.source.scopes[p.scope].decls.get(name).into_iter().flatten();
            decls.into_iter().any(|d| matches!(d.what, What::File { .. }) && p.keeps(d.call))
        });
        if known { None } else { self.file_child(m, name, &file, false, self.s.modules[m].cond) }
    }

    /// Module con của `m`.
    fn kids(&mut self, m: ModId, plain: bool) -> Vec<ModId> {
        let pieces = self.pieces(m, plain);
        let mut out = Vec::new();
        let Module { scope, ref source, .. } = self.s.modules[m];
        let source = Rc::clone(source);
        let blocks: Vec<Piece> = source.blocks_in(scope).map(|block| Piece::plain(&source, block)).collect();
        for piece in blocks.iter().chain(&pieces.all) {
            let decls = &piece.source.scopes[piece.scope].decls;
            let mut found: Vec<_> = decls
                .iter()
                .flat_map(|(name, all)| all.iter().map(move |d| (name, d)))
                .filter(|(_, d)| matches!(d.what, What::Inline(_) | What::File { .. }))
                .collect();
            found.sort_by_key(|(name, _)| *name);
            for (name, decl) in found {
                if piece.written(decl.call, decl.cond, &mut self.s.conds) == NEVER {
                    continue;
                }
                out.extend(self.declared(m, name, piece, decl).into_iter().map(|(m, _)| m));
            }
        }
        out
    }

    /// Mọi module của gói `package`, theo file.
    fn placed(&mut self, package: &str) -> Placed {
        let roots: Vec<String> = self.r.package_roots(package).iter().map(|r| r.file.clone()).collect();
        self.placed_from(package, roots)
    }

    /// Mọi module của các crate có gốc là `roots`, theo file.
    fn placed_from(&mut self, key: &str, roots: Vec<String>) -> Placed {
        if let Some(found) = self.s.placed.get(key) {
            return Rc::clone(found);
        }
        let mut out: HashMap<String, Vec<ModId>> = HashMap::new();
        for root in roots {
            let root = self.root(&root, false);
            for m in self.list(root, false) {
                let module = &self.s.modules[m];
                if module.scope == 0 && module.source.code.is_none() {
                    out.entry(module.file.to_string()).or_default().push(m);
                }
            }
        }
        for all in out.values_mut() {
            all.sort_unstable();
        }
        let out = Rc::new(out);
        self.s.placed.insert(key.to_string(), Rc::clone(&out));
        out
    }

    /// Các file mà một gói đặt vào bằng `#[path]` trong khi chúng nằm ngoài gói đó.
    fn mounted(&mut self) -> Placed {
        if let Some(found) = &self.s.mounted {
            return Rc::clone(found);
        }
        let mut out: HashMap<String, Vec<ModId>> = HashMap::new();
        let r = self.r;
        for krate in &r.rust_crates {
            let package = dir_of(&krate.src);
            for (file, all) in self.placed(package).iter().filter(|(file, _)| r.package_dir(file) != package) {
                out.entry(file.clone()).or_default().extend(all);
            }
        }
        let out = Rc::new(out);
        self.s.mounted = Some(Rc::clone(&out));
        out
    }

    /// Các module của một file không thuộc gói nào có gốc crate.
    fn stray(&mut self, file: &str, package: &str) -> Vec<ModId> {
        if let Some(found) = self.mounted().get(file) {
            return found.clone();
        }
        // Repo không dùng Cargo, như phần Rust của Linux: `lib.rs` gần nhất phía trên là gốc.
        let mut dir = dir_of(file);
        loop {
            let at = |name: &str| if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
            let roots: Vec<String> = [at("lib.rs"), at("main.rs")].into_iter().filter(|f| self.r.exists(f)).collect();
            if !roots.is_empty() {
                return self.placed_from(&at("*"), roots).get(file).cloned().unwrap_or_default();
            }
            if dir.is_empty() || dir == package {
                return Vec::new();
            }
            dir = dir_of(dir);
        }
    }

    /// Mọi module của crate có gốc là `root`, và ghi chúng vào [`Carriers`].
    fn list(&mut self, root: ModId, plain: bool) -> Vec<ModId> {
        const MAX_MODULES: usize = 200_000;
        // `libc` có khoảng 200.000 tên. Một file 2.000 hàm là hàng chục nghìn module thì ghi hết
        // tên của nó là treo.
        const MAX_NAMES: usize = 4_000_000;
        if !plain && !self.s.carriers[1].listed.contains(&root) {
            self.list(root, true);
        }
        let mut all = Vec::new();
        let mut todo = vec![root];
        let mut seen = HashSet::new();
        let mut todo_left = false;
        let mut names = 0;
        while let Some(m) = todo.pop() {
            if seen.len() >= MAX_MODULES || names > MAX_NAMES {
                todo_left = true;
            } else if seen.insert(m) {
                all.push(m);
                names += self.pieces(m, plain).all.iter().map(|p| p.source.scopes[p.scope].decls.len()).sum::<usize>();
                todo.extend(self.kids(m, plain));
            }
        }
        if self.s.carriers[usize::from(plain)].listed.contains(&root) {
            return all;
        }
        let ask = Asking { plain, ..OUTSIDE };
        for &m in &all {
            let pieces = self.pieces(m, plain);
            let c = &mut self.s.carriers[usize::from(plain)];
            let mut wild = !pieces.unread_names.is_empty() || !pieces.words.0.is_empty();
            let mut globs = None;
            let mut back: Vec<Option<ModId>> = Vec::new();
            for piece in &pieces.all {
                let scope = &piece.source.scopes[piece.scope];
                wild |= scope.open;
                for (name, decls) in &scope.decls {
                    c.declared.entry(hash(name)).or_default().push((m, decls.iter().any(|d| d.seen.beyond())));
                    c.named.insert((hash(name), m));
                }
                for name in scope.macros.keys() {
                    c.declared.entry(hash(name)).or_default().push((m, true));
                    c.named.insert((hash(name), m));
                }
                for glob in &scope.globs {
                    *globs.get_or_insert(false) |= glob.seen.beyond();
                    back.push(match glob.target.path.as_str() {
                        "crate" => Some(self.s.modules[m].root),
                        "super" => self.s.modules[m].parent,
                        _ => None,
                    });
                }
            }
            back.dedup();
            if wild {
                c.wild.push((m, true));
            } else if back.len() == 1
                && let Some(Some(t)) = back.pop()
            {
                c.echoes.insert(m, t);
            }
            if let Some(public) = wild.then_some(true).or(globs) {
                c.loose.insert(m, public);
            }
        }
        self.s.carriers[usize::from(plain)].indexed.insert(root);
        for &m in &all {
            for glob in self.value(m, GLOBS, false, ask).iter() {
                let c = &mut self.s.carriers[usize::from(plain)];
                match glob.to {
                    To::Module(t) => c.fans.entry(t).or_default().push((m, glob.seen_by != Some(m))),
                    _ => c.wild.push((m, glob.seen_by != Some(m))),
                }
            }
        }
        // Sau cùng: tên trong đường dẫn của các `use …::*` tra khi chưa biết đủ glob, và ô đã
        // giải thì không tính lại.
        let c = &mut self.s.carriers[usize::from(plain)];
        c.listed.insert(root);
        c.known.clear();
        c.relays.clear();
        c.feeds.clear();
        for (&t, users) in &c.fans {
            for &(user, again) in users {
                let (all, at, other) = if c.fans.contains_key(&user) { (&mut c.relays, t, user) } else { (&mut c.feeds, user, t) };
                all.entry(at).or_default().push((other, again));
            }
        }
        let mut wild = c.wild.clone();
        // Crate chưa liệt kê: chưa biết nó có những tên nào.
        for (t, users) in &c.fans {
            if !c.listed.contains(&self.s.modules[*t].root) {
                wild.extend(users);
            }
        }
        let any = self.spread(wild, plain);
        self.s.carriers[usize::from(plain)].any = any;
        self.s.cut_shared |= todo_left;
        // Từ đây mỗi tên chỉ hỏi những module có thể có nó.
        self.s.tables[usize::from(plain)].unsolved = 0;
        all
    }

    /// Các module mà một tên khai ở `from` có thể tới được qua `use …::*`, trừ những module
    /// chỉ có ở [`Carriers::feeds`].
    fn spread(&self, from: Vec<(ModId, bool)>, plain: bool) -> HashMap<ModId, bool> {
        let fans = &self.s.carriers[usize::from(plain)].relays;
        let mut out: HashMap<ModId, bool> = HashMap::new();
        let mut todo = from;
        while let Some((m, public)) = todo.pop() {
            if out.get(&m).is_some_and(|known| *known || !public) {
                continue;
            }
            out.insert(m, public);
            for &(user, again) in fans.get(&m).into_iter().flatten() {
                if public || self.sees(user, Some(m)) {
                    todo.push((user, again));
                }
            }
        }
        out
    }

    /// Module `t` có thể có tên `name` không, nhìn từ ngoài nó hay từ trong.
    fn may_have(&mut self, t: ModId, (name, key): (&str, u64), outside: bool, plain: bool) -> bool {
        let k = usize::from(plain);
        let root = self.s.modules[t].root;
        if self.s.carriers[k].listed.contains(&root) {
            if !self.s.carriers[k].known.contains_key(&key) {
                let from = self.s.carriers[k].declared.get(&key).cloned().unwrap_or_default();
                let found = self.spread(from, plain);
                self.s.carriers[k].known.insert(key, found);
            }
            let c = &self.s.carriers[k];
            let feeds = c.feeds.get(&t).map_or(&[][..], Vec::as_slice);
            return [&c.known[&key], &c.any].iter().any(|all| {
                all.get(&t).is_some_and(|public| *public || !outside)
                    || feeds.iter().any(|(m, again)| (*again || !outside) && all.get(m).is_some_and(|public| *public || self.sees(t, Some(*m))))
            });
        }
        if self.s.carriers[k].indexed.contains(&root) {
            let c = &self.s.carriers[k];
            return c.named.contains(&(key, t)) || c.loose.get(&t).is_some_and(|public| *public || !outside);
        }
        let pieces = self.pieces(t, plain);
        !pieces.unread_names.is_empty()
            || !pieces.words.0.is_empty()
            || pieces.all.iter().any(|p| {
                let s = &p.source.scopes[p.scope];
                s.open || s.globs.iter().any(|g| g.seen.beyond() || !outside) || s.decls.contains_key(name) || s.macros.contains_key(name)
            })
    }

    /// Các module mà `file` là file của chúng.
    fn modules_of(&mut self, file: &str) -> Vec<ModId> {
        let package = self.r.package_dir(file);
        if let Some(found) = self.placed(&package).get(file) {
            return found.clone();
        }
        // Không `mod` nào khai file này: xếp theo thư mục.
        if let Some(found) = self.s.ids.get(&Key::Orphan(file.to_string())) {
            return vec![*found];
        }
        if self.r.package_roots(&package).is_empty() {
            let found = self.stray(file, &package);
            if !found.is_empty() {
                return found;
            }
        }
        let parent = self.parent_by_dir(file);
        let cond = self.s.modules[parent].cond;
        let own = file.strip_suffix("/mod.rs").or_else(|| file.strip_suffix(".rs")).unwrap_or(file);
        let name = own.rsplit('/').next().unwrap_or(own);
        let Some(id) = self.file_child(parent, name, file, false, cond) else { return vec![parent] };
        self.s.ids.insert(Key::Orphan(file.to_string()), id);
        vec![id]
    }

    fn parent_by_dir(&mut self, file: &str) -> ModId {
        let root = self.r.crate_root(file);
        let own = file.strip_suffix("/mod.rs").unwrap_or(file);
        let dir = dir_of(own);
        let root_dir = root.as_ref().map_or(dir, |r| r.dir.as_str());
        if dir != root_dir && dir.len() > root_dir.len() {
            if let Some(up) = self.r.first_file([format!("{dir}.rs"), format!("{dir}/mod.rs")]).filter(|f| f != file) {
                return self.modules_of(&up)[0];
            }
            let up = self.parent_by_dir(&format!("{dir}.rs"));
            return self.bare(dir, Some(up));
        }
        match root.and_then(|r| r.file) {
            Some(root) => self.root(&root, false),
            None => self.bare(dir, None),
        }
    }

    /// Module không có file.
    fn bare(&mut self, dir: &str, parent: Option<ModId>) -> ModId {
        let key = Key::Bare(parent, dir.to_string());
        if let Some(found) = self.s.ids.get(&key) {
            return *found;
        }
        let root = parent.map_or(self.s.modules.len(), |p| self.s.modules[p].root);
        let source = Rc::new(rustitems::read(&[], "", &mut self.s.conds, false));
        let dir = dir.to_string();
        self.add(key, Module { name: dir.rsplit('/').next().unwrap_or("").into(), file: "".into(), source, scope: 0, parent, root, cond: ALWAYS, places: Place::only(dir.clone(), dir), outside: false })
    }

    /// Module gốc của crate chứa `m` khai ở file nào. Không có file thì vẫn cho biết nó
    /// thuộc gói nào.
    fn root_file(&self, m: ModId) -> Rc<str> {
        let root = &self.s.modules[self.s.modules[m].root];
        if root.file.is_empty() { format!("{}/", root.places[0].dir).into() } else { Rc::clone(&root.file) }
    }

    // ---- Macro ----

    /// Mã của module `m`, gồm cả phần mà các macro nó gọi sinh ra.
    fn pieces(&mut self, m: ModId, plain: bool) -> Rc<Pieces> {
        let Module { scope, ref source, .. } = self.s.modules[m];
        let plain = plain || source.scopes[scope].calls.is_empty();
        if let Some(found) = self.s.pieces.get(&(m, plain)) {
            return Rc::clone(found);
        }
        let mut out = Pieces { all: vec![Piece::plain(source, scope)], ..Pieces::default() };
        if !plain {
            self.expand(m, &mut out);
        }
        let out = Rc::new(out);
        self.s.pieces.insert((m, plain), Rc::clone(&out));
        out
    }

    fn expand(&mut self, m: ModId, out: &mut Pieces) {
        const MAX_PIECES: usize = 4096;
        let source = &self.s.modules[m].source;
        // Chia đều cho các module viết trong file, để không tùy module nào hỏi trước.
        let mut fuel = macro_fuel(source.size) / source.calling.max(1);
        // Module nằm trong phần khai triển lấy ở phần còn lại của module gọi macro, không thì
        // một macro sinh hai `mod` gọi lại chính nó là nhân đôi mỗi tầng.
        if source.code.is_some() {
            const APART: usize = 10_000;
            let source = Rc::clone(source);
            let outer = self.s.modules[m].parent.map(|up| self.pieces(up, false));
            fuel = outer.filter(|o| o.all.iter().any(|p| Rc::ptr_eq(&p.source, &source))).map_or(APART, |o| o.left);
        }
        fuel = fuel.min(MACRO_FUEL - self.s.macro_spent);
        let full = fuel;
        let mut words = HashMap::new();
        let mut todo = VecDeque::from([(0, 0)]);
        while let Some((at, depth)) = todo.pop_front() {
            let Piece { ref source, scope, cond: outer, .. } = out.all[at];
            let source = Rc::clone(source);
            let glued = out.glued.iter().find(|g| g.piece == Some(at)).map(|g| g.line);
            // Lời gọi lồng trong lời gọi đã đọc: chữ của nó đã có.
            let mut read = 0;
            for (k, call) in source.scopes[scope].calls.iter().enumerate() {
                let cond = self.s.conds.and(outer, call.cond);
                let defs = if depth < MAX_NESTED { self.macro_defs(m, &call.path) } else { Rc::default() };
                let defs = self.current(defs, m, (at == 0 && source.code.is_none()).then_some(call.open));
                let code = self.tokens(m, &source);
                let args = code.arguments(call.open);
                let mut taken = NEVER;
                for d in defs.iter() {
                    if args.len() > MAX_ARGS || out.all.len() >= MAX_PIECES {
                        break;
                    }
                    let Some(made) = self.read_expansion(m, d, args, &mut fuel, false) else { continue };
                    taken = self.s.conds.or(taken, d.cond);
                    let s = &made.scopes[0];
                    let empty = s.decls.is_empty() && s.globs.is_empty() && s.calls.is_empty() && !s.open;
                    // Macro gọi trong phần khai triển nhận cả thứ mà macro ngoài đã ghép.
                    let apart = at == 0 && self.relative_elsewhere(m, d);
                    if d.def.glues || glued.is_some() || apart {
                        let piece = (!empty).then_some(out.all.len());
                        let line = if apart { code.toks.get(call.open).map_or(0, |t| t.line) } else { glued.unwrap_or(0) };
                        let cond = self.s.conds.and(cond, d.cond);
                        out.glued.push(Glued { source: Rc::clone(&made), piece, line, cond });
                    }
                    if empty {
                        continue;
                    }
                    let cond = self.s.conds.and(cond, d.cond);
                    out.all.push(Piece { cond, ..Piece::plain(&made, 0) });
                    todo.push_back((out.all.len() - 1, depth + 1));
                }
                if taken != NEVER {
                    out.all[at].replaced.insert(k, taken);
                }
                let rest = self.s.conds.not(taken);
                let cond = self.s.conds.and(cond, rest);
                if taken != NEVER && self.when(m, cond) == NEVER {
                    continue;
                }
                if taken == NEVER && !defs.is_empty() {
                    out.all[at].doubtful.insert(k);
                    if at == 0 && defs.iter().any(|d| d.def.glues || self.relative_elsewhere(m, d)) {
                        out.unread.push(call.clone());
                    }
                }
                for name in &call.names {
                    let known = out.unread_names.get(name).copied().unwrap_or(NEVER);
                    let all = self.s.conds.or(known, cond);
                    out.unread_names.insert(name.clone(), all);
                }
                if call.open >= read {
                    Words::collect(args, &mut words);
                    read = call.open + args.len();
                }
            }
        }
        self.s.macro_spent += full - fuel;
        out.words = Words::of(words);
        out.left = fuel / out.all.iter().skip(1).map(|p| p.source.calling).sum::<usize>().max(1);
    }

    /// Macro khai lại trong cùng module thì bản sau thay bản trước: lời gọi ở `open` của file
    /// dùng bản ngay trước nó, mọi chỗ khác dùng bản cuối.
    fn current(&self, defs: Defs, m: ModId, open: Option<usize>) -> Defs {
        if defs.iter().all(|d| d.until == usize::MAX) {
            return defs;
        }
        let file = &self.s.modules[m].file;
        let here = |d: &Def| open.is_some_and(|open| self.s.modules[d.at].file == *file && d.from < open && open < d.until);
        let any = defs.iter().any(here);
        Rc::new(defs.iter().filter(|d| if any { here(d) } else { d.until == usize::MAX }).cloned().collect())
    }

    /// Macro khai ở file khác mà thân có `super::…`: đường dẫn ấy là của chỗ gọi, `m`.
    fn relative_elsewhere(&self, m: ModId, d: &Def) -> bool {
        d.def.relative && self.s.modules[d.at].file != self.s.modules[m].file
    }

    /// Token của một đoạn mã trong file của `m`.
    fn tokens(&mut self, m: ModId, source: &RustFile) -> Rc<Code> {
        match &source.code {
            Some(code) => Rc::clone(code),
            None => {
                let file = Rc::clone(&self.s.modules[m].file);
                self.tokens_of(&file)
            }
        }
    }

    /// Phần khai triển của macro `d` gọi trong `m`, đọc như một file. `block`: gọi trong
    /// thân hàm.
    fn read_expansion(&mut self, m: ModId, d: &Def, args: &[Token], fuel: &mut usize, block: bool) -> Option<Rc<RustFile>> {
        let (mine, its) = (self.root_file(m), self.root_file(d.root));
        let own = if mine == its { "crate".to_string() } else { self.crate_name(&its)? };
        let toks = d.def.expand(args, &own, fuel)?;
        // Đọc lại phần khai triển cũng tốn chừng ấy bước.
        *fuel = fuel.saturating_sub(toks.len());
        let toks = join_paths(&toks).into_owned();
        let package = self.r.package_dir(&self.s.modules[m].file);
        let mut made = rustitems::read(&toks, &package, &mut self.s.conds, block);
        made.code = Some(Rc::new(Code::new(toks)));
        Some(Rc::new(made))
    }

    fn crate_name(&self, root: &str) -> Option<String> {
        let src = self.r.crate_src(root);
        self.r.rust_crates.iter().find(|c| c.src == src).map(|c| c.name.clone())
    }

    /// Macro khai trong `m` và trong các `#[macro_use] mod` của nó.
    fn macros(&mut self, m: ModId) -> Macros {
        if let Some(found) = self.s.macros.get(&m) {
            return Rc::clone(found);
        }
        let Module { root, scope, ref source, .. } = self.s.modules[m];
        let source = Rc::clone(source);
        let mut out: HashMap<String, Vec<Def>> = HashMap::new();
        let pieces = self.pieces(m, true);
        for piece in &pieces.all {
            let uses = |d: &Decl| match d.what {
                What::File { uses_macros, .. } => uses_macros,
                What::Inline(inside) => source.scopes[inside].uses_macros,
                _ => false,
            };
            let mut users: Vec<_> = source.scopes[scope].decls.iter().filter(|(_, all)| all.iter().any(uses)).collect();
            // Thứ tự của `HashMap` mỗi lần chạy một khác.
            users.sort_by_key(|(name, _)| *name);
            for (name, decls) in users {
                for decl in decls.iter().filter(|d| uses(d)) {
                    for (kid, cond) in self.declared(m, name, piece, decl) {
                        for (name, defs) in self.macros(kid).iter() {
                            for d in defs {
                                let cond = self.s.conds.and(cond, d.cond);
                                out.entry(name.clone()).or_default().push(Def { cond, ..d.clone() });
                            }
                        }
                    }
                }
            }
        }
        for (name, all) in &source.scopes[scope].macros {
            // Bản khai ở đây che bản của `#[macro_use] mod`, ở những cấu hình có nó.
            let others = out.entry(name.clone()).or_default();
            let here = all.iter().fold(NEVER, |here, d| self.s.conds.or(here, d.cond));
            let not = self.s.conds.not(here);
            others.retain_mut(|d| {
                d.cond = self.s.conds.and(d.cond, not);
                d.cond != NEVER
            });
            others.extend(all.iter().map(|d| defined(d, root, m)));
        }
        let out = Rc::new(out);
        self.s.macros.insert(m, Rc::clone(&out));
        out
    }

    /// Macro `#[macro_export]` của cả crate.
    fn exported(&mut self, root: ModId) -> Macros {
        if let Some(found) = self.s.exported.get(&root) {
            return Rc::clone(found);
        }
        let mut out: HashMap<String, Vec<Def>> = HashMap::new();
        let mut todo = vec![root];
        let mut seen = HashSet::new();
        while let Some(m) = todo.pop() {
            if !seen.insert(m) {
                continue;
            }
            let Module { scope, ref source, .. } = self.s.modules[m];
            for (name, all) in &source.scopes[scope].macros {
                for d in all.iter().filter(|d| d.exported) {
                    out.entry(name.clone()).or_default().push(defined(d, root, m));
                }
            }
            todo.extend(self.kids(m, true));
        }
        let out = Rc::new(out);
        self.s.exported.insert(root, Rc::clone(&out));
        out
    }

    /// Các bản khai của macro viết là `path` trong module `m`. Rỗng khi là macro của
    /// crate ngoài, hay không biết chắc là bản nào.
    fn macro_defs(&mut self, m: ModId, path: &str) -> Defs {
        let key = (m, path.to_string());
        if let Some(found) = self.s.named.get(&key) {
            return Rc::clone(found);
        }
        let mut steps = 64;
        let path = UsePath { path: path.to_string(), rooted: false, external: false };
        let all = self.macro_at(m, &path, &mut steps);
        // Một macro tới bằng hai đường (`#[macro_use]` và `use`) vẫn là một: khai triển cả
        // hai thì mỗi tầng lồng nhau nhân đôi.
        let mut found: Vec<Def> = Vec::new();
        for d in all {
            match found.iter().position(|f| Rc::ptr_eq(&f.def, &d.def)) {
                Some(at) => found[at].cond = self.s.conds.or(found[at].cond, d.cond),
                None => found.push(d),
            }
        }
        let found = Rc::new(found);
        self.s.named.insert(key, Rc::clone(&found));
        found
    }

    fn macro_at(&mut self, m: ModId, path: &UsePath, steps: &mut usize) -> Vec<Def> {
        let Some((dir, name)) = path.path.rsplit_once("::") else {
            return if path.rooted { Vec::new() } else { self.macro_named(m, &path.path, steps) };
        };
        let dir = UsePath { path: dir.to_string(), ..path.clone() };
        let ask = Asking { line: true, plain: true, from: m, ..OUTSIDE };
        let mut out = Vec::new();
        for way in self.follow(m, &dir, ALWAYS, ask) {
            if let To::Module(t) = way.to {
                out.extend(self.macro_in(t, name, m, steps));
            }
        }
        out
    }

    /// Macro gọi bằng tên trần trong `m`.
    fn macro_named(&mut self, m: ModId, name: &str, steps: &mut usize) -> Vec<Def> {
        if let Some(found) = self.macros(m).get(name) {
            return found.clone();
        }
        let Module { scope, ref source, .. } = self.s.modules[m];
        let source = Rc::clone(source);
        if let Some(found) = self.macro_used(m, &source, scope, name, steps) {
            return found;
        }
        let mut up = self.s.modules[m].parent;
        while let Some(at) = up {
            if let Some(found) = self.macros(at).get(name) {
                return found.clone();
            }
            up = self.s.modules[at].parent;
        }
        let found = self.macro_by_glob(m, name, m, steps);
        if found.is_empty() { self.macro_everywhere(m, name) } else { found }
    }

    /// Macro mà `#[macro_use] extern crate` ở gốc đưa vào cả crate.
    fn macro_everywhere(&mut self, m: ModId, name: &str) -> Vec<Def> {
        let root = self.s.modules[m].root;
        let source = Rc::clone(&self.s.modules[root].source);
        let mut out = Vec::new();
        for (krate, cond) in &source.macro_crates {
            let To::Module(t) = self.library(root, krate) else { continue };
            let cond = self.when(root, *cond);
            for d in self.exported(t).get(name).into_iter().flatten() {
                let cond = self.s.conds.and(cond, d.cond);
                out.push(Def { cond, ..d.clone() });
            }
        }
        out
    }

    /// Macro mà chữ `name` trong `m` chỉ tới theo thứ tự viết, không qua `use` nào.
    fn macro_written(&mut self, m: ModId, name: &str) -> Vec<Def> {
        let mut at = Some(m);
        while let Some(m) = at {
            if let Some(found) = self.macros(m).get(name) {
                return found.clone();
            }
            at = self.s.modules[m].parent;
        }
        Vec::new()
    }

    /// Macro mà một câu `use` ở phạm vi `scope` đặt tên là `name`; `None` khi không có câu nào.
    fn macro_used(&mut self, m: ModId, source: &RustFile, scope: usize, name: &str, steps: &mut usize) -> Option<Vec<Def>> {
        let mut out = None;
        for decl in source.scopes[scope].decls.get(name).into_iter().flatten() {
            let What::Use(path) = &decl.what else { continue };
            let all = out.get_or_insert_with(Vec::new);
            if *steps > 0 && !path.external {
                *steps -= 1;
                all.extend(self.macro_at(m, path, steps));
            }
        }
        out
    }

    fn macro_by_glob(&mut self, m: ModId, name: &str, viewer: ModId, steps: &mut usize) -> Vec<Def> {
        let ask = Asking { plain: true, ..OUTSIDE };
        let key = (name, hash(name));
        for glob in self.value(m, GLOBS, false, ask).iter() {
            if let To::Module(t) = glob.to
                && *steps > 0
                && self.sees(viewer, glob.seen_by)
                && self.may_have(t, key, false, true)
            {
                *steps -= 1;
                let found = self.macro_in(t, name, viewer, steps);
                if !found.is_empty() {
                    return found;
                }
            }
        }
        Vec::new()
    }

    /// Macro mà đường dẫn `t::name` chỉ tới, nhìn từ `viewer`.
    fn macro_in(&mut self, t: ModId, name: &str, viewer: ModId, steps: &mut usize) -> Vec<Def> {
        let Module { root, scope, ref source, .. } = self.s.modules[t];
        let source = Rc::clone(source);
        let public = source.scopes[scope].decls.get(name).into_iter().flatten().any(|d| d.seen.beyond());
        if (public || self.sees(viewer, Some(t)))
            && let Some(found) = self.macro_used(t, &source, scope, name, steps)
        {
            return found;
        }
        if root == t
            && let Some(found) = self.exported(root).get(name)
        {
            return found.clone();
        }
        self.macro_by_glob(t, name, viewer, steps)
    }

    /// Các bản khai của macro gọi ở `call`, có thể trong thân hàm.
    fn defs_at(&mut self, m: ModId, env: &Rc<Env>, call: &Call) -> Defs {
        let open = (env.up.is_none() && env.source.code.is_none()).then_some(call.open);
        let defs = self.all_defs_at(m, env, call);
        self.current(defs, m, open)
    }

    fn all_defs_at(&mut self, m: ModId, env: &Rc<Env>, call: &Call) -> Defs {
        if !call.path.contains("::") {
            let mut at = Some((Rc::clone(env), call.scope));
            while let Some((env, scope)) = at {
                let s = &env.source.scopes[scope];
                if s.module {
                    break;
                }
                let root = self.s.modules[m].root;
                if let Some(all) = s.macros.get(&call.path) {
                    return Rc::new(all.iter().map(|d| defined(d, root, m)).collect());
                }
                if let Some(found) = self.macro_used(m, &env.source, scope, &call.path, &mut 64) {
                    return Rc::new(found);
                }
                at = outward(&env, scope);
            }
        }
        self.macro_defs(m, &call.path)
    }

    // ---- Tên trong một module ----

    /// `outside`: chỉ những gì module ngoài `module` thấy được. Nhờ vậy `use …::*` riêng
    /// tư của các module không nối cả crate thành một vòng.
    fn value(&mut self, module: ModId, name: &str, outside: bool, ask: Asking) -> Rc<Vec<Binding>> {
        let table = &mut self.s.tables[usize::from(ask.plain)];
        let first = table.entries.len();
        let key = (module, Rc::from(name), outside);
        let at = match table.keys.get(&key) {
            Some(at) => *at,
            None => {
                let name = Rc::clone(&key.1);
                table.entries.push(Entry { module, name, outside, found: Rc::default(), users: Vec::new(), waiting: [true; 2] });
                table.keys.insert(key, first);
                table.queues.iter_mut().for_each(|q| q.push_back(first));
                first
            }
        };
        match ask.user {
            Some(user) => {
                if table.edges.insert((at, user)) {
                    table.entries[at].users.push(user);
                }
                Rc::clone(&table.entries[at].found)
            }
            None => {
                let whole = at < first || self.solve(ask.plain);
                let table = &mut self.s.tables[usize::from(ask.plain)];
                let found = Rc::clone(&table.entries[at].found);
                if !whole {
                    // Chưa giải xong thì không giữ, để câu hỏi sau không tùy câu này. Trừ danh
                    // sách `use …::*`: mọi tên đều cần nó, và luôn hỏi theo cùng một thứ tự.
                    let kept = first + usize::from(name == GLOBS);
                    if let Some(asked) = table.entries[first..kept].first_mut() {
                        asked.users.clear();
                        asked.waiting = [false; 2];
                    }
                    for e in table.entries.drain(kept..) {
                        table.keys.remove(&(e.module, e.name, e.outside));
                    }
                    table.edges.retain(|(a, b)| *a < kept && *b < kept);
                    table.queues.iter_mut().for_each(VecDeque::clear);
                }
                found
            }
        }
    }

    fn solve(&mut self, plain: bool) -> bool {
        let t = usize::from(plain);
        let mut left = match self.s.tables[t].unsolved {
            0..=MAX_UNSOLVED => MAX_TURNS,
            n if n <= MANY_UNSOLVED => FEW_TURNS,
            _ => LAST_TURNS,
        };
        loop {
            let [early, last] = &mut self.s.tables[t].queues;
            let (at, late) = match early.pop_front() {
                Some(at) => (at, false),
                None => match last.pop_front() {
                    Some(at) => (at, true),
                    None => return true,
                },
            };
            left -= 1;
            if left == 0 {
                self.s.cut_shared = true;
                self.s.tables[t].unsolved += 1;
                return false;
            }
            let entry = &mut self.s.tables[t].entries[at];
            entry.waiting[usize::from(late)] = false;
            let (module, name, outside, old) = (entry.module, Rc::clone(&entry.name), entry.outside, Rc::clone(&entry.found));
            let ask = Asking { line: true, user: Some(at), late, plain, from: module, ..OUTSIDE };
            let mut found = Vec::clone(&old);
            if &*name == GLOBS {
                let new = self.globs(module, ask);
                self.merge_globs(&mut found, new);
            } else {
                self.names(module, &name, outside, ask, &mut found);
            }
            if found == *old {
                continue;
            }
            let table = &mut self.s.tables[t];
            table.entries[at].found = Rc::new(found);
            for k in 0..table.entries[at].users.len() {
                let user = table.entries[at].users[k];
                for stage in usize::from(late)..2 {
                    if !std::mem::replace(&mut table.entries[user].waiting[stage], true) {
                        table.queues[stage].push_back(user);
                    }
                }
            }
        }
    }

    /// Các module mà `use …::*` trong `m` trỏ tới.
    fn globs(&mut self, m: ModId, ask: Asking) -> Vec<Binding> {
        let pieces = self.pieces(m, ask.plain);
        let mut out = Vec::new();
        for piece in &pieces.all {
            for glob in &piece.source.scopes[piece.scope].globs {
                let local = piece.written(glob.call, glob.cond, &mut self.s.conds);
                if local == NEVER {
                    continue;
                }
                let doubtful = glob.call.is_some_and(|c| piece.doubtful.contains(&c));
                let local = self.s.conds.and(piece.cond, local);
                let cond = self.when(m, local);
                for way in self.follow(m, &glob.target, cond, ask) {
                    let (to, guess) = match way.to {
                        To::Module(t) if t == m => continue,
                        To::Module(t) => (To::Module(t), way.guess || doubtful),
                        To::Crate(..) | To::Unsure(_) | To::Open | To::Made(_) => (To::Open, true),
                        To::Item(..) | To::Given(_) => continue,
                    };
                    let seen_by = self.seen_by(m, &glob.seen);
                    out.push(Binding { to, cond: way.cond, seen_by, glob: true, guess, unless: way.unless, late: way.late });
                }
            }
        }
        out
    }

    /// Một lượt tính: `name` trong `m` là gì, theo giá trị hiện có của các ô khác.
    fn names(&mut self, m: ModId, name: &str, outside: bool, ask: Asking, out: &mut Vec<Binding>) {
        let base = self.s.modules[m].cond;
        let pieces = self.pieces(m, ask.plain);
        // Tên khai tại chỗ che tên từ glob; hàm không che module.
        let (mut types, mut values) = (NEVER, NEVER);
        // Câu `use` thì chưa biết đưa vào module hay hàm.
        let mut used = NEVER;
        // `pub(crate) use crate::net;` đưa lại tên từ glob: chỉ còn ai thấy câu này mới thấy tên đó.
        let mut again: Option<(Cond, Option<ModId>)> = None;
        let mut made = NEVER;
        let mut open = false;
        for piece in &pieces.all {
            let scope = &piece.source.scopes[piece.scope];
            open |= scope.open;
            let decls = scope.decls.get(name).map_or(&[][..], Vec::as_slice);
            self.s.cut_shared |= decls.len() >= MAX_SAME;
            for decl in decls {
                let local = piece.written(decl.call, decl.cond, &mut self.s.conds);
                let local = self.s.conds.and(piece.cond, local);
                let cond = self.when(m, local);
                let hidden = outside && !decl.seen.beyond();
                let doubtful = decl.call.is_some_and(|c| piece.doubtful.contains(&c));
                if cond == NEVER || doubtful && hidden {
                    continue;
                }
                let own = matches!(&decl.what, What::Use(p) if self.names_own(m, name, p));
                if own && !doubtful {
                    again = Some((cond, self.seen_by(m, &decl.seen)));
                }
                if doubtful {
                    made = self.s.conds.or(made, cond);
                } else if own && hidden || !matches!(&decl.what, What::Use(p) if self.names_itself(m, name, p)) {
                    let covers = if matches!(decl.what, What::Value | What::Constant) { &mut values } else { &mut types };
                    *covers = self.s.conds.or(*covers, cond);
                    if matches!(decl.what, What::Use(_)) {
                        used = self.s.conds.or(used, cond);
                    }
                }
                if hidden {
                    continue;
                }
                let seen_by = self.seen_by(m, &decl.seen);
                let ways = match &decl.what {
                    What::Type => vec![Way::sure(To::Item(m, false), cond)],
                    What::Value | What::Constant => vec![Way::sure(To::Item(m, true), cond)],
                    What::Use(path) => self.follow(m, path, cond, Asking { own: Some(path), ..ask }),
                    _ => {
                        let found = self.declared(m, name, piece, decl);
                        if found.is_empty() {
                            // File do build sinh ra, hay nằm ngoài repo.
                            vec![Way::guess(To::Item(m, false), cond)]
                        } else {
                            found.into_iter().map(|(to, cond)| Way::sure(To::Module(to), cond)).collect()
                        }
                    }
                };
                for Way { to, cond, guess, unless, late } in ways {
                    self.merge(out, Binding { to, cond, seen_by, glob: false, guess: guess || doubtful, unless, late });
                }
            }
        }
        let (types, values) = (self.s.conds.not(types), self.s.conds.not(values));
        let has_globs = pieces.all.iter().any(|p| p.source.scopes[p.scope].globs.iter().any(|g| g.seen.beyond() || !outside));
        let globs = if has_globs { self.value(m, GLOBS, false, ask) } else { Rc::default() };
        let key = (name, hash(name));
        for glob in globs.iter() {
            if outside && glob.seen_by == Some(m) {
                continue;
            }
            match glob.to {
                To::Module(t) => {
                    let c = &self.s.carriers[usize::from(ask.plain)];
                    if c.echoes.get(&t) == Some(&m) && !c.named.contains(&(key.1, t)) {
                        continue;
                    }
                    let beyond = !self.sees(m, Some(t));
                    if !self.may_have(t, key, beyond, ask.plain)
                        || used == NEVER && self.s.conds.and(glob.cond, types) == NEVER && self.s.conds.and(glob.cond, values) == NEVER
                    {
                        continue;
                    }
                    for b in self.value(t, name, beyond, ask).iter() {
                        // Đã có đích này ở điều kiện rộng bằng thế thì khỏi tính: nhiều module
                        // `pub use crate::*` thì câu nào cũng dẫn về cùng một chỗ.
                        let seen_by = self.narrower(glob.seen_by, b.seen_by);
                        let guess = b.guess || glob.guess;
                        let late = b.late || glob.late;
                        let unless = b.unless.clone().or_else(|| glob.unless.clone());
                        let known = |o: &Binding| {
                            o.cond == b.cond && o.glob && o.to == b.to && o.seen_by == seen_by && o.guess == guess && o.unless == unless && o.late <= late
                        };
                        if !self.sees(m, b.seen_by) || out.iter().any(known) {
                            continue;
                        }
                        let whole = self.s.conds.and(glob.cond, b.cond);
                        let seen_by = match again {
                            Some((when, seen)) if self.s.conds.and(whole, when) == whole => self.narrower(seen, seen_by),
                            _ => seen_by,
                        };
                        let free = if matches!(b.to, To::Item(_, true)) { values } else { types };
                        let cond = self.s.conds.and(whole, free);
                        self.merge(out, Binding { to: b.to.clone(), cond, seen_by, glob: true, guess, unless: unless.clone(), late });
                        if ask.late && unless.is_none() && !matches!(b.to, To::Item(_, true)) && !b.to.is_vague() {
                            let cond = self.s.conds.and(whole, used);
                            if cond != NEVER {
                                // Ô mà điều kiện hỏi tới phải có, dù câu hỏi là từ ngoài `m`.
                                self.value(m, name, false, ask);
                                let crates = !self.called(m, name);
                                let unless = Some(Unless { module: m, name: name.into(), outside: false, values: false, written: Some(crates) });
                                self.merge(out, Binding { to: b.to.clone(), cond, seen_by, glob: true, guess, unless, late: true });
                            }
                        }
                    }
                }
                To::Open => {
                    let cond = self.s.conds.and(glob.cond, types);
                    self.merge(out, Binding { to: To::Open, cond, ..glob.clone() });
                }
                _ => {}
            }
        }
        let named = pieces.unread_names.get(name).copied().unwrap_or(NEVER);
        let named = self.when(m, named);
        let made = self.s.conds.or(made, named);
        let made = self.s.conds.and(made, types);
        let vague = |to: To, cond: Cond| Binding { to, cond, seen_by: None, glob: false, guess: true, unless: None, late: false };
        if made != NEVER {
            self.merge(out, vague(To::Made(true), made));
        } else if pieces.words.may_make(name) {
            self.merge(out, vague(To::Made(false), base));
        }
        if open {
            self.merge(out, vague(To::Open, base));
        }
        // Tên không rõ từ đâu ra thì thường là module cùng tên ở gốc crate.
        if made != NEVER || open {
            let root = self.s.modules[m].root;
            if root == m {
                if let Some(to) = self.unlisted(m, name, ask.plain) {
                    self.merge(out, vague(To::Module(to), base));
                }
            } else {
                for b in self.value(root, name, false, ask).iter() {
                    if matches!(b.to, To::Module(_)) {
                        let cond = self.s.conds.and(base, b.cond);
                        self.merge(out, Binding { late: b.late, unless: b.unless.clone(), ..vague(b.to.clone(), cond) });
                    }
                }
            }
        }
    }

    /// File của `m` có gọi `name!` hay `name(…)` không. Không gọi thì câu `use gói::name` chỉ
    /// còn nghĩa khi `name` là module: hàm hay macro nhập vào mà không gọi là nhập thừa.
    fn called(&mut self, m: ModId, name: &str) -> bool {
        let file = Rc::clone(&self.s.modules[m].file);
        self.tokens_of(&file).calls(name)
    }

    fn merge(&mut self, out: &mut Vec<Binding>, new: Binding) {
        if new.cond == NEVER {
            return;
        }
        let same = |b: &&mut Binding| {
            b.to == new.to && b.seen_by == new.seen_by && b.glob == new.glob && b.guess == new.guess && b.unless == new.unless
        };
        if let Some(old) = out.iter_mut().find(same) {
            old.cond = self.s.conds.or(old.cond, new.cond);
            old.late &= new.late;
        } else if out.len() < MAX_WAYS {
            out.push(new);
        } else {
            self.s.cut_shared = true;
        }
    }

    /// Như [`Self::merge`], cho danh sách `use …::*` dài bao nhiêu cũng được.
    fn merge_globs(&mut self, out: &mut Vec<Binding>, new: Vec<Binding>) {
        let key = |b: &Binding| (if let To::Module(t) = b.to { Some(t) } else { None }, b.seen_by, b.guess, b.late);
        let mut at: HashMap<_, usize> = out.iter().enumerate().map(|(k, b)| (key(b), k)).collect();
        for b in new.into_iter().filter(|b| b.cond != NEVER) {
            match at.entry(key(&b)) {
                std::collections::hash_map::Entry::Occupied(old) => {
                    let old = &mut out[*old.get()];
                    old.cond = self.s.conds.or(old.cond, b.cond);
                }
                std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert(out.len());
                    out.push(b);
                }
            }
        }
    }

    /// Module mà chỉ nó và các module trong nó thấy được thứ khai ở `m`.
    fn seen_by(&self, m: ModId, seen: &Seen) -> Option<ModId> {
        let Module { root, parent, .. } = self.s.modules[m];
        match seen {
            Seen::All => None,
            Seen::Here => Some(m),
            Seen::Parent => Some(parent.unwrap_or(root)),
            Seen::Crate => Some(root),
            Seen::In(path) => {
                // `crate::a::b` phải là một module bọc ngoài `m`.
                let mut at = Some(m);
                let depth = path.split("::").filter(|s| !matches!(*s, "crate" | "self")).count();
                let mut up = Vec::new();
                while let Some(m) = at {
                    up.push(m);
                    at = self.s.modules[m].parent;
                }
                match path.starts_with("super") {
                    true => up.get(depth).copied().or(Some(root)),
                    false => up.len().checked_sub(depth + 1).map_or(Some(root), |k| Some(up[k])),
                }
            }
        }
    }

    /// Phạm vi thấy được sau khi qua cả hai chỗ.
    fn narrower(&self, a: Option<ModId>, b: Option<ModId>) -> Option<ModId> {
        match (a, b) {
            (Some(x), Some(_)) if self.sees(x, b) => a,
            (Some(_), None) => a,
            _ => b,
        }
    }

    /// `use net::{self}`: đặt lại chính cái tên mà đoạn đầu của nó phải tra. Hay
    /// `pub use crate::m::net;` viết ngay trong `m`: đưa lại một tên tới từ glob.
    fn names_itself(&self, m: ModId, name: &str, path: &UsePath) -> bool {
        self.names_own(m, name, path)
            || !path.external
            && !path.rooted
            && path.path.split("::").next() == Some(name)
            && (self.s.modules[m].root == m || !self.r.edition_2015(&self.root_file(m)))
    }

    /// `path` là `crate::…::m::name`, `self::name` hay `super::m::name`, viết trong `m`.
    fn names_own(&self, m: ModId, name: &str, path: &UsePath) -> bool {
        let Some((parent, last)) = path.path.rsplit_once("::") else { return false };
        if path.external || last != name {
            return false;
        }
        let mut segments = parent.split("::").peekable();
        let mut at = match segments.next() {
            Some("crate") => self.s.modules[m].root,
            Some("self") => m,
            Some("super") => self.s.modules[m].parent.unwrap_or(m),
            _ => return false,
        };
        while segments.next_if_eq(&"super").is_some() {
            at = self.s.modules[at].parent.unwrap_or(at);
        }
        let mut below = m;
        for segment in segments.collect::<Vec<_>>().into_iter().rev() {
            let Module { name, parent: Some(up), .. } = &self.s.modules[below] else { return false };
            if **name != *segment {
                return false;
            }
            below = *up;
        }
        below == at
    }

    /// Như [`Self::value`]; hỏi từ ngoài thì đã giải xong, nên bỏ các đích chỉ tính khi
    /// không thấy một tên mà rốt cuộc có thấy.
    fn bindings(&mut self, m: ModId, name: &str, outside: bool, ask: Asking) -> Vec<Binding> {
        let mut found = Rc::unwrap_or_clone(self.value(m, name, outside, ask));
        if ask.user.is_none() && found.iter().any(|b| b.unless.is_some()) {
            let gone: Vec<bool> = found.iter().map(|b| b.unless.as_ref().is_some_and(|u| self.filled(u, ask.plain, &mut Vec::new()))).collect();
            let other = found.iter().zip(&gone).any(|(b, gone)| !gone && !b.to.is_vague());
            let mut gone = gone.into_iter();
            // Đích phỏng đoán thì chỉ bỏ khi còn đích khác; tên bị che thì luôn bỏ.
            found.retain(|b| !(gone.next().unwrap_or(false) && (other || b.unless.as_ref().is_some_and(|u| u.written.is_some()))));
        }
        if ask.user.is_none() && found.len() > 1 {
            // `pub use a::f;` che hàm `f` tới từ `pub use b::*;`. Lúc đang giải chưa biết `a::f`
            // là hàm hay module, nên chỉ bỏ được ở đây.
            let value = |b: &Binding| matches!(b.to, To::Item(_, true));
            let named: Vec<_> = found.iter().filter(|b| value(b) && !b.glob && !b.guess && b.unless.is_none()).map(|b| (b.seen_by, b.cond)).collect();
            // Hỏi từ trong `m` thì thấy cả tên riêng của nó.
            let sees = |seen: Option<ModId>| seen.is_none() || !outside && seen == Some(m);
            for b in found.iter_mut().filter(|b| value(b) && b.glob) {
                for &(_, cond) in named.iter().filter(|(seen, _)| sees(*seen) || *seen == b.seen_by) {
                    let free = self.s.conds.not(cond);
                    b.cond = self.s.conds.and(b.cond, free);
                }
            }
            found.retain(|b| b.cond != NEVER);
        }
        found
    }

    /// Có thấy tên trong `u` không, theo nghiệm đã có.
    fn filled(&self, u: &Unless, plain: bool, passed: &mut Vec<usize>) -> bool {
        const MAX_CHAIN: usize = 32;
        let table = &self.s.tables[usize::from(plain)];
        let Some(&at) = table.keys.get(&(u.module, Rc::clone(&u.name), u.outside)) else { return false };
        if passed.len() >= MAX_CHAIN || passed.contains(&at) {
            return false;
        }
        passed.push(at);
        table.entries[at].found.iter().any(|b| {
            !b.to.is_vague()
                && (u.values || !matches!(b.to, To::Item(_, true)))
                && u.written.is_none_or(|crates| !b.glob && (crates || !matches!(b.to, To::Crate(_, Part::Lower))))
                && !b.unless.as_ref().is_some_and(|u| self.filled(u, plain, passed))
        })
    }

    fn sees(&self, viewer: ModId, seen_by: Option<ModId>) -> bool {
        let Some(owner) = seen_by else { return true };
        let mut at = Some(viewer);
        while let Some(m) = at {
            if m == owner {
                return true;
            }
            at = self.s.modules[m].parent;
        }
        false
    }

    // ---- Đường dẫn ----

    /// Đích của một đường dẫn viết ở tầng module.
    fn follow(&mut self, m: ModId, path: &UsePath, cond: Cond, ask: Asking) -> Vec<Way> {
        let (first, rest) = path.path.split_once("::").unwrap_or((&path.path, ""));
        let start = match self.fixed(m, path, first, cond, ask.line) {
            Ok(ways) => ways,
            Err(from) => self.lookup(from, first, cond, Asking { own: ask.own.filter(|_| from == m), ..ask }),
        };
        self.walk(start, rest, ask, false)
    }

    /// Đoạn đầu có nghĩa cố định: `crate`, `self`, `super`, `::a`. Không thì trả về module
    /// phải tra nó: edition 2015 tính `use a::b` và `::a::b` từ gốc crate.
    fn fixed(&mut self, m: ModId, path: &UsePath, first: &str, cond: Cond, line: bool) -> Result<Vec<Way>, ModId> {
        let root = self.s.modules[m].root;
        let to = match first {
            _ if path.external => return Ok(self.external(m, first, cond)),
            "crate" => root,
            "self" => m,
            "super" => self.s.modules[m].parent.unwrap_or(m),
            _ => {
                let file = self.root_file(m);
                return match (line || path.rooted) && self.r.edition_2015(&file) {
                    true => Err(root),
                    false if path.rooted => Ok(self.external(m, first, cond)),
                    false => Err(m),
                };
            }
        };
        Ok(vec![Way::sure(To::Module(to), cond)])
    }

    /// `extern crate a as name;` ở gốc crate thêm `name` vào mọi module: `(a, khi nào)`.
    fn renamed(&mut self, root: ModId, name: &str) -> Vec<(String, Cond)> {
        let source = Rc::clone(&self.s.modules[root].source);
        let decls = source.scopes[0].decls.get(name).into_iter().flatten();
        let found = decls.filter_map(|d| match &d.what {
            What::Use(p) if p.external => Some((p.path.clone(), self.when(root, d.cond))),
            _ => None,
        });
        found.collect()
    }

    /// Các crate mà mã trong `m` gọi là `name`.
    fn external(&mut self, m: ModId, name: &str, cond: Cond) -> Vec<Way> {
        let root = self.s.modules[m].root;
        let mut out = Vec::new();
        let mut rest = cond;
        for (real, when) in self.renamed(root, name) {
            let cond = self.s.conds.and(cond, when);
            if cond != NEVER {
                out.push(Way::sure(self.library(root, &real), cond));
            }
            let not = self.s.conds.not(when);
            rest = self.s.conds.and(rest, not);
        }
        if out.is_empty() || rest != NEVER && self.r.names_crate(&self.root_file(m), name) {
            out.push(Way::sure(self.library(root, name), rest));
        }
        out
    }

    /// Crate `name`: trong repo thì là gốc của nó.
    fn library(&mut self, root: ModId, name: &str) -> To {
        let name = name.trim_start_matches("r#");
        if name == "self" {
            return To::Module(root);
        }
        let file = self.root_file(root);
        let lib = self.r.sibling(&file, name).and_then(|c| {
            let roots = self.r.package_roots(dir_of(&c.src));
            roots.iter().find(|r| r.lib).map(|r| r.file.clone())
        });
        match lib {
            Some(lib) if *lib == *file => To::Module(root),
            Some(lib) => {
                let to = self.root(&lib, true);
                if !self.s.carriers[0].listed.contains(&to) {
                    self.s.unlisted.push(to);
                }
                To::Module(to)
            }
            None => To::Crate(name.into(), Part::Whole),
        }
    }

    /// Các điều kiện mà `m` khai tên `name` bằng một thứ có thể đứng trước `::`.
    fn covered(&mut self, m: ModId, name: &str, ask: Asking) -> Cond {
        let pieces = self.pieces(m, ask.plain);
        let mut covered = NEVER;
        for piece in &pieces.all {
            for decl in piece.source.scopes[piece.scope].decls.get(name).into_iter().flatten() {
                // `use log::log;` tự đặt tên `log`: đoạn đầu vẫn là crate.
                let itself = matches!(&decl.what, What::Use(p) if Some(p) == ask.own || !p.external && p.path.split("::").next() == Some(name));
                let itself = itself || matches!(&decl.what, What::Use(p) if self.names_own(m, name, p));
                let gone = decl.call.is_some_and(|c| piece.doubtful.contains(&c));
                if !itself && !gone && !matches!(decl.what, What::Value | What::Constant) {
                    let local = piece.written(decl.call, decl.cond, &mut self.s.conds);
                    let local = self.s.conds.and(piece.cond, local);
                    let when = self.when(m, local);
                    covered = self.s.conds.or(covered, when);
                }
            }
        }
        covered
    }

    /// Đoạn đầu là một cái tên: tra trong module, rồi tới các crate.
    fn lookup(&mut self, m: ModId, name: &str, cond: Cond, ask: Asking) -> Vec<Way> {
        let root = self.s.modules[m].root;
        let file = self.root_file(m);
        // Trong chính thư viện `parser` thì `parser::X` không phải là crate `parser`.
        let known = !self.renamed(root, name).is_empty()
            || self.r.names_crate(&file, name) && !matches!(self.library(root, name), To::Module(t) if t == root);
        let found = self.bindings(m, name, false, ask);
        let mut out = Vec::new();
        let mut taken = NEVER;
        let mut made = false;
        let mut open = false;
        let mut real = false;
        let solving = ask.user.is_some();
        // Từ edition 2018, tên từ glob trùng tên crate trong câu `use` là mơ hồ, rustc từ chối.
        let vies = ask.line && known && !self.r.edition_2015(&file);
        let mut only_items = !found.is_empty();
        // `use libc::*; use {termios as termios2, TCGETS as TCGETS2};`.
        let alone = ask.own.is_some_and(|p| !p.path.contains("::"));
        for b in found {
            // `use test_strategy::proptest;` có thể là macro: nó không che crate `proptest`.
            let item = matches!(b.to, To::Item(..) | To::Crate(_, Part::Lower));
            only_items &= item;
            let item = item && name.starts_with(char::is_lowercase);
            if matches!(b.to, To::Item(_, true)) || ask.line && known && (item || b.to.is_vague()) {
                continue;
            }
            let cond = self.s.conds.and(cond, b.cond);
            if cond == NEVER {
                continue;
            }
            // Đang giải thì chỉ xét thứ đã giải xong ở chặng đầu.
            let settled = !solving || !b.late;
            real |= settled && !b.to.is_vague();
            match b.to {
                To::Open => open |= !ask.line || alone,
                To::Made(exact) => made |= exact || !known,
                // rustc từ chối câu này vì mơ hồ: tính cả hai.
                _ if vies && b.glob => {}
                _ if !b.guess && settled => taken = self.s.conds.or(taken, b.cond),
                _ => {}
            }
            out.push(Way { to: b.to, cond, guess: b.guess, unless: b.unless, late: b.late });
        }
        // `pub(crate) use bail;` sau `macro_rules! bail`.
        if alone && ask.own.is_some_and(|p| !p.external && !p.rooted) {
            for d in self.macro_written(m, name) {
                let cond = self.s.conds.and(cond, d.cond);
                if cond != NEVER {
                    real = true;
                    out.push(Way::sure(To::Item(d.at, true), cond));
                }
            }
        }
        if !ask.late {
            return out;
        }
        let mut covered = self.covered(m, name, ask);
        // Hỏi từ ngoài thì mọi ô đã giải xong: biết tên này chỉ là hàm hay kiểu.
        if ask.user.is_none() && only_items && (ask.line && known || out.is_empty()) {
            covered = NEVER;
        }
        let globbed = covered == NEVER;
        if !vies {
            covered = self.s.conds.or(covered, taken);
        }
        let rest = self.s.conds.not(covered);
        let rest = self.s.conds.and(cond, rest);
        if rest == NEVER {
            return out;
        }
        let unless = ask.user.map(|_| Unless { module: m, name: name.into(), outside: false, values: false, written: None });
        let guess = |way: Way| Way { guess: true, unless: unless.clone(), ..way };
        let unsure = Way { late: solving, ..Way::sure(To::Unsure(name.into()), rest) };
        let alone = Way { unless: unless.clone(), ..unsure.clone() };
        let outer = self.external(m, name, rest).into_iter().map(|way| Way { late: solving, ..way });
        // `#[cfg(test)] extern crate std;`: ở cấu hình nào thì `std` cũng chỉ là crate đó.
        let itself = !out.is_empty() && out.iter().all(|w| matches!(&w.to, To::Crate(c, _) if **c == *name));
        if known {
            if ask.line || covered == NEVER || itself || self.stands_in(covered, cond, name) {
                if made { out.push(unsure) } else { out.extend(outer) }
            } else if self.off(rest, name) {
            } else if !globbed {
                out.push(unsure);
            } else {
                out.extend(outer);
            }
        } else if covered != NEVER && self.off(rest, name) {
        } else if covered != NEVER {
            // Không gói nào trong `Cargo.toml` nhắc tới tên này: ở cấu hình còn lại thì mã không
            // biên dịch được, trừ khi bản có tên chỉ là bản thay.
            let instead = self.stands_in(covered, cond, name);
            if instead && self.r.near_crate(&file, name) {
                out.extend(outer);
            } else if instead || ask.line && self.r.hints_crate(&file, name) {
                out.push(unsure);
            }
        } else if made && !real {
            out.push(alone);
        } else if open && !real {
            if self.r.near_crate(&file, name) {
                out.extend(outer.map(guess));
            } else {
                out.push(alone);
            }
        } else if !real {
            out.extend(outer.map(guess));
        }
        out
    }

    /// Tên có ở điều kiện `covered` chỉ là bản thay cho crate `name`: khi thử nghiệm, hay khi
    /// không bật feature của crate đó. Mã viết ở điều kiện `cond`, mà `cond` cũng đòi thử
    /// nghiệm thì tên đó không thay cho gì.
    fn stands_in(&mut self, covered: Cond, cond: Cond, name: &str) -> bool {
        let known = |key: &str, value: &str| {
            let word = if key == "feature" { feature(value) } else { key };
            if names_test(word) { Some(false) } else { (key == "feature" && mentions(word, name)).then_some(true) }
        };
        self.s.conds.given(covered, cond, known) == NEVER
    }

    /// Ở điều kiện `cond` thì feature của crate `name` tắt, nên không có crate đó.
    fn off(&mut self, cond: Cond, name: &str) -> bool {
        let known = |key: &str, value: &str| (key == "feature" && mentions(feature(value), name)).then_some(true);
        self.s.conds.given(cond, ALWAYS, known) == NEVER
    }

    /// Đi tiếp các đoạn `rest`. `report`: đây là đích để báo, không phải để đi tiếp.
    fn walk(&mut self, mut ways: Vec<Way>, rest: &str, ask: Asking, report: bool) -> Vec<Way> {
        let mut segments = rest.split("::").filter(|s| !s.is_empty()).peekable();
        while let Some(segment) = segments.next() {
            let last = segments.peek().is_none();
            let mut next: Vec<Way> = Vec::new();
            for way in ways {
                match way.to {
                    To::Module(m) if segment == "super" => {
                        let up = self.s.modules[m].parent.unwrap_or(m);
                        next.push(Way { to: To::Module(up), ..way });
                    }
                    To::Module(_) if segment == "self" => next.push(way),
                    To::Module(m) => self.step(m, segment, last, report, &way, ask, &mut next),
                    To::Crate(name, _) => {
                        let part = if segment.starts_with(char::is_uppercase) { Part::Upper } else { Part::Lower };
                        next.push(Way { to: To::Crate(name, part), ..way });
                    }
                    _ => next.push(way),
                }
                if next.len() >= MAX_WAYS {
                    self.s.cut_shared = true;
                    break;
                }
            }
            ways = next;
        }
        ways
    }

    #[allow(clippy::too_many_arguments)]
    fn step(&mut self, m: ModId, segment: &str, last: bool, report: bool, way: &Way, ask: Asking, next: &mut Vec<Way>) {
        // Thứ mà module này đưa lại từ chỗ khác thì đích là chính module này; ở gốc crate
        // thì là nơi khai, không thì `lib.rs` thành chỗ rửa phụ thuộc.
        let root = self.s.modules[m].root;
        let own = if ask.through { &self.s.modules[ask.from].file } else { &self.s.modules[root].file };
        let front = ![own, &self.s.modules[root].file].contains(&&self.s.modules[m].file);
        let outside = !self.sees(ask.from, Some(m));
        if last && report && ask.space == Space::Macro {
            let defs = self.macro_in(m, segment, ask.from, &mut 64);
            for d in &defs {
                let cond = self.s.conds.and(way.cond, d.cond);
                next.push(Way { to: To::Item(if front { m } else { d.at }, true), cond, ..way.clone() });
            }
            if !defs.is_empty() {
                return;
            }
        }
        let all = self.bindings(m, segment, outside, ask);
        // `crate::config()`: hàm `config`, dù có `mod config`.
        let called = last && report && ask.space == Space::Call && all.iter().any(|b| matches!(b.to, To::Item(_, true)));
        let mut found = false;
        for b in all {
            if !last && matches!(b.to, To::Item(_, true)) || b.to.is_vague() || called && matches!(b.to, To::Module(_)) {
                continue;
            }
            let cond = self.s.conds.and(way.cond, b.cond);
            if cond == NEVER {
                continue;
            }
            // `mod sqrt; pub use sqrt::sqrt;`: nơi khai là `sqrt.rs`, cùng đường dẫn.
            let child = |t: ModId| self.s.modules[t].parent == Some(m) && *self.s.modules[t].name == *segment;
            let to = match b.to {
                To::Item(t, _) if child(t) => b.to,
                To::Item(_, value) if front => To::Item(m, value),
                To::Crate(_, Part::Upper) if front => To::Item(m, false),
                To::Crate(_, Part::Lower) if front && last => To::Item(m, false),
                to => to,
            };
            let guess = way.guess || b.guess;
            let unless = way.unless.clone().or(b.unless);
            let late = way.late || b.late;
            // `crate::k::net::x` với `pub use crate::net;` trong `k.rs`: cả `k` lẫn `net::x`.
            let passed = match to {
                To::Module(t) => front && report && self.s.modules[t].parent != Some(m),
                To::Crate(..) => front && report,
                _ => false,
            };
            found = true;
            for to in passed.then_some(To::Item(m, false)).into_iter().chain((!passed || !last).then_some(to)) {
                let new = Way { to, cond, guess, unless: unless.clone(), late };
                if !next.contains(&new) {
                    next.push(new);
                }
            }
        }
        let solving = ask.user.is_some();
        if found && !solving || !ask.late {
            return;
        }
        let unless = || Unless { module: m, name: segment.into(), outside, values: last, written: None };
        let unless = way.unless.clone().or_else(|| solving.then(unless));
        let guess = way.guess || solving;
        let mut add = |to: To, cond: Cond| next.push(Way { to, cond, guess, unless: unless.clone(), late: solving });
        // `foo::gen!` với `#[macro_export] macro_rules! gen` ở một file khác của `foo`.
        if last && m == root {
            let mut found = false;
            for d in self.exported(root).get(segment).into_iter().flatten() {
                let when = self.when(d.at, d.cond);
                let cond = self.s.conds.and(way.cond, when);
                if cond != NEVER {
                    found = true;
                    add(To::Item(d.at, true), cond);
                }
            }
            for home in if found || solving { Vec::new() } else { self.variant_homes(m, segment, ask.from) } {
                found = true;
                add(To::Item(home, false), way.cond);
            }
            if found {
                return;
            }
        }
        // Không thấy thì đích là module đã tới được.
        let to = self.unlisted(m, segment, ask.plain).map_or(To::Item(m, false), To::Module);
        add(to, way.cond);
    }

    /// Các module có một `enum` mà `m` đưa mọi biến thể vào, và file có viết chữ `name`.
    fn variant_homes(&mut self, m: ModId, name: &str, from: ModId) -> Vec<ModId> {
        let mut out = Vec::new();
        if !name.starts_with(char::is_uppercase) {
            return out;
        }
        let pieces = self.pieces(m, false);
        for glob in pieces.all.iter().flat_map(|p| &p.source.scopes[p.scope].variants) {
            if !glob.seen.beyond() && !self.sees(from, Some(m)) {
                continue;
            }
            for way in self.follow(m, &glob.target, ALWAYS, Asking { line: true, from: m, ..OUTSIDE }) {
                let To::Item(t, _) = way.to else { continue };
                let file = Rc::clone(&self.s.modules[t].file);
                if t != m && !out.contains(&t) && self.tokens_of(&file).toks.iter().any(|t| matches!(&t.tok, Tok::Word(w) if w == name)) {
                    out.push(t);
                }
            }
        }
        out
    }

    // ---- Phụ thuộc của một file ----

    fn deps(&mut self, file: &str) -> Vec<Dependency> {
        self.s.file_walks = FILE_WALKS;
        self.s.cut = false;
        let source = self.source(file);
        // Một file là hàng chục nghìn module (`cfg_attr(…, path)` nối nhau) thì xét mỗi đường
        // dẫn ở từng module là treo.
        const MAX_VIEWS: usize = 200_000;
        const ALL_VIEWS: usize = 2_000_000;
        let mut modules = self.modules_of(file);
        let each = (source.refs.len() + source.calls.len()).max(1);
        let views = if self.s.views > ALL_VIEWS { MAX_VIEWS / 10 } else { MAX_VIEWS };
        let most = (views / each).max(1);
        if modules.len() > 1 {
            self.s.views += each * modules.len().min(most);
        }
        if modules.len() > most {
            modules.truncate(most);
            self.s.cut = true;
        }
        let env = Rc::new(Env { source: Rc::clone(&source), up: None, cond: ALWAYS });
        let mut out = Vec::new();
        let mut seen: HashMap<String, Vec<Resolved>> = HashMap::new();
        let mut aliases: HashMap<(usize, String), Vec<Resolved>> = HashMap::new();
        let mut used_targets: HashSet<Resolved> = HashSet::new();
        // Cùng đường dẫn, cùng chỗ đứng thì cùng đích.
        let mut same: HashMap<_, Vec<Resolved>> = HashMap::new();
        // `super::…` trong thân macro tính từ chỗ gọi nó, nên là của file này khi nó tự gọi.
        let own = |r: &PathRef| {
            let Some(name) = r.body_of.as_deref().filter(|_| relative(&r.target)) else { return true };
            let calls = source.scopes.iter().flat_map(|s| &s.calls).chain(&source.calls);
            calls.into_iter().any(|c| c.path.rsplit("::").next() == Some(name))
        };
        for used in [true, false] {
            for r in source.refs.iter().filter(|r| (r.written != Written::Direct) == used && own(r)) {
                let live = self.live(&modules, r.cond);
                let key = (used, r.space, r.scope, r.cond, &r.target);
                let mut targets = match same.get(&key) {
                    Some(found) => Vec::clone(found),
                    None => {
                        let mut ways = Vec::new();
                        for &m in &live {
                            ways.extend(self.targets(m, &env, r, false));
                        }
                        let found = self.settle(ways, file);
                        same.insert(key, found.clone());
                        found
                    }
                };
                let spec = shown(&env, r);
                if used {
                    used_targets.extend(targets.iter().cloned());
                    seen.entry(format!("::{}", spec.trim_start_matches("::"))).or_default().extend(targets.iter().cloned());
                } else if targets == [Resolved::Internal] {
                    // `super::X` với `X` tới từ `use crate::*` của chính file này.
                    let mut ways = Vec::new();
                    for &m in &live {
                        ways.extend(self.targets(m, &env, r, true));
                    }
                    let mut beyond = self.settle(ways, file);
                    beyond.retain(|t| *t != Resolved::Internal && !used_targets.contains(t));
                    if !beyond.is_empty() {
                        targets = beyond;
                    }
                }
                if !used {
                    let seen = seen.entry(spec.clone()).or_default();
                    if !targets.is_empty() && targets.iter().all(|t| seen.contains(t)) {
                        continue;
                    }
                    seen.extend(targets.iter().cloned());
                }
                // `use Color::*;` sau `use crate::style::Color;`.
                let through = !used || r.target.path.starts_with(char::is_uppercase);
                let known = if through { self.through_use(&live, &env, r, file, &mut aliases) } else { Vec::new() };
                let told = !targets.is_empty() && targets.iter().all(|t| known.contains(t));
                out.push(Dependency::new(r.line, spec, targets, told));
            }
        }
        self.through_globs(&modules, &env, file, &used_targets, &mut out);
        self.s.used = used_targets;
        self.glued(&modules, &env, file, &mut out);
        if self.s.cut || self.s.cut_shared {
            out.push(Dependency::new(1, "(quá nhiều tên, nhiều nhánh để lần hết)".to_string(), vec![Resolved::Cut], false));
        }
        for d in &mut out {
            if d.import.spec.contains("r#") {
                d.import.spec = d.import.spec.replace("r#", "");
            }
        }
        out.sort_by_key(|d| d.import.line);
        out
    }

    /// Trong các module của một file, những module mà mã viết ở điều kiện `cond` có mặt. Không
    /// module nào thì trả về tất cả: mã đó vẫn được báo.
    fn live(&mut self, modules: &[ModId], cond: Cond) -> Vec<ModId> {
        let live: Vec<ModId> = modules.iter().copied().filter(|m| self.when(*m, cond) != NEVER).collect();
        if live.is_empty() { modules.to_vec() } else { live }
    }

    /// Các đích mà câu `use` đặt tên cho đoạn đầu của `r` đã báo.
    fn through_use(
        &mut self,
        modules: &[ModId],
        env: &Rc<Env>,
        r: &PathRef,
        file: &str,
        known: &mut HashMap<(usize, String), Vec<Resolved>>,
    ) -> Vec<Resolved> {
        let first = r.target.path.split("::").next().unwrap_or("");
        let mut at = (!r.target.rooted).then_some(r.scope);
        while let Some(scope) = at {
            let s = &env.source.scopes[scope];
            if let Some(decls) = s.decls.get(first) {
                if decls.iter().any(|d| matches!(&d.what, What::Use(p) if *p == r.target)) {
                    return Vec::new();
                }
                let key = (scope, first.to_string());
                if let Some(found) = known.get(&key) {
                    return found.clone();
                }
                let mut ways = Vec::new();
                for decl in decls {
                    let What::Use(path) = &decl.what else { continue };
                    for &m in modules {
                        let use_line = PathRef { target: path.clone(), written: Written::Use, scope, cond: decl.cond, ..r.clone() };
                        ways.extend(self.targets(m, env, &use_line, false));
                    }
                }
                let found = self.settle(ways, file);
                known.insert(key, found.clone());
                return found;
            }
            at = s.outer.filter(|_| !s.module);
        }
        Vec::new()
    }

    /// `use crate::*;` rồi `T::new()` với `pub use net::T;` ở `lib.rs`: như viết `use crate::T;`,
    /// nên là phụ thuộc tới `net.rs`. Chỉ thêm đích mà chưa câu `use` nào của file nói tới.
    fn through_globs(&mut self, modules: &[ModId], env: &Rc<Env>, file: &str, used: &HashSet<Resolved>, out: &mut Vec<Dependency>) {
        let source = Rc::clone(&env.source);
        // Câu glob: phạm vi, đích, điều kiện, và khối thấy nó khi nó nằm trong thân hàm. Hàng
        // nghìn hàm cùng `use crate::*` thì mỗi hàm xét phần của mình, không xét lại cả file.
        type InBlock = Option<(usize, usize)>;
        let mut globs: Vec<(usize, &UsePath, Cond, InBlock)> = Vec::new();
        let has = source.refs.iter().any(|r| r.written == Written::Glob);
        if !has {
            return;
        }
        let code = self.tokens_of(file);
        let mut binds: HashMap<String, Vec<Rc<MacroDef>>> = HashMap::new();
        if let Some(&m) = modules.first() {
            let called = |w: &[Token]| matches!(&w[1].tok, Tok::Punct('!')) && matches!(&w[2].tok, Tok::Punct('(' | '[' | '{'));
            let mut asked = HashSet::new();
            for w in code.toks.windows(3).filter(|w| called(w)) {
                if let Tok::Word(name) = &w[0].tok
                    && !rustmacro::is_plain(name)
                    && asked.insert(name)
                {
                    let defs = self.macro_defs(m, name);
                    let found: Vec<_> = defs.iter().filter(|d| d.def.sets_variables()).map(|d| Rc::clone(&d.def)).collect();
                    if !found.is_empty() {
                        binds.insert(name.clone(), found);
                    }
                }
            }
        }
        let names = bare_names(&code.toks, &binds);
        let mut met = HashSet::new();
        for r in source.refs.iter().filter(|r| r.written == Written::Glob) {
            let block = names.blocks.get(&r.at).copied();
            // Glob trong `wrap! { … }` ở tầng module là của module.
            let mut at = r.scope;
            while block.is_none() && !source.scopes[at].module && let Some(outer) = source.scopes[at].outer {
                at = outer;
            }
            let scope = &source.scopes[at];
            if block.is_none() && !scope.module || !met.insert((Rc::clone(&scope.inline), &r.target, r.cond, block)) {
                continue;
            }
            globs.push((at, &r.target, r.cond, block));
        }
        // Khối nằm trong một khối đã có đúng câu glob đó thì khối ngoài đã xét cả rồi.
        globs.sort_by_key(|g| g.3);
        let inner: HashSet<usize> = names.all.iter().filter_map(|b| b.only).collect();
        let mut reach: HashMap<(&Vec<String>, &UsePath, Cond), usize> = HashMap::new();
        globs.retain(|&(at, glob, cond, block)| {
            let Some((open, close)) = block else { return true };
            let end = reach.entry((&*source.scopes[at].inline, glob, cond)).or_default();
            let new = open >= *end || inner.contains(&open);
            *end = close.max(*end);
            new
        });
        // `use Kind::*` trong thân hàm che tên từ glob ở ngoài. Câu trong cùng chứa mỗi tên, và
        // câu bọc ngoài của từng câu.
        const MAX_NESTED_GLOBS: usize = 32;
        let last = |r: &PathRef| r.target.path.rsplit("::").next().unwrap_or_default().to_string();
        let mut kinds: Vec<(usize, usize, &PathRef)> = Vec::new();
        for r in source.refs.iter().filter(|r| r.written == Written::Glob && last(r).starts_with(char::is_uppercase)) {
            kinds.extend(names.blocks.get(&r.at).map(|(open, close)| (*open, *close, r)));
        }
        kinds.sort_by_key(|k| (k.0, k.2.at));
        let mut outer: Vec<Option<usize>> = Vec::new();
        let mut within: HashMap<usize, usize> = HashMap::new();
        let mut stack: Vec<usize> = Vec::new();
        for b in if kinds.is_empty() { &[][..] } else { &names.all[..] } {
            while outer.len() < kinds.len() && kinds[outer.len()].0 < b.at {
                let k = outer.len();
                while stack.last().is_some_and(|o| kinds[*o].1 <= kinds[k].0) {
                    stack.pop();
                }
                outer.push(stack.last().copied());
                stack.push(k);
            }
            while stack.last().is_some_and(|o| kinds[*o].1 <= b.at) {
                stack.pop();
            }
            within.extend(stack.last().map(|k| (b.at, *k)));
        }
        let mut brought: HashMap<usize, HashSet<String>> = HashMap::new();
        let mut by_module: HashMap<&Vec<String>, Vec<&Bare>> = HashMap::new();
        let mut first = HashSet::new();
        for b in names.all.iter().filter(|b| b.only.is_none()) {
            let inside = &*names.modules[b.module];
            if first.insert((inside, b.name, b.kind, source.cond_at(b.at), within.get(&b.at))) {
                by_module.entry(inside).or_default().push(b);
            }
        }
        let file_itself = Resolved::Path(file.to_string());
        let mut told: HashSet<(usize, Resolved)> = HashSet::new();
        let mut left = MAX_BARE;
        for (scope, glob, cond, block) in globs {
            // Module không phải gốc crate thì chính nó là đích, và câu `use` đã nói tới nó. Trừ
            // `mod tests { use super::*; }`: `super` là chính file này, nên phải xem tên nó có là từ đâu.
            let mut from: Vec<(ModId, ModId, Cond)> = Vec::new();
            for m in self.live(modules, cond) {
                let r = PathRef::new(glob.clone(), Written::Glob, 0, scope, cond);
                for way in self.targets(m, env, &r, false) {
                    let To::Module(t) = way.to else { continue };
                    let Module { root, file: ref at, .. } = self.s.modules[t];
                    if !way.guess && (self.s.modules[root].file == *at || **at == *file) && !from.contains(&(m, t, way.cond)) {
                        from.push((m, t, way.cond));
                    }
                }
            }
            if from.is_empty() {
                continue;
            }
            let inline = &*source.scopes[scope].inline;
            let mut here: Vec<&Bare> = match block {
                Some((open, close)) => {
                    let start = names.all.partition_point(|b| b.at < open);
                    names.all[start..].iter().take_while(|b| b.at < close).take(left).filter(|b| *names.modules[b.module] == *inline).collect()
                }
                None => by_module.get(inline).cloned().unwrap_or_default(),
            };
            if let Some((open, _)) = block {
                let mut first = HashSet::new();
                here.retain(|b| b.only.is_none_or(|only| only <= open));
                here.retain(|b| first.insert((b.name, b.kind, source.cond_at(b.at), within.get(&b.at))));
            }
            left = left.saturating_sub(here.len() * from.len());
            if left == 0 {
                self.s.cut = true;
                return;
            }
            for &Bare { at, name, line, module, kind, .. } in here {
                let site = source.cond_at(at);
                let mut ways = Vec::new();
                let mut inner = within.get(&at).copied();
                let mut hidden = false;
                // Lồng sâu quá thì thà báo thừa.
                for _ in 0..MAX_NESTED_GLOBS {
                    let Some(k) = inner.filter(|k| !hidden && block.is_none_or(|(open, _)| kinds[*k].0 > open)) else { break };
                    let r = kinds[k].2;
                    if let std::collections::hash_map::Entry::Vacant(place) = brought.entry(k) {
                        // Chỉ che khi biết đúng enum nào; không biết thì báo cả hai.
                        let mut found: HashSet<String> = HashSet::new();
                        // `enum L { … }` khai ngay trong thân hàm.
                        let mut at = (!r.target.path.contains("::")).then(|| (Rc::clone(env), r.scope));
                        while let Some((env, scope)) = at {
                            let s = &env.source.scopes[scope];
                            if s.module {
                                break;
                            }
                            if let Some(names) = s.enums.get(&r.target.path) {
                                found.extend(names.iter().filter(|n| !s.fielded.contains(*n)).cloned());
                                break;
                            }
                            at = outward(&env, scope);
                        }
                        for &m in modules {
                            for way in self.targets(m, env, r, false) {
                                let To::Item(t, _) = way.to else { continue };
                                for p in &self.pieces(t, false).all {
                                    let s = &p.source.scopes[p.scope];
                                    let names = s.enums.get(&last(r)).into_iter().flatten();
                                    found.extend(names.filter(|n| !s.fielded.contains(*n)).cloned());
                                }
                            }
                        }
                        if matches!(&*r.target.path, "std::cmp::Ordering" | "core::cmp::Ordering") {
                            found.extend(["Less", "Equal", "Greater"].map(String::from));
                        }
                        place.insert(found);
                    }
                    let when = source.cond_at(r.at);
                    hidden = (when == ALWAYS || when == site) && (r.cond == ALWAYS || r.cond == site) && brought[&k].contains(name);
                    inner = outer[k];
                }
                if hidden && !matches!(kind, Kind::Macro | Kind::Attribute) {
                    continue;
                }
                for &(m, t, cond) in &from {
                    let inside = self.enclosing(m, env, scope);
                    let mut found = self.given_by(t, inside, name, kind);
                    if found.is_empty() {
                        continue;
                    }
                    let place = self.when(m, site);
                    // Mã ở nhánh không bao giờ có vẫn được báo.
                    let here = if place == NEVER { cond } else { self.s.conds.and(cond, place) };
                    if kind == Kind::Macro && block.is_none() {
                        let Module { scope, ref source, .. } = self.s.modules[inside];
                        let source = Rc::clone(source);
                        if self.macro_used(inside, &source, scope, name, &mut 64).is_some_and(|d| !d.is_empty()) {
                            continue;
                        }
                    }
                    // Tên khai hay nhập đích danh ở module này che tên từ glob của nó: hàm che
                    // hàm, kiểu che kiểu.
                    let own = match block.is_none() && self.declares(inside, name) {
                        true => self.bindings(inside, name, false, OUTSIDE),
                        false => Vec::new(),
                    };
                    // `use uuid::Uuid;` không che biến thể `Uuid(…)`: kiểu viết `HoaThường` ở gói ngoài
                    // hiếm khi là một giá trị. Tên khác, như `swap`, `MAX`, thì là giá trị.
                    let typed = name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase);
                    let mut made: Vec<bool> = Vec::new();
                    for b in &own {
                        made.push(match b.to {
                            To::Item(at, false) if !names.types.contains(&(module, name)) => {
                                self.has_constructor(at, name, inside).unwrap_or(!typed)
                            }
                            To::Item(_, false) => false,
                            _ => !typed,
                        });
                    }
                    for (way, spaces) in &mut found {
                        let mut free = here;
                        for (own, &made) in own.iter().zip(&made).filter(|(b, _)| !b.glob && !b.to.is_vague()) {
                            let covers = match own.to {
                                To::Crate(..) if !matches!(kind, Kind::Macro | Kind::Attribute) => kind.covered(*spaces, (true, made)),
                                To::Crate(..) | To::Unsure(_) => true,
                                _ if matches!(kind, Kind::Macro | Kind::Attribute) => false,
                                To::Module(_) => kind.covered(*spaces, (true, false)),
                                // `struct T;` là cả kiểu lẫn giá trị, `struct T { … }` thì không.
                                To::Item(_, false) => kind.covered(*spaces, (true, made)),
                                _ => kind.covered(*spaces, (false, true)),
                            };
                            if covers {
                                let rest = self.s.conds.not(own.cond);
                                free = self.s.conds.and(free, rest);
                            }
                        }
                        way.cond = self.s.conds.and(way.cond, free);
                    }
                    ways.extend(found.into_iter().map(|f| f.0).filter(|w| w.cond != NEVER));
                }
                let mut targets = self.settle(ways, file);
                targets.retain(|t| {
                    let known = matches!(t, Resolved::Path(_) | Resolved::Package(_));
                    known && *t != file_itself && !used.contains(t) && told.insert((line, t.clone()))
                });
                if !targets.is_empty() {
                    out.push(Dependency::new(line, format!("{}::*::{name}", glob.path), targets, false));
                }
            }
        }
    }

    fn declares(&mut self, m: ModId, name: &str) -> bool {
        self.pieces(m, false).all.iter().any(|p| p.source.scopes[p.scope].decls.contains_key(name))
    }

    /// Đích của `name`, viết trần theo cách `kind` ở `inside`, khi nó tới từ glob của `t`.
    fn given_by(&mut self, t: ModId, inside: ModId, name: &str, kind: Kind) -> Vec<(Way, Spaces)> {
        if kind == Kind::Macro {
            let defs = self.macro_in(t, name, inside, &mut 64);
            if !defs.is_empty() {
                return defs.iter().map(|d| (Way::sure(To::Item(d.at, true), d.cond), (false, true))).collect();
            }
        }
        let beyond = !self.sees(inside, Some(t));
        if !self.may_have(t, (name, hash(name)), beyond, false) {
            return self.variants_of(t, inside, name, kind).into_iter().map(|v| (Way::sure(To::Item(v.at, true), v.cond), v.spaces)).collect();
        }
        // Rust tra kiểu và giá trị ở hai không gian tên riêng: đích, viết đích danh hay từ glob, và
        // nó là kiểu, là giá trị. `struct Red;`, `struct Red(u8);` là cả hai.
        let mut found: Vec<(Way, bool, Spaces)> = Vec::new();
        // Kiểu ở gói ngoài, hay chưa thấy chỗ khai: không biết có là giá trị không, nên không che gì.
        let mut unsure: HashSet<usize> = HashSet::new();
        for b in self.bindings(t, name, beyond, OUTSIDE) {
            let fits = match b.to {
                // `net` đứng một mình không gọi tới module `net`: đó là biến hay chữ trong macro.
                To::Module(_) | To::Crate(_, Part::Whole) => matches!(kind, Kind::Type | Kind::Unvalued),
                // Macro thủ tục luôn ở một crate khác; hàm trong crate này thì không phải nó.
                To::Item(at, _) => !matches!(kind, Kind::Macro | Kind::Attribute) || self.s.modules[at].root != self.s.modules[inside].root,
                _ => true,
            };
            let sure = !b.guess || matches!(kind, Kind::Macro | Kind::Attribute);
            if fits && sure && !b.to.is_vague() && self.sees(inside, b.seen_by) {
                let spaces = match b.to {
                    To::Item(_, true) => (false, true),
                    To::Item(at, false) if kind.meets((false, true)) => {
                        let made = self.has_constructor(at, name, inside);
                        if made.is_none() {
                            unsure.insert(found.len());
                        }
                        (true, made.unwrap_or(true))
                    }
                    To::Item(_, false) => (true, false),
                    _ => {
                        unsure.insert(found.len());
                        (true, true)
                    }
                };
                found.push((Way::sure(b.to, b.cond), !b.glob && b.cond == self.s.modules[t].cond, spaces));
            }
        }
        let meets = |spaces: Spaces| kind.meets(spaces);
        // `enum E { Call(Call) }`: `Call(c)` là biến thể, dù gốc crate còn có kiểu `Call`.
        let certain = |k: usize, f: &(Way, bool, Spaces)| (f.2.0, f.2.1 && !unsure.contains(&k));
        let taken = found.iter().enumerate().any(|(k, f)| if kind == Kind::Literal { f.2.0 } else { certain(k, f).1 });
        // Đã có giá trị rồi thì chỉ còn kể biến thể mà chính `t` đưa lại đích danh.
        let variants = match taken && !self.used_names(t).contains(&hash(name)) {
            true => Vec::new(),
            false => self.variants_of(t, inside, name, kind),
        };
        if kind == Kind::Value && !taken && variants.iter().any(|v| v.spaces.1) {
            // `Uuid(u)` là biến thể, dù gốc crate còn đưa lại `uuid::Uuid`.
            for (_, _, spaces) in found.iter_mut().filter(|f| !matches!(f.0.to, To::Item(..))) {
                spaces.1 = false;
            }
        }
        for v in variants {
            if v.named || !taken {
                found.push((Way::sure(To::Item(v.at, true), v.cond), v.named, v.spaces));
            }
        }
        // Tên viết đích danh che tên tới từ glob, ở từng không gian.
        let named = found.iter().enumerate().filter(|(_, f)| f.1).map(|(k, f)| certain(k, f));
        let named = named.fold((false, false), |n, f| (n.0 || f.0, n.1 || f.1));
        for f in found.iter_mut().filter(|f| !f.1) {
            f.2 = (f.2.0 && !named.0, f.2.1 && !named.1);
        }
        found.retain(|f| f.2 != (false, false));
        if kind == Kind::Constant {
            let constant = self.is_constant(t, name);
            found.retain(|f| matches!(f.0.to, To::Item(..)) && (constant || f.2 == (true, true)));
        }
        // Gốc crate đưa lại cả `struct stat` lẫn `fn stat`: chỗ viết cho biết là cái nào.
        if matches!(kind, Kind::Untyped | Kind::Unvalued) || found.iter().any(|f| meets(f.2)) {
            let strict = matches!(kind, Kind::Untyped | Kind::Unvalued);
            found.retain(|f| meets(f.2) || !strict && f.2.1 && !matches!(f.0.to, To::Item(..)));
        }
        found.into_iter().map(|f| (f.0, f.2)).collect()
    }

    /// `name` khai ở `at` là `struct S;` hay `struct S(u8);` mà `inside` dựng được. `None`: không
    /// thấy kiểu nào tên đó ở `at`, vd. nó được đổi tên.
    fn has_constructor(&mut self, at: ModId, name: &str, inside: ModId) -> Option<bool> {
        let within = self.sees(inside, Some(at));
        let key = (at, hash(name), within);
        if let Some(found) = self.s.constructors.get(&key) {
            return *found;
        }
        let mut found = None;
        for s in self.pieces(at, false).all.iter().map(|p| &p.source.scopes[p.scope]) {
            if s.decls.get(name).is_some_and(|all| all.iter().any(|d| matches!(d.what, What::Type))) {
                let made = !s.plain.contains(name) && (within || !s.closed.contains(name));
                found = Some(found.unwrap_or(false) || made);
            }
        }
        self.s.constructors.insert(key, found);
        found
    }

    /// `name` trong `m` là một `const`, kể cả qua `use a::low as hi` và `use …::*`. Phải xét quá
    /// nhiều chỗ thì coi là có.
    fn is_constant(&mut self, m: ModId, name: &str) -> bool {
        const MAX_PLACES: usize = 20_000;
        let start = (m, name.to_string());
        if let Some(found) = self.s.constants.get(&start) {
            return *found;
        }
        let mut met = HashSet::from([start.clone()]);
        let mut todo = vec![start.clone()];
        let mut found = false;
        while let Some((m, name)) = todo.pop() {
            if met.len() > MAX_PLACES || self.s.constants.get(&(m, name.clone())) == Some(&true) {
                found = true;
                break;
            }
            let pieces = self.pieces(m, false);
            let decls: Vec<&Decl> = pieces.all.iter().filter_map(|p| p.source.scopes[p.scope].decls.get(&name)).flatten().collect();
            if decls.iter().any(|d| matches!(d.what, What::Constant)) {
                found = true;
                break;
            }
            let mut next = Vec::new();
            for d in &decls {
                let What::Use(p) = &d.what else { continue };
                let (from, old) = p.path.rsplit_once("::").unwrap_or(("self", &p.path));
                let from = UsePath { path: from.to_string(), ..p.clone() };
                for way in self.follow(m, &from, ALWAYS, Asking { line: true, from: m, ..OUTSIDE }) {
                    if let To::Module(t) = way.to {
                        next.push((t, old.to_string()));
                    }
                }
            }
            if decls.is_empty() {
                for glob in self.value(m, GLOBS, false, OUTSIDE).iter() {
                    let To::Module(t) = glob.to else { continue };
                    if self.may_have(t, (&name, hash(&name)), true, false) {
                        next.push((t, name.clone()));
                    }
                }
            }
            todo.extend(next.into_iter().filter(|n| met.insert(n.clone())));
        }
        if found {
            self.s.constants.insert(start, true);
        } else {
            // Mọi chỗ tới được từ đây đều không phải.
            self.s.constants.extend(met.into_iter().map(|k| (k, false)));
        }
        found
    }

    /// Biến thể `name` mà `t` có nhờ `use E::*`, viết ở chính nó hay ở module nó lấy glob, kể cả
    /// khi được đưa lại đích danh: `pub use a::Red;`.
    fn variants_of(&mut self, t: ModId, inside: ModId, name: &str, kind: Kind) -> Vec<Variant> {
        const MAX_STEPS: usize = 256;
        // Biến thể không đứng được ở chỗ của một kiểu.
        if !matches!(kind, Kind::Value | Kind::Either | Kind::Untyped | Kind::Literal | Kind::Constant) {
            return Vec::new();
        }
        // Hầu hết tên không phải biến thể của ai: nhớ lại để khỏi đi hết các module lần nữa.
        let key = (t, hash(name));
        if self.s.no_variant.contains(&key) {
            return Vec::new();
        }
        let have = self.variants(t);
        if !have.all.contains_key(name) && !have.through.iter().any(|(m, ..)| self.used_names(*m).contains(&key.1)) {
            self.s.no_variant.insert(key);
            return Vec::new();
        }
        // Không bỏ qua gì vì `inside` không thấy.
        let mut whole = true;
        let mut out: Vec<Variant> = Vec::new();
        let mut met: HashSet<(ModId, String, Cond)> = HashSet::from([(t, name.to_string(), ALWAYS)]);
        // Module, ai hỏi nó, tên ở đó, điều kiện, ai thấy, có phải đích danh từ `t`.
        let mut todo = vec![(t, inside, name.to_string(), ALWAYS, None, false)];
        while let Some((m, asks, name, cond, seen_by, named)) = todo.pop() {
            let have = self.variants(m);
            for v in have.all.get(&name).into_iter().flatten() {
                if !self.sees(asks, v.seen_by) {
                    whole = false;
                    continue;
                }
                let cond = self.s.conds.and(cond, v.cond);
                let new = Variant { cond, seen_by: self.narrower(v.seen_by, seen_by), named, ..v.clone() };
                if cond != NEVER && !out.contains(&new) {
                    out.push(new);
                }
            }
            for u in self.renamed_in(m, &have, &name).iter() {
                if !self.sees(asks, u.seen_by) || met.len() >= MAX_STEPS {
                    whole = false;
                    continue;
                }
                let (from, old) = u.path.path.rsplit_once("::").unwrap_or(("self", &u.path.path));
                let from = UsePath { path: from.to_string(), ..u.path.clone() };
                let cond = self.s.conds.and(cond, u.cond);
                let named = named || m == t && u.written == t && u.cond == self.s.modules[t].cond;
                for way in self.follow(u.written, &from, cond, Asking { line: true, from: u.written, ..OUTSIDE }) {
                    let To::Module(next) = way.to else { continue };
                    if way.cond != NEVER && met.insert((next, old.to_string(), way.cond)) {
                        todo.push((next, u.written, old.to_string(), way.cond, self.narrower(u.seen_by, seen_by), named));
                    }
                }
            }
        }
        if out.is_empty() && whole {
            self.s.no_variant.insert(key);
        }
        out
    }

    /// Các tên mà `m` có nhờ một câu `use a::b`.
    fn used_names(&mut self, m: ModId) -> Rc<HashSet<u64>> {
        if let Some(found) = self.s.used_names.get(&m) {
            return Rc::clone(found);
        }
        let mut names = HashSet::new();
        for p in &self.pieces(m, false).all {
            let decls = p.source.scopes[p.scope].decls.iter();
            names.extend(decls.filter(|(_, all)| all.iter().any(|d| matches!(d.what, What::Use(_)))).map(|(name, _)| hash(name)));
        }
        let names = Rc::new(names);
        self.s.used_names.insert(m, Rc::clone(&names));
        names
    }

    /// Các câu `pub use a::Red;` cho `t` cái tên `name`, viết ở nó hay ở module nó lấy glob.
    fn renamed_in(&mut self, t: ModId, have: &Variants, name: &str) -> Rc<Vec<Renamed>> {
        let key = hash(name);
        if let Some(found) = self.s.renamed.get(&(t, key)) {
            return Rc::clone(found);
        }
        let mut out = Vec::new();
        for &(m, cond, seen_by) in &have.through {
            if !self.used_names(m).contains(&key) {
                continue;
            }
            for piece in &self.pieces(m, false).all {
                for d in piece.source.scopes[piece.scope].decls.get(name).into_iter().flatten() {
                    let What::Use(path) = &d.what else { continue };
                    let own = self.seen_by(m, &d.seen);
                    if path.external || !path.path.contains("::") || m != t && !self.sees(t, own) {
                        continue;
                    }
                    let local = piece.written(d.call, d.cond, &mut self.s.conds);
                    let local = self.s.conds.and(piece.cond, local);
                    let local = self.when(m, local);
                    let local = self.s.conds.and(cond, local);
                    if local != NEVER {
                        out.push(Renamed { written: m, path: path.clone(), cond: local, seen_by: self.narrower(own, seen_by) });
                    }
                }
            }
        }
        let out = Rc::new(out);
        self.s.renamed.insert((t, key), Rc::clone(&out));
        out
    }

    /// Biến thể của `enum` tên `last` khai ở `at`. `use e::E as K; pub use K::*;`: không thấy `K`
    /// thì lấy mọi enum ở đó.
    fn enum_variants(&mut self, at: ModId, last: &str) -> Vec<String> {
        let home = self.pieces(at, false);
        let enums = || home.all.iter().map(|p| &p.source.scopes[p.scope].enums);
        let named: Vec<String> = enums().filter_map(|e| e.get(last)).flatten().cloned().collect();
        if named.is_empty() { enums().flat_map(|e| e.values()).flatten().cloned().collect() } else { named }
    }

    fn variants(&mut self, t: ModId) -> Rc<Variants> {
        const MAX_MODULES: usize = 10_000;
        if let Some(found) = self.s.variants.get(&t) {
            return Rc::clone(found);
        }
        let mut out = Variants::default();
        // Cùng một module mà tới ở `cfg` khác, hay ai thấy khác, thì là một lượt khác.
        let mut met: HashSet<(ModId, Cond, Option<ModId>)> = HashSet::from([(t, ALWAYS, None)]);
        let mut todo = vec![(t, ALWAYS, None)];
        while let Some((m, cond, seen_by)) = todo.pop() {
            out.through.push((m, cond, seen_by));
            let pieces = self.pieces(m, false);
            for piece in &pieces.all {
                for glob in &piece.source.scopes[piece.scope].variants {
                    let own = self.seen_by(m, &glob.seen);
                    // Module khác thì không thấy `use E::*` riêng của `m`.
                    if m != t && !self.sees(t, own) {
                        continue;
                    }
                    let own = self.narrower(own, seen_by);
                    let local = piece.written(glob.call, glob.cond, &mut self.s.conds);
                    let local = self.s.conds.and(piece.cond, local);
                    let local = self.when(m, local);
                    let local = self.s.conds.and(cond, local);
                    if local == NEVER {
                        continue;
                    }
                    let last = glob.target.path.rsplit("::").next().unwrap_or_default();
                    for way in self.follow(m, &glob.target, local, Asking { line: true, from: m, ..OUTSIDE }) {
                        let To::Item(at, _) = way.to else { continue };
                        let home = self.pieces(at, false);
                        for name in self.enum_variants(at, last) {
                            // Thứ khai ở `m` che biến thể cùng tên, ở đúng không gian của nó.
                            let own_decls = || pieces.all.iter().filter_map(|p| p.source.scopes[p.scope].decls.get(&name)).flatten();
                            let own_type = own_decls().any(|d| d.cond == ALWAYS && matches!(d.what, What::Type));
                            let own_value = own_decls().any(|d| d.cond == ALWAYS && matches!(d.what, What::Value | What::Constant))
                                || own_type && self.has_constructor(m, &name, t) == Some(true);
                            let fielded = home.all.iter().any(|p| p.source.scopes[p.scope].fielded.contains(&name));
                            let spaces = (!own_type, !own_value && !fielded);
                            let new = Variant { at, cond: way.cond, seen_by: own, named: false, spaces };
                            let to = out.all.entry(name).or_default();
                            if spaces != (false, false) && !to.contains(&new) {
                                to.push(new);
                            }
                        }
                    }
                }
            }
            for glob in self.value(m, GLOBS, false, OUTSIDE).iter() {
                let To::Module(next) = glob.to else { continue };
                if glob.guess || m != t && !self.sees(t, glob.seen_by) || met.len() >= MAX_MODULES {
                    continue;
                }
                let cond = self.s.conds.and(cond, glob.cond);
                let next = (next, cond, self.narrower(glob.seen_by, seen_by));
                if cond != NEVER && met.insert(next) {
                    todo.push(next);
                }
            }
        }
        let out = Rc::new(out);
        self.s.variants.insert(t, Rc::clone(&out));
        out
    }

    /// Đường dẫn mà macro trong repo ghép từ tham số của lời gọi: `g!(redis)` với
    /// `$n::open()` trong thân `g!`. Tham số nằm ở file này, nên đó là phụ thuộc của nó.
    fn glued(&mut self, modules: &[ModId], env: &Rc<Env>, file: &str, out: &mut Vec<Dependency>) {
        const MAX_MADE: usize = 4096;
        let mut found: Vec<(usize, String, Vec<Way>)> = Vec::new();
        let mut fuel = macro_fuel(env.source.size).min(MACRO_FUEL - self.s.macro_spent);
        let full = fuel;
        let inside: Vec<usize> = (0..env.source.scopes.len()).filter(|s| env.source.scopes[*s].module).collect();
        for &m in modules {
            for &scope in &inside {
                let at = self.enclosing(m, env, scope);
                let pieces = self.pieces(at, false);
                for made in &pieces.glued {
                    let calls = &made.source.scopes[0].calls;
                    let replaced = made.piece.into_iter().flat_map(|p| pieces.all[p].replaced.keys());
                    let opened = replaced.map(|&k| calls[k].open).collect();
                    let env = Rc::new(Env { source: Rc::clone(&made.source), up: None, cond: made.cond });
                    self.glued_in(at, &env, 1, made.line, opened, &mut fuel, &mut found);
                }
                for call in &pieces.unread {
                    self.unread_heads(at, env, call, &mut found);
                }
            }
            self.s.unread_to = 0;
            for call in &env.source.calls {
                self.glued_call(m, env, call, 0, 0, &mut fuel, &mut found);
            }
            if found.len() > MAX_MADE {
                break;
            }
        }
        self.s.macro_spent += full - fuel;
        let mut told: HashSet<(usize, Resolved)> = HashSet::new();
        for d in out.iter().filter(|d| !d.told) {
            told.extend(d.targets.iter().map(|t| (d.import.line, t.clone())));
        }
        // Cùng một chữ, ở mỗi crate một đích: xét chung.
        let mut first: HashMap<(usize, String), usize> = HashMap::new();
        for at in 0..found.len() {
            let to = *first.entry((found[at].0, found[at].1.clone())).or_insert(at);
            if to != at {
                let ways = std::mem::take(&mut found[at].2);
                found[to].2.extend(ways);
            }
        }
        for (line, spec, ways) in found {
            let targets = self.settle(ways, file);
            let targets: Vec<_> = targets.into_iter().filter(|t| told.insert((line, t.clone()))).collect();
            if !targets.is_empty() {
                out.push(Dependency::new(line, spec, targets, false));
            }
        }
    }

    /// Mọi thứ mà một phần khai triển viết ra từ tham số, và nếu `line` khác 0 thì cả
    /// `super::…` trong thân macro, tính cho lời gọi ở dòng đó. `opened`: ngoặc mở của các lời
    /// gọi trong đó đã được khai triển; thứ viết trong chúng thì lấy ở phần khai triển.
    #[allow(clippy::too_many_arguments)]
    fn glued_in(
        &mut self,
        m: ModId,
        env: &Rc<Env>,
        depth: usize,
        line: usize,
        mut opened: Vec<usize>,
        fuel: &mut usize,
        out: &mut Vec<(usize, String, Vec<Way>)>,
    ) {
        // Sâu hơn thì rustc cũng từ chối (`recursion_limit`).
        const MAX_DEEP: usize = 128;
        for call in env.source.calls.iter().filter(|_| depth < MAX_DEEP) {
            if self.glued_call(m, env, call, depth, line, fuel, out) {
                opened.push(call.open);
            }
        }
        let code = self.tokens(m, &env.source);
        let opened: Vec<_> = opened.into_iter().map(|open| open..code.end(open)).collect();
        let counts = |r: &PathRef| r.line > 0 || line > 0 && relative(&r.target);
        for r in env.source.refs.iter().filter(|r| counts(r) && r.target.path.contains("::")) {
            if opened.iter().any(|call| call.contains(&r.at)) {
                continue;
            }
            let mut ways = self.targets(m, env, r, false);
            // `g!(e, X)` mà `e` là chính file này, còn `X` tới từ `use …::*` của nó.
            let own = |map: &Self, w: &Way| matches!(w.to, To::Module(t) | To::Item(t, _) if map.s.modules[t].file == map.s.modules[m].file);
            if !ways.is_empty() && ways.iter().all(|w| own(self, w)) {
                let mut beyond = self.targets(m, env, r, true);
                beyond.retain(|w| !own(self, w) && !self.settle(vec![w.clone()], "").iter().any(|t| self.s.used.contains(t)));
                if !beyond.is_empty() {
                    ways = beyond;
                }
            }
            out.push((if r.line > 0 { r.line } else { line }, shown(env, r), ways));
        }
    }

    /// Lời gọi đã được khai triển hay không.
    #[allow(clippy::too_many_arguments)]
    fn glued_call(&mut self, m: ModId, env: &Rc<Env>, call: &Call, depth: usize, line: usize, fuel: &mut usize, out: &mut Vec<(usize, String, Vec<Way>)>) -> bool {
        let at = self.enclosing(m, env, call.scope);
        let defs = self.defs_at(at, env, call);
        let apart = |map: &Self, d: &Def| if depth > 0 { line > 0 } else { map.relative_elsewhere(m, d) };
        if !defs.iter().any(|d| depth > 0 || d.def.glues || apart(self, d)) {
            return false;
        }
        let code = self.tokens(m, &env.source);
        let args = code.arguments(call.open);
        // Chỉ macro nhận một chữ của lời gọi mới ghép được gì từ nó.
        if depth > 0 && line == 0 && args.iter().all(|t| t.line == 0) {
            return false;
        }
        let mut read = false;
        for d in defs.iter() {
            let apart = apart(self, d);
            if depth == 0 && !d.def.glues && !apart {
                continue;
            }
            let line = if depth == 0 && apart { code.toks.get(call.open).map_or(0, |t| t.line) } else { line };
            let made = if args.len() > MAX_ARGS { None } else { self.read_expansion(at, d, args, fuel, true) };
            match made {
                Some(source) => {
                    read = true;
                    let cond = self.s.conds.and(env.cond, call.cond);
                    let cond = self.s.conds.and(cond, d.cond);
                    let env = Rc::new(Env { source, up: Some((Rc::clone(env), call.scope)), cond });
                    self.glued_in(m, &env, depth + 1, line, Vec::new(), fuel, out);
                }
                None => self.unread_heads(m, env, call, out),
            }
        }
        read
    }

    /// Tham số của một lời gọi không khai triển được: chữ nào là crate đã khai thì không
    /// biết macro có dùng nó không.
    fn unread_heads(&mut self, m: ModId, env: &Rc<Env>, call: &Call, out: &mut Vec<(usize, String, Vec<Way>)>) {
        const MAX_HEADS: usize = 1024;
        const MAX_PREFIXES: usize = 16;
        let code = self.tokens(m, &env.source);
        let args = code.arguments(call.open);
        // `g!(g!(g!(…)))`: lời gọi ngoài đã báo mọi chữ trong nó.
        if env.source.code.is_none() && env.up.is_none() {
            if code.end(call.open) <= self.s.unread_to {
                return;
            }
            self.s.unread_to = code.end(call.open);
        }
        let at = self.enclosing(m, env, call.scope);
        let defs = self.defs_at(at, env, call);
        let line = code.toks.get(call.open).map_or(0, |t| t.line);
        // Lời gọi viết trong thân một macro khác: tham số là `$x`, chưa có gì để đoán.
        let template = args.iter().any(|t| matches!(&t.tok, Tok::Word(w) if w.starts_with('$')) || t.tok == Tok::Punct('$'));
        // `super::x::f` trong thân một macro khai ở file khác: của chỗ gọi, dù tham số là gì.
        let written: Vec<(Def, Rc<RustFile>)> = defs
            .iter()
            .filter(|d| line > 0 && !template && self.relative_elsewhere(m, d))
            .map(|d| (d.clone(), Rc::clone(&self.s.modules[d.at].source)))
            .collect();
        for (d, source) in written {
            let name = call.path.rsplit("::").next();
            for r in source.refs.iter().filter(|r| r.body_of.as_deref() == name && relative(&r.target)) {
                // `super::$n::f`: tên phía sau xét ở dưới, cùng các tiền tố.
                if r.target.path.contains('$') || r.target.path.split("::").all(|s| matches!(s, "self" | "super")) {
                    continue;
                }
                let r = PathRef { scope: call.scope, cond: call.cond, body_of: None, ..r.clone() };
                let spec = r.target.path.clone();
                self.given(m, env, &r, (line, spec), d.cond, true, out);
            }
        }
        if !defs.is_empty() && !defs.iter().any(|d| d.def.glues) {
            return;
        }
        // `$crate::$n::f()`: chữ nhận vào là tên trong module đứng trước nó.
        let mut prefixes: Vec<String> = Vec::new();
        for d in defs.iter().filter(|_| !template) {
            for prefix in &d.def.prefixes {
                let own = (self.root_file(m), self.root_file(d.root));
                let own = if own.0 == own.1 { Some("crate".to_string()) } else { self.crate_name(&own.1) };
                let prefix = own.map_or_else(|| prefix.clone(), |own| prefix.replacen("$crate", &own, 1));
                if !prefixes.contains(&prefix) {
                    prefixes.push(prefix);
                }
            }
        }
        if prefixes.len() > MAX_PREFIXES {
            prefixes.truncate(MAX_PREFIXES);
            self.s.cut = true;
        }
        let mut heads: Vec<(&str, usize)> = Vec::new();
        let mut known: HashSet<&str> = HashSet::new();
        // Trong `#[…]` là thuộc tính, cờ `cfg`: `#[serde(…)]`, `#[cfg(freebsd14)]`.
        let mut skip = 0;
        for (k, t) in args.iter().enumerate() {
            if k < skip {
                continue;
            }
            let punct = |at: Option<usize>, c: char| at.and_then(|at| args.get(at)).is_some_and(|t| t.tok == Tok::Punct(c));
            if t.tok == Tok::Punct('#') && punct(Some(k + 1), '[') {
                skip = group_end(args, k + 1).unwrap_or(k);
                continue;
            }
            let Tok::Word(name) = &t.tok else { continue };
            let bare = !name.contains("::") && name.starts_with(|c: char| c.is_lowercase() || c == '_');
            let joined = punct(Some(k + 1), ':') && punct(Some(k + 2), ':');
            // `self.redis`; `a..redis` thì không phải.
            let field = punct(k.checked_sub(1), '.') && !punct(k.checked_sub(2), '.');
            // `fn redis() { … }`: tên đang được đặt ra.
            let named = matches!(k.checked_sub(1).map(|k| &args[k].tok), Some(Tok::Word(w)) if matches!(w.as_str(), "fn" | "let"));
            if bare && !joined && !field && !named && t.line > 0 && known.insert(name) {
                if heads.len() >= MAX_HEADS {
                    self.s.cut = true;
                    break;
                }
                heads.push((name, t.line));
            }
        }
        let file = self.root_file(m);
        let at = |path: String, line: usize| PathRef::new(UsePath { path, rooted: false, external: false }, Written::Direct, line, call.scope, call.cond);
        if let Some((_, line)) = heads.first() {
            for prefix in prefixes.iter().filter(|p| p.split("::").any(|s| !matches!(s, "crate" | "self" | "super"))) {
                self.given(m, env, &at(prefix.clone(), *line), (*line, prefix.clone()), ALWAYS, true, out);
            }
        }
        for (name, line) in heads {
            if matches!(name, "std" | "core" | "alloc" | "proc_macro" | "test" | "crate" | "self" | "super") {
                continue;
            }
            let krate = self.r.names_crate(&file, name);
            let target = UsePath { path: name.to_string(), rooted: false, external: false };
            let r = PathRef::new(target, Written::Direct, line, call.scope, call.cond);
            let found = self.targets(m, env, &r, false);
            let modules: Vec<Way> = found
                .iter()
                .filter_map(|w| match w.to {
                    To::Module(t) if !w.guess => Some(Way::sure(To::Given(t), ALWAYS)),
                    _ => None,
                })
                .collect();
            if !modules.is_empty() {
                out.push((line, name.to_string(), modules));
            }
            for prefix in &prefixes {
                self.given(m, env, &at(format!("{prefix}::{name}"), line), (line, format!("{prefix}::{name}")), ALWAYS, false, out);
            }
            // Không chắc là crate cũng tính: có khi chính lời gọi này làm nó không chắc.
            if krate && found.iter().any(|w| !w.guess && matches!(w.to, To::Crate(..) | To::Unsure(_))) {
                let unsure = Way::sure(To::Unsure(name.into()), ALWAYS);
                out.push((line, format!("::{name}"), vec![unsure]));
            }
        }
    }

    /// Đích của một đường dẫn mà lời gọi macro không khai triển được có thể đã dùng. `items`:
    /// kể cả khi nó chỉ là một tên trong chính module đứng trước nó, có thể không có thật.
    #[allow(clippy::too_many_arguments)]
    fn given(&mut self, m: ModId, env: &Rc<Env>, r: &PathRef, (line, spec): (usize, String), cond: Cond, items: bool, out: &mut Vec<(usize, String, Vec<Way>)>) {
        let cond = self.s.conds.and(cond, r.cond);
        if cond == NEVER {
            return;
        }
        let found = self.targets(m, env, r, false);
        let before = r.target.path.rsplit_once("::").map(|(path, _)| path.to_string());
        let before = before.filter(|_| !items).map(|path| PathRef { target: UsePath { path, rooted: false, external: false }, ..r.clone() });
        let before = before.map(|r| self.targets(m, env, &r, false)).unwrap_or_default();
        let real = |to: &To| !matches!(to, To::Item(t, _) if before.iter().any(|b| b.to == To::Module(*t)));
        let ways: Vec<Way> = found
            .iter()
            .filter(|w| real(&w.to))
            .filter_map(|w| match w.to {
                To::Module(t) | To::Item(t, _) if !w.guess => Some(Way::sure(To::Given(t), ALWAYS)),
                _ => None,
            })
            .collect();
        if !ways.is_empty() {
            out.push((line, spec, ways));
        }
    }

    /// Module viết lồng chứa phạm vi `scope`.
    fn enclosing(&mut self, m: ModId, env: &Rc<Env>, scope: usize) -> ModId {
        let mut at = scope;
        while !env.source.scopes[at].module {
            match env.source.scopes[at].outer {
                Some(outer) => at = outer,
                None => {
                    let Some((up, scope)) = &env.up else { return m };
                    return self.enclosing(m, up, *scope);
                }
            }
        }
        match env.source.scopes[at].outer {
            Some(outer) => {
                let parent = self.enclosing(m, env, outer);
                self.inline(parent, &env.source, at, ALWAYS)
            }
            None => m,
        }
    }

    fn targets(&mut self, m: ModId, env: &Rc<Env>, r: &PathRef, through: bool) -> Vec<Way> {
        while let Some(root) = self.s.unlisted.pop() {
            if !self.s.carriers[0].listed.contains(&root) {
                self.list(root, false);
            }
        }
        let inside = self.enclosing(m, env, r.scope);
        let cond = self.s.conds.and(env.cond, r.cond);
        let cond = match self.when(m, cond) {
            NEVER if env.up.is_some() => return Vec::new(),
            // Câu `use` ở nhánh không bao giờ có vẫn được báo.
            NEVER => self.s.modules[m].cond,
            cond => cond,
        };
        let line = r.written != Written::Direct;
        let ask = Asking { line, through, space: r.space, ..OUTSIDE };
        self.s.walks = MAX_WALKS;
        self.path(inside, env, r.scope, &r.target, cond, ask, true, 0)
    }

    /// Đích của một đường dẫn viết ở phạm vi `scope`, có thể nằm trong thân hàm.
    #[allow(clippy::too_many_arguments)]
    fn path(&mut self, m: ModId, env: &Rc<Env>, scope: usize, path: &UsePath, cond: Cond, ask: Asking, report: bool, depth: usize) -> Vec<Way> {
        const MAX_CHAIN: usize = 16;
        let (first, rest) = path.path.split_once("::").unwrap_or((&path.path, ""));
        let line = ask.line;
        let ask = Asking { own: line.then_some(path), from: m, user: None, plain: false, ..ask };
        let from = match self.fixed(m, path, first, cond, line) {
            Ok(ways) => return self.walk(ways, rest, ask, report),
            Err(from) => from,
        };
        let mut out = Vec::new();
        let mut cond = cond;
        (self.s.walks, self.s.file_walks) = (self.s.walks.saturating_sub(1), self.s.file_walks.saturating_sub(1));
        if self.s.walks == 0 || self.s.file_walks == 0 {
            self.s.cut = true;
            return vec![Way::sure(To::Unsure(first.into()), cond)];
        }
        // Edition 2015: `::a::b`, `use a::b` tính từ gốc crate, không từ khối đang đứng.
        let absolute = path.rooted || line && self.r.edition_2015(&self.root_file(m));
        let mut at = (from == m && !absolute && depth < MAX_CHAIN).then(|| (Rc::clone(env), scope));
        while let Some((env, scope)) = at.filter(|(env, scope)| !env.source.scopes[*scope].module && cond != NEVER) {
            let outer = outward(&env, scope);
            let block = &env.source.scopes[scope];
            let mut covered = NEVER;
            for decl in block.decls.get(first).into_iter().flatten() {
                let when = self.s.conds.and(cond, decl.cond);
                let itself = matches!(&decl.what, What::Use(p) if p == path);
                if when == NEVER || itself || matches!(decl.what, What::Value | What::Constant) {
                    continue;
                }
                if !matches!(decl.what, What::Use(_)) {
                    covered = self.s.conds.or(covered, decl.cond);
                }
                match &decl.what {
                    What::Use(p) => {
                        // `use log::log;` tự đặt tên `log`: đoạn đầu tra ở ngoài khối.
                        let from = if p.path.split("::").next() == Some(first) { outer.clone() } else { Some((Rc::clone(&env), scope)) };
                        let mut ways = from.map_or_else(Vec::new, |(env, scope)| {
                            self.path(m, &env, scope, p, when, Asking { line: true, ..OUTSIDE }, false, depth + 1)
                        });
                        // Hàm và macro không đứng trước `::` được.
                        let some = !ways.is_empty();
                        if !rest.is_empty() {
                            ways.retain(|w| !matches!(w.to, To::Item(_, true)));
                        }
                        if !(some && ways.is_empty()) {
                            covered = self.s.conds.or(covered, decl.cond);
                        }
                        out.extend(ways);
                    }
                    What::Inline(scope) => {
                        let to = self.inline(m, &env.source, *scope, ALWAYS);
                        out.push(Way::sure(To::Module(to), when));
                    }
                    What::File { .. } => {
                        for (to, cond) in self.declared(m, first, &Piece::plain(&env.source, scope), decl) {
                            let cond = self.s.conds.and(when, cond);
                            out.push(Way::sure(To::Module(to), cond));
                        }
                    }
                    _ => out.push(Way::sure(To::Item(m, false), when)),
                }
            }
            for glob in &block.globs {
                let when = self.s.conds.and(cond, glob.cond);
                let Some((env, scope)) = &outer else { continue };
                for way in self.path(m, env, *scope, &glob.target, when, Asking { line: true, ..OUTSIDE }, false, depth + 1) {
                    match way.to {
                        To::Module(t) => {
                            for b in self.bindings(t, first, !self.sees(m, Some(t)), OUTSIDE) {
                                let when = self.s.conds.and(way.cond, b.cond);
                                if when != NEVER && self.sees(m, b.seen_by) && !matches!(b.to, To::Item(_, true)) && !b.to.is_vague() {
                                    if !b.guess {
                                        covered = self.s.conds.or(covered, when);
                                    }
                                    out.push(Way { guess: b.guess, ..Way::sure(b.to, when) });
                                }
                            }
                        }
                        To::Crate(..) | To::Unsure(_) if !line => out.push(Way::guess(To::Open, way.cond)),
                        _ => {}
                    }
                }
            }
            let rest = self.s.conds.not(covered);
            cond = self.s.conds.and(cond, rest);
            at = outer;
        }
        if cond != NEVER {
            let open = out.iter().any(|w| w.to == To::Open);
            let mut found = self.lookup(from, first, cond, ask);
            if open && found.iter().all(|w| w.guess) {
                let file = self.root_file(m);
                if !self.r.near_crate(&file, first) {
                    found = vec![Way::sure(To::Unsure(first.into()), cond)];
                }
            }
            out.extend(found);
        }
        self.walk(out, rest, ask, report)
    }

    /// Các đích cuối cùng của một đường dẫn, gộp từ mọi module của file.
    fn settle(&self, ways: Vec<Way>, file: &str) -> Vec<Resolved> {
        let sure = ways.iter().any(|w| !w.guess);
        let mut out = Vec::new();
        for way in ways.into_iter().filter(|w| !w.guess || !sure) {
            let found = match way.to {
                To::Module(m) | To::Item(m, _) => match &*self.s.modules[m].file {
                    own if own == file || own.is_empty() => Resolved::Internal,
                    other => Resolved::Path(other.to_string()),
                },
                To::Crate(name, _) => Resolved::Package(name.to_string()),
                To::Unsure(name) => Resolved::Uncertain(name.trim_start_matches("r#").to_string()),
                To::Given(m) => match &*self.s.modules[m].file {
                    own if own == file || own.is_empty() => continue,
                    other => Resolved::Given(other.to_string()),
                },
                To::Open | To::Made(_) => continue,
            };
            if !out.contains(&found) {
                out.push(found);
            }
        }
        // Thứ tự lần ra tùy module nào được hỏi trước.
        out.sort_by(|a, b| rank(a).cmp(&rank(b)));
        out
    }
}

fn rank(target: &Resolved) -> (u8, &str) {
    match target {
        // `scan --json` ghi một gói và mọi file của một câu `use` thành một mục.
        Resolved::Package(p) => (0, p),
        Resolved::Path(p) => (1, p),
        Resolved::Uncertain(p) => (2, p),
        Resolved::Given(p) => (3, p),
        _ => (4, ""),
    }
}

fn defined(d: &rustitems::Macro, root: ModId, at: ModId) -> Def {
    Def { def: Rc::clone(&d.def), root, at, cond: d.cond, from: d.at, until: d.until }
}

fn relative(path: &UsePath) -> bool {
    !path.rooted && matches!(path.path.split("::").next(), Some("super" | "self"))
}

/// Tên feature, bỏ tên gói ghi kèm: `gói\0feature`.
fn feature(value: &str) -> &str {
    value.rsplit('\0').next().unwrap_or(value)
}

/// Phạm vi ngay ngoài `scope`, qua cả chỗ gọi macro.
fn outward(env: &Rc<Env>, scope: usize) -> Option<(Rc<Env>, usize)> {
    match env.source.scopes[scope].outer {
        Some(outer) => Some((Rc::clone(env), outer)),
        None => env.up.clone(),
    }
}

/// Đường dẫn để in ra. Xem [`RustFile::shown`].
fn shown(env: &Rc<Env>, r: &PathRef) -> String {
    const MAX_STEPS: usize = 256;
    let mut at = Some((Rc::clone(env), r.scope));
    let mut found = env.source.shown(r);
    for _ in 0..MAX_STEPS {
        // Mã do macro sinh ra trong thân hàm: tên có thể khai ở chỗ gọi nó.
        let Some((env, _)) = at.filter(|(env, _)| found.starts_with("::") && !r.target.rooted && env.up.is_some()) else { break };
        at = env.up.clone();
        if let Some((up, scope)) = &at {
            found = up.source.shown(&PathRef { scope: *scope, ..r.clone() });
        }
    }
    found
}

fn hash(name: &str) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(name)
}
