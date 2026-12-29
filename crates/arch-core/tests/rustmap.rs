//! Tên trong mã Rust trỏ tới file nào, tính theo từng crate, từng cấu hình `cfg` và sau
//! khi khai triển macro.

use arch_core::resolve::{Resolved, Resolver};
use arch_core::scan::Lang;
use std::collections::BTreeSet;

// Đồng hồ thời gian CPU của luồng: máy tải nặng không làm test thời gian trượt.
#[path = "../src/testclock.rs"]
#[allow(dead_code)]
mod testclock;

/// `repo` là các file nối nhau, mỗi file mở bằng `=== đường dẫn`. Dòng có `§` ở chú thích
/// cuối phải ra đúng các đích đó: file (bỏ `src/` và `.rs`), `@gói`, `?tên không chắc`,
/// `-` là không có gì. Dòng khác mà ra tên không chắc thì cũng là trượt.
fn kiem(tag: &str, repo: &str) {
    xem(tag, repo, true);
}

/// Như [`kiem`], mà không xét các dòng không có `§`.
fn kiem_moi(tag: &str, repo: &str) {
    xem(tag, repo, false);
}

fn xem(tag: &str, repo: &str, strict: bool) {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let files: Vec<(&str, &str)> =
        repo.split("=== ").skip(1).map(|part| part.split_once('\n').expect("thiếu nội dung")).collect();
    for (file, body) in &files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let resolver = Resolver::new(&root);
    let mut wrong = Vec::new();
    let mut checked = 0;
    for (file, body) in files.iter().filter(|(f, _)| f.ends_with(".rs")) {
        let mut got: Vec<BTreeSet<String>> = vec![BTreeSet::new(); body.lines().count() + 1];
        for dep in resolver.dependencies(Lang::Rust, file, Vec::new()) {
            for target in &dep.targets {
                let name = match target {
                    Resolved::Path(p) if p == file => continue,
                    Resolved::Path(p) => p.trim_start_matches("src/").trim_end_matches(".rs").to_string(),
                    Resolved::Package(p) => format!("@{p}"),
                    Resolved::Uncertain(name) => format!("?{name}"),
                    Resolved::Given(p) => format!("?{}", p.trim_start_matches("src/").trim_end_matches(".rs")),
                    Resolved::Internal => continue,
                    other => format!("{other:?}"),
                };
                got[dep.import.line].insert(name);
            }
        }
        for (i, line) in body.lines().enumerate() {
            let got = &got[i + 1];
            let want = line.rsplit_once('§').map(|(_, want)| want.split_whitespace().filter(|w| *w != "-").map(String::from).collect());
            checked += usize::from(want.is_some());
            if want.map_or_else(|| strict && got.iter().any(|g| g.starts_with('?')), |want: BTreeSet<String>| want != *got) {
                wrong.push(format!("{file}:{}: ra {got:?}: {line}", i + 1));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(checked > 0, "không dòng nào có §");
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Một file đặt ở nhiều crate: `crate::`, `super::` là của từng crate chứa nó.
#[test]
fn file_chung_cua_nhieu_crate() {
    kiem(
        "chung",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod shared;
mod api;
pub mod up { #[path = "../deep.rs"] mod deep; pub use crate::api::Y; }
=== src/main.rs
mod shared;
#[path = "bin_api.rs"] mod api;
mod up;
fn main() {}
=== src/up.rs
#[path = "deep.rs"] mod deep;
pub use crate::api::Y;
=== src/deep.rs
use super::Y; // § api up
use crate::api::Y as Z; // § api bin_api
=== src/shared.rs
use crate::api::X; // § api bin_api
fn f() { crate::shared::api::g(); }
=== src/api.rs
pub struct X; pub struct Y;
=== src/bin_api.rs
pub struct X; pub struct Y;
"#,
    );
}

/// Đường dẫn trỏ về chính file đang viết rồi ra ngoài qua `use …::*`.
#[test]
fn quay_ve_chinh_file_roi_qua_glob() {
    kiem(
        "quay-ve",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod alpha; mod beta; mod g; mod h; mod b;
=== src/alpha.rs
pub fn f() {}
=== src/beta.rs
pub fn f() {}
=== src/g.rs
use crate::h::*; // § h
fn f() {
    crate::g::x::f(); // § alpha
    super::g::Deep(); // § beta
    self::x::f(); // § alpha
}
=== src/h.rs
pub use crate::alpha as x; // § alpha
pub use crate::beta::f as Deep; // § beta
=== src/b.rs
pub use crate::alpha::*; // § alpha
pub mod q { pub use crate::b::*; pub fn z() {} }
fn g() {
    crate::b::q::z(); // § -
    self::q::f(); // § -
}
"#,
    );
}

/// Macro nhận lifetime, ký tự: `'a`, `'x'` là một token.
#[test]
fn macro_nhan_ky_tu_va_lifetime() {
    kiem(
        "ky-tu",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
macro_rules! pick {
    ($l:lifetime $n:ident) => { mod $n { pub fn f() {} } };
    ($c:literal, $n:ident) => { mod $n { pub fn f() {} } };
    ($n:ident) => { use $n as other; };
    ($($t:literal)* ; $n:ident) => { mod $n {} };
}
mod a { pick!('a redis); fn f() {
    redis::f(); // § -
} }
mod b { pick!('c', redis); fn f() {
    redis::f(); // § -
} }
mod c { pick!(redis); fn f() {
    redis::f(); // § @redis
} }
mod d { pick!('\'' b'x' "'" ; redis); fn f<'a>() {
    redis::f(); // § -
} }
"#,
    );
}

/// `macro_rules!` thấy được ở file khác bằng `#[macro_use]`, kể cả trong `cfg_attr`, và
/// ở module đặt bằng `#[path]`. Module nó sinh ra nằm cạnh file gọi nó.
#[test]
fn mod_sinh_tu_macro_o_file_khac() {
    kiem(
        "macro-file-khac",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[cfg_attr(all(), macro_use)]
mod m;
#[path = "odd/mm.rs"]
#[macro_use]
mod mm;
mod a;
gen!(alpha);
gen2!(beta);
=== src/m.rs
macro_rules! gen { ($n:ident) => { pub mod $n; } }
=== src/odd/mm.rs
macro_rules! gen2 { ($n:ident) => { pub mod $n; } }
=== src/alpha.rs
pub fn f() {}
=== src/beta.rs
pub fn f() {}
=== src/a.rs
gen!(deep);
fn f() {
    crate::alpha::f(); // § alpha
    crate::beta::f(); // § beta
    deep::f(); // § a/deep
}
=== src/a/deep.rs
pub fn f() {}
"#,
    );
}

/// `cfg_if!` tự viết, gọi lại chính nó: mỗi nhánh một điều kiện, không chỗ nào là không chắc.
#[test]
fn macro_long_nhau_doc_dung_tang() {
    kiem(
        "long-nhau",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[macro_use]
mod macros;
mod new;
mod old;
pub use new::*;
=== src/macros.rs
macro_rules! cfg_if {
    ($( if #[cfg($($meta:meta),*)] { $($it:item)* } ) else * else { $($it2:item)* }) => {
        cfg_if! { @__items () ; $( ( ($($meta),*) ($($it)*) ), )* ( () ($($it2)*) ), }
    };
    (if #[cfg($($i_met:meta),*)] { $($i_it:item)* } $( else if #[cfg($($e_met:meta),*)] { $($e_it:item)* } )*) => {
        cfg_if! { @__items () ; ( ($($i_met),*) ($($i_it)*) ), $( ( ($($e_met),*) ($($e_it)*) ), )* ( () () ), }
    };
    (@__items ($($not:meta,)*) ; ) => {};
    (@__items ($($not:meta,)*) ; ( ($($m:meta),*) ($($it:item)*) ), $($rest:tt)*) => {
        cfg_if! { @__apply cfg(all($($m,)* not(any($($not),*)))), $($it)* }
        cfg_if! { @__items ($($not,)* $($m,)*) ; $($rest)* }
    };
    (@__apply $m:meta, $($it:item)*) => { $(#[$m] $it)* };
}
=== src/old.rs
fn f() {
    crate::q::f(); // § new/linux/q
    crate::sched::g(); // § new/emscripten/sched
}
=== src/new/mod.rs
cfg_if! {
    if #[cfg(target_os = "linux")] {
        mod linux;
        pub use linux::*; // § new/linux/mod
    } else if #[cfg(target_os = "emscripten")] {
        mod emscripten;
        pub use emscripten::sched::*; // § new/emscripten/sched
        pub use emscripten::*; // § new/emscripten/mod
    }
}
=== src/new/linux/mod.rs
pub mod q;
=== src/new/linux/q.rs
pub fn f() {}
=== src/new/emscripten/mod.rs
pub mod sched;
=== src/new/emscripten/sched.rs
pub fn g() {}
"#,
    );
}

/// Macro chỉ định nghĩa ở một cấu hình: ngoài cấu hình ấy, lời gọi là của macro khác.
#[test]
fn macro_chi_co_o_mot_cau_hinh() {
    kiem(
        "macro-cau-hinh",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[macro_use]
mod macros;
mod g;
=== src/macros.rs
#[cfg(not(feature = "nightly"))]
macro_rules! cfg_select {
    (_ => { $($output:tt)* }) => { $($output)* };
    ($cfg:meta => $output:tt $($( $rest:tt )+)?) => {
        #[cfg($cfg)]
        cfg_select! { _ => $output }
        $( #[cfg(not($cfg))] cfg_select! { $($rest)+ } )?
    }
}
=== src/g/mod.rs
cfg_select! {
    target_feature = "sse2" => {
        mod sse2;
        use sse2 as imp; // § g/sse2
    }
    all(feature = "nightly", target_feature = "lsx") => {
        mod lsx;
        use lsx as imp; // § g/lsx
    }
    _ => {
        mod generic;
        use generic as imp; // § g/generic
    }
}
use self::imp::Group; // § g/sse2 g/lsx g/generic
=== src/g/sse2.rs
pub struct Group;
=== src/g/lsx.rs
pub struct Group;
=== src/g/generic.rs
pub struct Group;
"#,
    );
    // Cùng tên, hai định nghĩa: mỗi cấu hình sinh một module.
    kiem(
        "macro-hai-ban",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[cfg(unix)]
macro_rules! gen { () => { #[path = "u.rs"] mod imp; } }
#[cfg(not(unix))]
macro_rules! gen { () => { #[path = "w.rs"] mod imp; } }
gen!();
mod a;
=== src/a.rs
use crate::imp::X; // § u w
=== src/u.rs
=== src/w.rs
"#,
    );
}

/// `use $n…` trong thân macro không phải một crate tên `n`; tên lẻ tới từ `use libc::*`
/// thì không rõ là gì.
#[test]
fn ten_le_tu_glob_ngoai() {
    kiem(
        "ten-le",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
libc = "1"
=== src/lib.rs
mod c;
mod t;
macro_rules! re { ($n:ident) => {
    use $n; // § -
    pub use $n::*; // § -
} }
=== src/c.rs
pub(crate) use libc::*; // § @libc
pub(crate) use {termios as termios2, TCGETS as TCGETS2}; // § ?termios ?TCGETS
=== src/t.rs
use crate::c; // § c
"#,
    );
}

/// HĐH, họ HĐH và hãng loại trừ nhau đúng như `rustc --print cfg`.
#[test]
fn he_dieu_hanh_loai_tru_nhau() {
    let case = |outer: &str, inner: &str, both: bool| {
        let own = if both { "a b" } else { "b" }; // nhập lại ở gốc crate: chỉ đích thật
        format!(
            r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod a; mod b;
#[cfg({inner})] pub use a as k;
#[cfg(not({inner}))] pub use b as k;
#[cfg({outer})] mod here;
=== src/here.rs
use crate::k::X; // {outer} & {inner} § {own}
=== src/a.rs
=== src/b.rs
"#
        )
    };
    for (outer, inner, both) in [
        ("target_os = \"ios\"", "windows", false),
        ("target_os = \"tvos\"", "target_vendor = \"unknown\"", false),
        ("target_vendor = \"apple\"", "windows", false),
        ("target_vendor = \"apple\"", "target_env = \"msvc\"", false),
        ("target_os = \"helenos\"", "windows", false),
        ("target_os = \"helenos\"", "unix", false),
        ("target_os = \"wasi\"", "unix", false),
        ("target_os = \"windows\"", "unix", false),
        ("target_os = \"linux\"", "target_vendor = \"apple\"", false),
        ("unix", "target_os = \"linux\"", true),
        ("unix", "target_vendor = \"apple\"", true),
        // HĐH lạ: chỉ biết không phải Windows.
        ("target_os = \"myos\"", "unix", true),
        ("target_os = \"myos\"", "windows", false),
    ] {
        kiem("hdh", &case(outer, inner, both));
    }
}

/// `mod` khai trong thân hàm chỉ có ở đó, và tìm file từ thư mục của module.
#[test]
fn mod_trong_than_ham() {
    kiem(
        "than-ham",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
mod a;
=== src/a.rs
fn f() {
    #[path = "odd.rs"]
    mod redis;
    redis::x(); // § odd
}
fn g() {
    redis::x(); // § @redis
}
=== src/odd.rs
pub fn x() {}
"#,
    );
}

/// Macro `#[macro_export]` nằm ở gốc crate, nhưng phụ thuộc là tới file khai nó.
#[test]
fn macro_xuat_ra_goc_tro_toi_file_khai() {
    kiem(
        "macro-xuat",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod public;
mod internal;
mod user;
=== src/public.rs
#[macro_export]
macro_rules! make { () => {} }
#[macro_export]
macro_rules! own { () => { $crate::own!(); } } // § -
=== src/internal.rs
#[macro_export]
macro_rules! outer { () => {
    $crate::make!(); // § public
} }
=== src/user.rs
use crate::make; // § public
fn f() {
    crate::outer!(); // § internal
}
"#,
    );
}

/// `super::`, `self::` trong thân macro tính từ chỗ gọi, nên là phụ thuộc của file gọi.
#[test]
fn super_trong_than_macro_la_cua_cho_goi() {
    kiem(
        "super-macro",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[macro_use]
mod support;
mod math;
mod other;
=== src/support.rs
macro_rules! select { ($n:ident) => { inner_select!(@ if true { return super::arch::$n(); }) } }
macro_rules! inner_select { (@ $e:expr) => { $e } }
macro_rules! item { () => { pub use super::arch::Y; fn it() { self::deep::f() } } }
=== src/other.rs
pub fn f() {}
=== src/math/mod.rs
pub mod arch;
pub mod ceil;
=== src/math/arch.rs
pub fn ceil() {}
pub struct Y;
=== src/math/ceil.rs
mod deep;
pub fn ceil() {
    select!(ceil); // § math/arch
}
item!(); // § math/arch math/ceil/deep
=== src/math/ceil/deep.rs
pub fn f() {}
"#,
    );
}

/// Đi xuyên qua một module nhập lại thì cả module ấy lẫn đích thật đều là phụ thuộc;
/// nhập lại ở gốc crate thì chỉ đích thật. Hằng, hàm nhập lại không che module cùng tên.
#[test]
fn di_qua_mat_tien() {
    kiem(
        "mat-tien",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod net; mod facade; mod user;
pub use net::http;
pub mod inner { pub const X: u8 = 1; pub use crate::*; }
pub use facade::X;
=== src/net.rs
pub mod http;
=== src/net/http.rs
pub fn get() {}
=== src/facade.rs
pub use crate::net; // § net
pub const X: u8 = 2;
=== src/user.rs
fn f() {
    crate::facade::net::http::get(); // § facade net/http
    crate::http::get(); // § net/http
    crate::X; // § facade
    crate::inner::X; // § lib
}
"#,
    );
}

/// Tên lấy được dù module chứa nó được đọc sau module đi tìm.
#[test]
fn thu_tu_doc_khong_doi_ket_qua() {
    kiem(
        "thu-tu",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod a;
pub use crate::a::*;
mod z;
pub use z::*;
=== src/a/mod.rs
pub use crate::sys::signal; // § z/sys/signal
pub mod user;
=== src/a/user.rs
use crate::sys::signal::S; // § z/sys/signal
use crate::signal::S as T; // § z/sys/signal
=== src/z/mod.rs
pub mod sys;
=== src/z/sys/mod.rs
pub mod signal;
=== src/z/sys/signal.rs
pub struct S;
"#,
    );
}

/// Thứ khai thẳng trong `lib.rs` của thư viện anh em là phụ thuộc tới `lib.rs`.
#[test]
fn item_o_goc_cua_thu_vien_anh_em() {
    kiem(
        "anh-em",
        r#"=== Cargo.toml
[workspace]
members = ["a", "b"]
=== a/Cargo.toml
[package]
name = "a"
edition = "2021"
[dependencies]
b = { path = "../b" }
=== a/src/lib.rs
use b::Root; // § b/src/lib
use b::Deep; // § b/src/deep
use b::deep::Deep as D; // § b/src/deep
=== b/Cargo.toml
[package]
name = "b"
edition = "2021"
=== b/src/lib.rs
pub struct Root;
pub mod deep;
pub use deep::Deep;
=== b/src/deep.rs
pub struct Deep;
"#,
    );
}

/// Edition 2015: `use` tính từ gốc crate, `use X;` là một tên ở gốc.
#[test]
fn edition_2015_ten_o_goc() {
    kiem(
        "2015",
        r#"=== Cargo.toml
[package]
name = "app"
[dependencies]
redis = "1"
=== src/lib.rs
extern crate redis;
mod net; mod a;
pub use net::Conn;
=== src/net.rs
pub struct Conn;
=== src/a.rs
use Conn; // § net
use net::Conn as C; // § net
use redis::X; // § @redis
"#,
    );
}

/// `cfg_if!` rất dài: không nhánh nào bị bỏ vì hết ngân sách.
#[test]
fn cfg_if_nhieu_nhanh() {
    let n = 40;
    let mut repo = String::from("=== Cargo.toml\n[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\ncfg-if = \"1\"\n=== src/lib.rs\nmod a;\ncfg_if::cfg_if! {\n");
    for i in 0..n {
        let more = if i == 0 { "" } else { "else " };
        repo += &format!("{more}if #[cfg(feature = \"f{i}\")] {{ mod m{i}; pub use m{i} as imp; }}\n");
    }
    repo += "}\n=== src/a.rs\nuse crate::imp::X; // § ";
    repo += &(0..n).map(|i| format!("m{i}")).collect::<Vec<_>>().join(" ");
    repo += "\n";
    for i in 0..n {
        repo += &format!("=== src/m{i}.rs\npub struct X;\n");
    }
    kiem("dai", &repo);
}

/// `use net::{self}` đặt lại đúng cái tên mà glob đã đưa vào: đoạn đầu vẫn là tên từ glob.
#[test]
fn use_dat_lai_ten_tu_glob() {
    kiem(
        "dat-lai",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
pub mod net; pub mod a; pub mod b;
=== src/net.rs
pub struct Conn; pub fn net() {} pub fn go() {}
=== src/a.rs
use super::*;
use net::{self, Conn}; // § net
pub fn f(_: Conn) { net::go(); }
=== src/b.rs
#[cfg(test)]
mod tests {
    use crate::*;
    use net::net; // § net
    fn f() { net::go(); }
}
"#,
    );
}

/// Không thấy tên ở cuối đường thì đích là module gần nhất, không kèm file gốc của crate.
#[test]
fn ten_khong_ro_khong_keo_theo_file_goc() {
    kiem(
        "khong-ro",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod macros; mod error; mod inc; pub mod a; pub mod user;
pub(crate) use macros::warn;
pub use error::Error;
pub use inc::Made;
=== src/macros.rs
macro_rules! bail { ($($t:tt)*) => { return Err(format!($($t)*)) } }
macro_rules! warn_ { () => {} }
pub(crate) use bail;
pub(crate) use warn_ as warn;
=== src/error.rs
ext::make_error!();
=== src/inc.rs
include!("gen.inc");
=== src/a/mod.rs
pub mod macros;
=== src/a/macros.rs
macro_rules! deep { () => {} }
pub(crate) use deep;
=== src/user.rs
use crate::Error; // § error
use crate::Made; // § inc
pub fn f() -> Result<(), String> { crate::macros::bail!("x") } // § macros
fn g() { crate::a::macros::deep!() } // § a/macros
fn h() { crate::warn!() } // § macros
fn i(_: Error) { Error::new(); Made::new(); }
"#,
    );
}

/// `#[path]` trên `mod x { … }` đổi thư mục tìm file của các `mod` trong đó.
#[test]
fn path_tren_mod_viet_long() {
    kiem(
        "path-long",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[path = "sys_impl"] pub mod sys { pub mod unix; }
#[path = ""] pub mod flat { #[path = "other.rs"] pub mod imp; }
pub mod user; pub mod deep;
=== src/sys_impl/unix.rs
pub fn f() {}
=== src/other.rs
pub fn f() {}
=== src/deep.rs
#[path = "beside"] pub mod x { pub mod y; }
fn f() { x::y::f(); } // § beside/y
=== src/beside/y.rs
pub fn f() {}
=== src/user.rs
fn h() { crate::sys::unix::f(); } // § sys_impl/unix
fn i() { crate::flat::imp::f(); } // § other
"#,
    );
}

/// `#[macro_use] extern crate b;` đưa mọi macro xuất của `b` vào cả crate.
#[test]
fn macro_use_extern_crate() {
    kiem(
        "macro-use",
        r#"=== Cargo.toml
[workspace]
members = ["a", "b"]
=== b/Cargo.toml
[package]
name = "b"
edition = "2021"
=== b/src/lib.rs
#[macro_export] macro_rules! gen_call { ($m:ident) => { pub fn gc() { $m::go(); } } }
=== a/Cargo.toml
[package]
name = "a"
edition = "2021"
[dependencies]
b = { path = "../b" }
=== a/src/lib.rs
#[macro_use] extern crate b; // § b/src/lib
pub mod net; pub mod user;
=== a/src/net.rs
pub fn go() {}
=== a/src/user.rs
use super::*; // § a/src/lib
gen_call!(net); // § a/src/net
"#,
    );
}

/// Macro bọc ngoài quá dài thì không khai triển, nhưng thứ viết trong nó vẫn được đọc.
#[test]
fn macro_boc_ngoai_qua_dai() {
    let filler: String = (0..200).map(|n| format!("    pub fn f{n}(a: u32, b: u32) -> u32 {{ let c = a + b; c * {n} }}\n")).collect();
    let repo = r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
macro_rules! cfg_rt { ($($item:item)*) => { $( #[cfg(feature = "rt")] $item )* } }
cfg_rt! {
    mod db;
    pub use db::Pool;
FILLER}
pub mod user;
=== src/db.rs
pub struct Pool;
=== src/user.rs
pub fn f(_: crate::Pool) { crate::db::go(); } // § db
"#;
    kiem("qua-dai", &repo.replace("FILLER", &filler));
}

/// File không `mod` nào khai vẫn thuộc gói của nó: tên crate đã đổi vẫn hiểu.
#[test]
fn file_khong_ai_khai() {
    kiem(
        "khong-ai-khai",
        r#"=== Cargo.toml
[workspace]
members = ["a", "b"]
=== a/Cargo.toml
[package]
name = "a"
edition = "2021"
[dependencies]
bb = { package = "b-core", path = "../b" }
=== a/src/lib.rs
=== a/tests/one.rs
fn main() {}
=== a/tests/two.rs
fn main() {}
=== a/tests/ui/pass.rs
use bb::net::Conn; // § b/src/net
fn main() { let _ = Conn; }
=== b/Cargo.toml
[package]
name = "b-core"
edition = "2021"
=== b/src/lib.rs
pub mod net;
=== b/src/net.rs
pub struct Conn;
"#,
    );
}

/// Repo không có `Cargo.toml`: `lib.rs` gần nhất là gốc crate.
#[test]
fn khong_co_cargo_toml() {
    kiem(
        "khong-cargo",
        r#"=== rust/kernel/lib.rs
pub mod net; pub mod fs;
=== rust/kernel/fs.rs
pub mod inode;
=== rust/kernel/net.rs
pub fn go() {}
=== rust/kernel/fs/inode.rs
pub fn z() { super::super::net::go(); } // § rust/kernel/net
pub fn y() { crate::fs::f(); } // § rust/kernel/fs
"#,
    );
}

/// Macro khai lại trong cùng module: mỗi lời gọi dùng bản khai ngay trước nó.
#[test]
fn macro_khai_lai() {
    kiem(
        "khai-lai",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
pub mod user;
macro_rules! items { ($($i:item)*) => { $($i)* } }
items! { mod net; pub use net::Item; }
macro_rules! items { (@ $($i:item)*) => { $($i)* }; ($($i:item)*) => { mod redis {} } }
items! { @ pub fn z() {} }
=== src/net.rs
pub struct Item;
=== src/user.rs
pub fn f(_: crate::Item) {} // § net
fn g() { redis::f(); } // § @redis
"#,
    );
}

/// Edition 2015: `::a::b` và `use a::b` tính từ gốc crate, kể cả viết trong thân hàm.
#[test]
fn edition_2015_trong_than_ham() {
    kiem(
        "2015-ham",
        r#"=== Cargo.toml
[package]
name = "app"
=== src/lib.rs
pub mod other; mod net;
pub fn f() {
    use other as net; // § other
    net::go();
    ::net::go(); // § net
}
=== src/net.rs
pub fn go() {}
=== src/other.rs
pub fn go() {}
"#,
    );
}

/// Trong chính thư viện `parser`, `parser::X` là module cùng tên, không phải crate.
#[test]
fn ten_goi_trung_ten_module() {
    kiem(
        "trung-ten",
        r#"=== Cargo.toml
[package]
name = "parser"
edition = "2021"
=== src/lib.rs
pub mod parser; pub mod prelude; pub mod user;
=== src/prelude.rs
pub use crate::parser; // § parser
=== src/parser.rs
pub struct Parser;
=== src/user.rs
use crate::prelude::*; // § prelude
use parser::Parser; // § parser
"#,
    );
}

/// Đường dẫn ghép từ tham số mà mở đầu bằng `crate::` hay `$crate::` trong thân macro.
#[test]
fn ghep_sau_crate() {
    kiem(
        "ghep-crate",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
pub mod net; pub mod a; pub mod b;
=== src/net.rs
pub fn go() {} pub struct T;
=== src/a.rs
macro_rules! call { ($m:ident) => { crate::$m::go() } }
macro_rules! bring { ($m:ident, $t:ident) => { use $crate::$m::$t; } }
pub fn f() {
    call!(net) // § net
}
=== src/b.rs
macro_rules! bring { ($m:ident, $t:ident) => { use $crate::$m::$t; } }
bring!(net, T); // § net
"#,
    );
}

/// Có định nghĩa mà không khai triển được: `⚠`, ở tầng module cũng như trong thân hàm.
#[test]
fn khong_khai_trien_duoc_thi_bao() {
    kiem(
        "khong-khai-trien",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
macro_rules! gen { ($n:ident, @) => { pub fn f() { $n::open(); } } }
gen!(redis, #); // § ?redis
fn g() { gen!(redis, #); } // § ?redis
"#,
    );
}

/// `10`, `+=` là một `tt`; `$t:ty` dừng trước `{`, `[`; `///` là một `#[doc]`.
#[test]
fn mau_khop_nhu_rustc() {
    kiem(
        "mau",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
macro_rules! num { ($n:ident, $k:tt) => { pub fn f() -> i32 { $n::open(); $k } } }
macro_rules! op { ($n:ident $k:tt $v:tt) => { pub fn g() { $n::open(); } } }
macro_rules! block { ($t:ty { $n:ident }) => { pub fn h(_: $t) { $n::open(); } } }
macro_rules! list { ($t:ty [ $n:ident ]) => { pub fn i(_: $t) { $n::open(); } } }
macro_rules! path { ($t:path { $n:ident }) => { pub fn j(_: $t) { $n::open(); } } }
macro_rules! docs { ($(#[$m:meta])+ $n:ident) => { $(#[$m])+ pub fn k() { $n::open(); } } }
mod a { num!(redis, 10); } // § @redis
mod b { op!(redis += 0x1f); } // § @redis
mod c { block!(Vec<u8> { redis }); } // § @redis
mod d { list!(&'static [u8] [ redis ]); } // § @redis
mod e { path!(std::string::String { redis }); } // § @redis @std
mod f {
    docs! {
        /// Chú thích.
        redis // § @redis
    }
}
mod g { list!([u8; 4] [ redis ]); } // § @redis
"#,
    );
}

/// Macro, hàm và module cùng tên nằm ở ba không gian tên khác nhau.
#[test]
fn khong_gian_ten() {
    kiem(
        "khong-gian-ten",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
#[macro_use] mod macros; pub mod error; pub mod conn; pub mod config; pub mod app; pub mod user; pub mod user2;
pub use app::config;
=== src/macros.rs
#[macro_export] macro_rules! error { ($($t:tt)*) => {} }
=== src/error.rs
pub fn f() {}
=== src/conn.rs
pub fn redis() {}
=== src/config.rs
pub fn f() {}
=== src/app.rs
pub fn config() {}
=== src/user.rs
use crate::conn::redis; // § conn
fn f() {
    crate::error!("x"); // § macros
    crate::error::f(); // § error
    redis::get(); // § @redis
    crate::config(); // § app
}
=== src/user2.rs
use crate::config; // § app config
fn f() {
    config::f();
    config();
}
"#,
    );
}

/// `pub(crate)`, `pub(super)` không ra khỏi crate, khỏi module cha.
#[test]
fn tam_nhin_han_che() {
    kiem(
        "tam-nhin",
        r#"=== Cargo.toml
[workspace]
members = ["common", "app"]
=== common/Cargo.toml
[package]
name = "common"
edition = "2021"
=== common/src/lib.rs
pub(crate) mod mylog; pub mod open;
pub(crate) use open::*;
mod inside { use super::*; fn f() { shut::go(); } } // § common/src/open/shut
=== common/src/mylog.rs
pub fn go() {}
=== common/src/open.rs
pub mod shut;
=== common/src/open/shut.rs
pub fn go() {}
=== app/Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
common = { path = "../common" }
mylog = "1"
redis = "1"
=== app/src/lib.rs
use common::*; // § common/src/lib
mod outer;
fn f() { mylog::go(); } // § @mylog
use outer::*;
fn g() { redis::go(); } // § @redis
=== app/src/outer.rs
mod mid;
pub use mid::*;
fn g() { redis::go(); } // § app/src/outer/mid/redis
=== app/src/outer/mid.rs
pub(super) mod redis;
=== app/src/outer/mid/redis.rs
pub fn go() {}
"#,
    );
}

/// File nằm ngoài mọi gói, đặt vào vài crate bằng `#[path]`.
#[test]
fn file_ngoai_goi() {
    kiem(
        "ngoai-goi",
        r#"=== a/Cargo.toml
[package]
name = "a"
edition = "2021"
=== a/src/lib.rs
#[path = "../../shared/util.rs"] mod util;
mod net;
=== a/src/net.rs
pub fn go() {}
=== b/Cargo.toml
[package]
name = "b"
edition = "2021"
=== b/src/lib.rs
#[path = "../../shared/util.rs"] mod util;
mod net;
=== b/src/net.rs
pub fn go() {}
=== shared/util.rs
fn f() { crate::net::go(); } // § a/src/net b/src/net
"#,
    );
}

/// Thư viện anh em không đặt ở `src/`, và `build.rs` đặt chỗ khác.
#[test]
fn goi_khong_theo_le() {
    kiem(
        "khong-theo-le",
        r#"=== k/Cargo.toml
[package]
name = "k"
edition = "2021"
[lib]
path = "lib.rs"
=== k/lib.rs
pub mod net;
=== k/net.rs
pub fn go() {}
=== a/Cargo.toml
[package]
name = "a"
edition = "2021"
build = "build/main.rs"
[dependencies]
k = { path = "../k" }
=== a/build/main.rs
mod gen;
fn main() {
    gen::run(); // § a/build/gen
    crate::gen::run();
}
=== a/build/gen.rs
pub fn run() {}
=== a/src/lib.rs
fn f() { k::net::go(); } // § k/net
"#,
    );
}

/// `pub use Expr::*` ở file gốc: biến thể khai ở file của `Expr`.
#[test]
fn bien_the_qua_glob_o_goc() {
    kiem(
        "bien-the",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod ast; mod user;
pub use crate::ast::Expr::{self, *}; // § ast
=== src/ast.rs
pub enum Expr { Lit(u8), Var }
=== src/user.rs
use crate::Lit; // § ast
fn f() { crate::Var; } // § ast
"#,
    );
}

/// `super::…` trong thân macro là của chỗ gọi; file khai chỉ có nó khi tự gọi.
#[test]
fn super_trong_than_macro_khong_phai_cua_file_khai() {
    kiem(
        "super-khai",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[macro_use] mod mac; mod a; mod net; mod own;
=== src/mac.rs
macro_rules! rel {
    () => { pub fn r() { super::net::go(); } } // § -
}
=== src/own.rs
macro_rules! mine {
    () => { pub fn r() { super::net::go(); } } // § net
}
mine!();
=== src/net.rs
pub fn go() {}
=== src/a.rs
pub mod b; pub mod net;
=== src/a/net.rs
pub fn go() {}
=== src/a/b.rs
rel!(); // § a/net
"#,
    );
}

/// `#![cfg(unix)]` ở đầu file là điều kiện của cả file.
#[test]
fn cfg_o_dau_file() {
    kiem(
        "cfg-dau-file",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod unix; mod windows; mod api; mod user;
#[cfg(unix)] pub use unix::imp;
#[cfg(windows)] pub use windows::imp;
=== src/unix.rs
#![allow(dead_code)]
#![cfg(unix)]
pub mod imp;
pub fn f() { crate::imp::g(); } // § unix/imp
=== src/unix/imp.rs
pub fn g() {}
=== src/windows.rs
#![cfg(windows)]
pub mod imp;
pub fn f() { crate::imp::g(); } // § windows/imp
=== src/windows/imp.rs
pub fn g() {}
=== src/api.rs
=== src/user.rs
fn f() { crate::imp::g(); } // § unix/imp windows/imp
"#,
    );
}

/// `mod b` riêng tư vẫn che `b` tới từ glob, nên không ai ngoài module lấy được tên nào.
#[test]
fn ten_rieng_tu_van_che_glob() {
    kiem(
        "rieng-tu-che",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
b = "1"
=== src/lib.rs
mod m; mod n; mod user;
=== src/n.rs
pub mod b;
=== src/n/b.rs
pub fn f() {}
=== src/m.rs
pub use crate::n::*; // § n
mod b {}
=== src/user.rs
use crate::m::*; // § m
fn f() { b::f(); } // § @b
"#,
    );
}

/// Trong `mod tests` thì `test` luôn bật: tên khai ở đó không phải là bản thay cho crate nào.
#[test]
fn ten_trong_mod_tests_khong_phai_ban_thay() {
    kiem(
        "trong-tests",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
macro_rules! field { ($n:ident) => { size_of!(c::$n) } }
#[cfg(unix)] #[path = "one.rs"] mod sys;
#[cfg(windows)] #[path = "two.rs"] mod sys;
mod k; mod fake;
#[cfg(test)] mod made;
=== src/one.rs
pub fn f() {}
=== src/two.rs
pub fn f() {}
=== src/fake.rs
pub fn open() {}
=== src/k.rs
#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys as c; // § one two
    #[cfg(miri)] use crate::fake as redis; // § fake
    fn t() {
        c::f(); // § one two
        redis::open(); // § fake ?redis
        field!(f); // § one two
    }
}
#[test]
fn u() { crate::made::it(); } // § made
=== src/made.rs
pub fn it() {}
"#,
    );
}

/// Một file đặt ở hai chỗ, mỗi chỗ một điều kiện: mã trong nó chỉ xét ở chỗ nó có mặt.
#[test]
fn ma_chi_xet_o_cho_no_co_mat() {
    kiem(
        "co-mat",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[cfg(target_arch = "x86_64")] #[path = "imp.rs"] mod a;
#[cfg(not(target_arch = "x86_64"))] #[path = "imp.rs"] mod b;
mod other;
=== src/other.rs
pub fn f() {}
=== src/imp.rs
include!("m.rs");
#[cfg(not(target_arch = "x86_64"))] use crate::other as k; // § other
#[cfg(not(target_arch = "x86_64"))] fn f() { k::f(); } // § other
"#,
    );
}

/// `check` cả repo và `check <file>` phải thấy như nhau: kết quả không tùy file nào được hỏi
/// trước, kể cả khi các module `use …::*` lẫn nhau và có glob của gói ngoài.
#[test]
fn hoi_mot_file_hay_ca_repo_nhu_nhau() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-thu-tu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nanyhow = \"1\"\n"),
        ("src/lib.rs", "mod c;\nmod d;\nmod x;\n"),
        ("src/c.rs", "pub use anyhow::*;\npub use crate::d::*;\npub use net as n;\n"),
        ("src/d.rs", "pub mod net;\n"),
        ("src/d/net.rs", "pub fn g() {}\n"),
        ("src/x.rs", "use crate::c::n;\nfn f() { crate::c::n::g(); }\n"),
    ];
    for (file, body) in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let ask = |order: &[&str]| {
        let resolver = Resolver::new(&root);
        let mut out = Vec::new();
        for file in order {
            for dep in resolver.dependencies(Lang::Rust, file, Vec::new()) {
                out.push((file.to_string(), dep.import.line, dep.targets.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>()));
            }
        }
        out.sort();
        out
    };
    let forward = ask(&["src/c.rs", "src/d.rs", "src/x.rs"]);
    let backward = ask(&["src/x.rs", "src/d.rs", "src/c.rs"]);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(forward, backward);
    let x: Vec<_> = forward.iter().filter(|(file, ..)| file == "src/x.rs").collect();
    assert!(x.iter().all(|(.., to)| to.iter().any(|t| t.contains("src/c.rs"))), "{x:?}");
}

/// Quá nhiều điều kiện `cfg` thì tính thừa, chứ không được coi mọi mã sau đó là không có.
#[test]
fn qua_nhieu_cfg_van_thay_ma_sau_do() {
    let bomb: Vec<String> = (0..3000).map(|i| format!("c{i}")).collect();
    let back: Vec<String> = bomb.iter().rev().cloned().collect();
    let repo = format!(
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod a; mod b; mod facade; mod user;
=== src/a.rs
cfg_x! {{ any({}) => {{}} not(all({})) => {{}} }}
=== src/b.rs
pub fn f() {{}}
=== src/facade.rs
#[cfg(any(unix, windows))] pub use crate::b; // § b
=== src/user.rs
use crate::facade::b::f; // § b facade
"#,
        bomb.join(", "),
        back.join(", ")
    );
    kiem("nhieu-cfg", &repo);
}

/// `#[macro_use]` ở hai nhánh, mỗi nhánh một `sys!`: chạy bao nhiêu lần cũng ghi một đường dẫn,
/// không thì `.arch/baseline` lúc khớp lúc không.
#[test]
fn macro_hai_nhanh_lan_nao_cung_nhu_nhau() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-hai-macro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    let mods: String = (0..6).map(|i| format!("#[cfg(c{i})] #[macro_use] mod m{i};\n")).collect();
    std::fs::write(root.join("src/lib.rs"), format!("{mods}mod net;\n")).unwrap();
    for i in 0..6 {
        let body = format!("macro_rules! sys {{ ($c:ident) => {{ use $c::call_{i}; }} }}\n");
        std::fs::write(root.join(format!("src/m{i}.rs")), body).unwrap();
    }
    std::fs::write(root.join("src/net.rs"), "sys!(libc);\n").unwrap();
    let toml = "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nlibc = \"1\"\n";
    std::fs::write(root.join("Cargo.toml"), toml).unwrap();
    let seen: BTreeSet<Vec<String>> = (0..20)
        .map(|_| {
            let deps = Resolver::new(&root).dependencies(Lang::Rust, "src/net.rs", Vec::new());
            deps.iter().map(|d| d.import.spec.clone()).collect()
        })
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen.iter().all(|specs| !specs.is_empty()));
}

/// File quá cỡ hay symlink mà `mod` trỏ tới: không đọc, như phần còn lại của bộ quét.
#[test]
#[cfg(unix)]
fn khong_doc_symlink_va_file_qua_co() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-symlink-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    let put = |file: &str, body: &str| std::fs::write(root.join(file), body).unwrap();
    put("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n");
    put("src/lib.rs", "mod a;\nmod b;\nmod x;\nmod big;\nmod x2;\npub use x::*;\npub use big::*;\n");
    put("src/a.rs", "use crate::Secret;\nuse crate::Large;\n");
    put("src/b.rs", "pub struct Secret;\npub struct Large;\n");
    put("outside.txt", "pub use crate::b::Secret;\n");
    put("src/big.rs", &format!("pub use crate::b::Large;\n{}", "// đệm\n".repeat(600_000)));
    std::os::unix::fs::symlink("../outside.txt", root.join("src/x.rs")).unwrap();
    std::os::unix::fs::symlink(".", root.join("src/x2")).unwrap();
    let resolver = Resolver::new(&root);
    let deps = resolver.dependencies(Lang::Rust, "src/a.rs", Vec::new());
    let _ = std::fs::remove_dir_all(&root);
    let to = |line: usize| {
        let of_line = deps.iter().filter(|d| d.import.line == line);
        of_line.flat_map(|d| d.targets.clone()).collect::<Vec<_>>()
    };
    let b = Resolved::Path("src/b.rs".into());
    assert!(!to(1).contains(&b) && !to(2).contains(&b), "{:?} {:?}", to(1), to(2));
}

/// Mã cố tình: mỗi ca từng mất từ vài giây tới vô hạn.
#[test]
fn ma_co_tinh_khong_lam_treo() {
    let globs = |n: usize| {
        let open: String = (0..n).map(|i| format!("{{ use m0::q{i}::*; use m1::q{i}::*; use m2::q{i}::*;\n")).collect();
        format!("fn f() {{\n{open}zz::q::r();\n{}}}\n", "}".repeat(n))
    };
    let boom = "macro_rules! g { ($($t:tt)*) => { g! { $($t)* $($t)* } g! { x $($t)* } } }\ng! { a b c d }\n";
    let calls = format!("macro_rules! g {{ ($n:ident) => {{ $n::open() }} }}\nfn f() {{ {}redis{} }}\n", "g!(".repeat(20_000), ")".repeat(20_000));
    let mounts: String = (0..7)
        .map(|i| format!("=== src/f{i}.rs\n#[cfg(x{i})] #[path = \"f{}.rs\"] mod p;\n#[cfg(y{i})] #[path = \"f{}.rs\"] mod q;\n", i + 1, i + 1))
        .collect();
    let many: String = (0..8).map(|i| format!("=== src/m{i}.rs\n{boom}")).collect();
    let mods: String = (0..8).map(|i| format!("mod m{i};\n")).collect();
    let repo = format!(
        "=== Cargo.toml\n[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nredis = \"1\"\n\
         === src/lib.rs\nmod a; mod globs; mod calls; mod words;\n#[path = \"f0.rs\"] mod f;\n{mods}\
         === src/a.rs\nuse redis::X; // § @redis\n\
         === src/globs.rs\n{}=== src/words.rs\n{}\n=== src/calls.rs\n{calls}{mounts}=== src/f7.rs\n{boom}{many}",
        globs(14),
        "const ".repeat(100_000),
    );
    let start = testclock::Clock::start();
    kiem_moi("co-tinh", &repo);
    assert!(start.elapsed().as_secs() < 60, "mất {:?}", start.elapsed());
}

/// `use` một hàm hay macro không che module cùng tên tới từ glob: rustc để hai thứ ở hai
/// không gian tên.
#[test]
fn use_ham_khong_che_module_tu_glob() {
    kiem(
        "ham-va-glob",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
serde_json = "1"
=== src/lib.rs
pub mod m; pub mod n; pub mod u; pub mod v; pub mod w; pub mod fac; pub mod x; pub mod t;
=== src/m.rs
pub fn redis() {}
pub fn net() {}
=== src/n.rs
pub mod redis; pub mod net; pub mod json; pub mod fmt;
=== src/n/redis.rs
pub fn who() {}
=== src/n/net.rs
pub fn who() {}
=== src/n/json.rs
pub fn who() {}
=== src/n/fmt.rs
pub fn who() {}
=== src/t.rs
pub mod net { pub fn who() {} }
=== src/u.rs
use crate::m::redis; // § m
use crate::n::*; // § n
fn p() {
    redis(); // § -
    redis::who(); // § n/redis
}
=== src/v.rs
use serde_json::json; // § @serde_json
use crate::n::*; // § n
fn p() {
    json!();
    json::who(); // § n/json @serde_json
}
=== src/w.rs
use std::fmt; // § @std
use crate::t::net; // § t
use crate::n::*; // § n
fn p() {
    fmt::who(); // § @std
    net::who(); // § t
}
=== src/fac.rs
pub use crate::n::*; // § n
pub use crate::m::net; // § m
=== src/x.rs
fn p() {
    crate::fac::net::who(); // § fac n/net
}
fn q() {
    use crate::n::*; // § n
    {
        use crate::m::net; // § m
        net::who(); // § n/net
    }
}
"#,
    );
}

/// `pub(crate) use crate::redis;` viết ở gốc: đưa lại một tên mà gốc có nhờ glob.
#[test]
fn dua_lai_ten_tu_glob_bang_duong_day_du() {
    for (tag, own) in [("crate", "crate::redis"), ("self", "self::redis")] {
        kiem(
            &format!("dua-lai-{tag}"),
            &r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
pub mod n; pub mod u; pub mod k;
use n::*;
pub(crate) use OWN;
=== src/n.rs
pub mod redis;
=== src/n/redis.rs
pub fn who() {}
=== src/k.rs
pub mod d {
    use crate::n::*; // § n
    pub use super::d::redis; // § -
}
=== src/u.rs
use crate::*;
fn p() {
    redis::who(); // § n/redis
    crate::redis::who(); // § n/redis
    crate::k::d::redis::who(); // § k n/redis
}
"#
            .replace("OWN", own),
        );
    }
}

/// `#[cfg(…)] use b::*;` trong thân hàm chỉ che tên ở cấu hình đó.
#[test]
fn glob_co_cfg_trong_than_ham() {
    kiem(
        "glob-ham-cfg",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
pub mod m; pub mod n; pub mod u; pub mod v;
=== src/m.rs
pub mod net { pub fn who() {} }
=== src/n.rs
pub mod redis;
pub mod net { pub fn who() {} }
=== src/n/redis.rs
pub fn who() {}
=== src/u.rs
fn p() {
    #[cfg(feature = "a")] use crate::n::*; // § n
    redis::who(); // § @redis n/redis
}
=== src/v.rs
use crate::m::*; // § m
fn p() {
    #[cfg(feature = "a")] use crate::n::*; // § n
    net::who(); // § m n
}
"#,
    );
}

/// Edition 2015: `use redis::X` tính từ gốc crate, kể cả tên gốc có nhờ glob; có rồi thì
/// không phải là crate.
#[test]
fn edition_2015_glob_o_goc_che_crate() {
    kiem(
        "2015-glob",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2015"
[dependencies]
redis = "1"
=== src/lib.rs
pub mod n; pub mod u;
use n::*;
=== src/n.rs
pub mod redis;
=== src/n/redis.rs
pub fn who() {}
=== src/u.rs
use redis::who; // § n/redis
"#,
    );
}

/// Lời gọi macro lồng trong một macro rất dài vẫn được khai triển.
#[test]
fn loi_goi_long_trong_macro_dai() {
    let filler: String = (0..200).map(|i| format!("    pub fn f{i}(a: u8) -> u8 {{ a + {i} }}\n")).collect();
    kiem(
        "long-dai",
        &r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
cfg-if = "1"
=== src/lib.rs
macro_rules! backend { ($n:ident) => { use $n::Client; } }
macro_rules! own { ($($i:item)*) => { $($i)* } }
mod a; mod b; mod c;
=== src/a.rs
pub struct Client;
=== src/b.rs
cfg_if::cfg_if! { if #[cfg(all())] { // § @cfg_if
    backend!(redis); // § @redis
FILLER} }
=== src/c.rs
use crate::a; // § a
own! {
    backend!(a); // § a
FILLER}
"#
        .replace("FILLER", &filler),
    );
}

/// Mẫu macro có phần tùy chọn đứng sau `$t:ty`; `$i:ident` không nhận `_`; `::$x::f` trong thân
/// macro không phải crate tên `x`.
#[test]
fn mau_macro_doc_dung_nhanh() {
    kiem(
        "mau-macro",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
kafka = "1"
=== src/lib.rs
macro_rules! dep { ($t:ty $(as $n:ident)?) => { $( const _: fn() = ::$n::open; )? } }
macro_rules! eq { ($t:ty $(= $n:ident)? ; $u:ident) => { $( const _: fn() = ::$n::open; )? } }
macro_rules! pick { ($i:ident) => {}; (_) => { pub use crate::a as q; } }
macro_rules! open { ($redis:ident) => { const _: fn() = ::$redis::open; } } // § -
mod a; mod b;
=== src/a.rs
pub struct X;
=== src/b.rs
dep!(u8 as redis); // § @redis
dep!(Vec<u8>); // § -
eq!(u8 = kafka; z); // § @kafka
eq!(u8; z); // § -
mod c { pick!(_); } // § -
fn g() { c::q::X; } // § a
fn f() { open!(kafka); } // § @kafka
"#,
    );
}

/// Hàm khai trong `extern "C" { … }`, `static ref` của `lazy_static!`: tới từ glob thì đích
/// vẫn là nơi khai. Macro xuất ra nhờ `cfg_attr` cũng vậy.
#[test]
fn ten_khai_trong_khoi_extern() {
    kiem(
        "khoi-extern",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod ffi; mod lazy; mod mac; mod u;
pub use ffi::*;
pub use lazy::*;
=== src/ffi.rs
unsafe extern "C" {
    pub fn parse();
    pub static LEVEL: u8;
}
#[cfg(unix)] extern { pub fn only_unix(); }
fn after() { super::u::g(); } // § u
=== src/lazy.rs
lazy_static::lazy_static! { pub static ref ZED: u8 = 1; }
=== src/mac.rs
#[cfg_attr(all(), macro_export)] macro_rules! gen { () => {} }
=== src/u.rs
pub fn g() {
    crate::parse(); // § ffi
    crate::LEVEL; // § ffi
    crate::only_unix(); // § ffi
    crate::ZED; // § lazy
    crate::gen!(); // § mac
}
"#,
    );
}

/// `diagnostic::emit()` là đường dẫn; `#[diagnostic::on_unimplemented]` thì không.
#[test]
fn module_trung_ten_cong_cu() {
    kiem(
        "ten-cong-cu",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod diagnostic; mod miri; mod u;
=== src/diagnostic.rs
pub fn emit() {}
=== src/miri.rs
pub fn run() {}
=== src/u.rs
use super::*; // § lib
#[diagnostic::on_unimplemented(message = "x")] pub trait T {} // § -
#[allow(clippy::all, clippy::pedantic)] // § -
fn f() {
    #![allow(clippy::nursery)] // § -
    diagnostic::emit(); // § diagnostic
    miri::run(); // § miri
}
"#,
    );
}

/// `cfg_attr` lồng nhau, phẩy cuối trong `cfg(…,)`, `;` trong kiểu mảng.
#[test]
fn dieu_kien_viet_la() {
    kiem(
        "cfg-la",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[cfg_attr(a, cfg_attr(b, path = "alt.rs"))] mod sys;
#[cfg(q)] #[path = "x.rs"] mod z;
#[cfg(not(q))] #[path = "y.rs"] mod z;
fn f() {
    sys::g(); // § alt sys
}
#[cfg(q,)] fn g() { z::h(); } // § x
#[cfg(q)] fn h(a: [u8; 4]) { z::m(); } // § x
#[cfg(not(q))] const K: [u8; 1] = z::k(); // § y
=== src/alt.rs
pub fn g() {}
=== src/sys.rs
pub fn g() {}
=== src/x.rs
pub fn h() {} pub fn m() {}
=== src/y.rs
pub const fn k() -> u8 { 1 }
"#,
    );
}

/// Macro ghép ra đường dẫn quay về chính file đang viết, rồi tên đó tới từ glob của file.
#[test]
fn macro_ghep_duong_ve_chinh_file() {
    kiem(
        "ghep-ve-minh",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
macro_rules! g { ($n:ident, $w:ident) => { $n::$w } }
mod b; mod k;
pub const W0: u8 = 0;
=== src/b.rs
#[path = "e2.rs"] pub mod e;
pub use crate::*;
=== src/e2.rs
pub const ME: u8 = 1;
pub use crate::b::*; // § b
pub fn f() -> u8 { g!(e, W0) } // § lib
pub fn h() -> u8 { g!(e, ME) } // § -
pub use crate::k::Q; // § k
pub fn q() -> u8 { g!(e, Q) } // § -
=== src/k.rs
pub const Q: u8 = 2;
"#,
    );
}

/// `use` một module che module cùng tên từ glob, hỏi file nào trước cũng vậy.
#[test]
fn use_module_che_glob_khong_tuy_thu_tu() {
    for order in ["mod m; mod n; mod u;", "mod u; mod n; mod m;"] {
        kiem(
            "che-thu-tu",
            &r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
ORDER
=== src/m.rs
pub mod util;
pub(crate) use util as redis; // § m/util
pub(crate) use crate::n::*; // § n
=== src/m/util.rs
pub fn who() {}
=== src/n.rs
pub mod redis;
=== src/n/redis.rs
pub fn who() {}
=== src/u.rs
use crate::m::redis; // § m/util
fn p() { redis::who(); } // § m/util
"#
            .replace("ORDER", order),
        );
    }
}

/// `use crate::m::net;` riêng tư, viết trong `m`, thu hẹp phạm vi của tên tới từ `pub use …::*`:
/// crate khác không còn thấy nó.
#[test]
fn dua_lai_rieng_tu_thu_hep_pham_vi() {
    // Câu cuối: nhập đích danh một module khác thì cũng che.
    for (k, vis) in ["use crate::m::net;", "pub(crate) use crate::m::net;", "use crate::net;"].into_iter().enumerate() {
        kiem(
            &format!("thu-hep-{k}"),
            &r#"=== Cargo.toml
[workspace]
members = ["app", "sib"]
=== sib/Cargo.toml
[package]
name = "sib"
edition = "2021"
=== sib/src/lib.rs
pub mod m; pub mod n; pub mod net { }
=== sib/src/n.rs
pub mod net;
=== sib/src/n/net.rs
pub fn who() {}
=== sib/src/m.rs
pub use crate::n::*;
VIS
=== app/Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
sib = { path = "../sib" }
=== app/src/lib.rs
pub mod k; pub mod u;
=== app/src/k.rs
pub mod net { pub fn who() {} }
=== app/src/u.rs
use crate::k::*;
use sib::m::*;
fn p() { net::who(); } // § app/src/k
"#
            .replace("VIS", vis),
        );
    }
}

/// `#[cfg_attr(…, path = "…")]` trước `mod x { … }`: mỗi cấu hình một thư mục.
#[test]
fn path_co_dieu_kien_tren_mod_co_than() {
    kiem(
        "path-than",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[cfg_attr(unix, path = "nix")]
mod sys {
    pub mod io;
    #[cfg_attr(target_os = "linux", path = "gnu")]
    pub mod deep { pub mod net; }
}
use crate::sys::io::open; // § nix/io sys/io
use crate::sys::deep::net::x; // § nix/gnu/net nix/deep/net sys/deep/net
#[cfg(windows)]
use crate::sys::io::close; // § sys/io
mod user;
=== src/user.rs
pub struct K;
=== src/nix/io.rs
use crate::user::K; // § user
=== src/sys/io.rs
use crate::user::K; // § user
=== src/nix/gnu/net.rs
use super::super::io::open; // § nix/io
=== src/nix/deep/net.rs
use super::super::io::open; // § nix/io
=== src/sys/deep/net.rs
use super::super::io::open; // § sys/io
"#,
    );
}

/// Thuộc tính dài và nhiều bao nhiêu cũng đọc hết.
#[test]
fn thuoc_tinh_dai_va_nhieu() {
    let long = (0..600).map(|i| format!("feature = \"f{i}\"")).collect::<Vec<_>>().join(", ");
    let many = "#[allow(dead_code)]\n".repeat(200);
    kiem(
        "thuoc-tinh",
        &format!(
            r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[path = "far.rs"]
#[doc(alias({long}))]
mod near;
#[path = "wide.rs"]
{many}mod thin;
#[cfg(any({long}))]
#[path = "a.rs"]
mod os;
#[cfg(not(any({long})))]
#[path = "b.rs"]
mod os;
#[cfg(any({long}))]
use crate::os::x; // § a
use crate::near::x; // § far
use crate::thin::x; // § wide
=== src/far.rs
=== src/wide.rs
=== src/a.rs
=== src/b.rs
"#
        ),
    );
}

/// Một macro có hàng trăm bản, mỗi bản một `cfg`.
#[test]
fn macro_nhieu_ban_theo_cfg() {
    let all: String = (0..200)
        .map(|i| format!("#[cfg(feature = \"f{i}\")] macro_rules! g {{ ($n:ident) => {{ pub mod $n {{ pub use crate::k{}::*; }} }} }}\n", i / 199))
        .collect();
    kiem(
        "macro-nhieu-ban",
        &format!(
            r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
mod k0; mod k1;
{all}
g!(redis);
fn f() {{ redis::sub::open(); }} // § k0/sub k1/sub ?redis
=== src/k0.rs
pub mod sub;
=== src/k1.rs
pub mod sub;
=== src/k0/sub.rs
=== src/k1/sub.rs
"#
        ),
    );
}

/// `struct` viết thường trùng tên crate, tới qua mấy tầng glob: nó che crate.
#[test]
fn kieu_viet_thuong_qua_nhieu_glob() {
    kiem(
        "kieu-thuong",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
pub mod a; pub mod b; pub mod c; pub mod u; pub mod v;
=== src/a.rs
pub use crate::b::*; // § b
=== src/b.rs
pub use crate::c::*; // § c
=== src/c.rs
pub struct redis;
impl redis { pub fn open() {} }
=== src/u.rs
use crate::a::*; // § a
fn f() { redis::open(); } // § c
=== src/v.rs
use crate::b::*; // § b
fn f() { redis::open(); } // § c
"#,
    );
}

/// Lời gọi quá dài để khai triển mà nhận tên một module: nói là không chắc, không im lặng.
#[test]
fn macro_qua_dai_nhan_ten_module() {
    let long = "1, ".repeat(5_000);
    kiem(
        "dai-module",
        &format!(
            r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod net; mod own; mod far;
macro_rules! g {{ ($n:ident, $($x:expr,)*) => {{ $n::open() }} }}
fn f() {{ use crate::net; // § net
    g!(net, {long}); }} // § ?net
fn h() {{ g!(net, 1,); }} // § net
=== src/net.rs
pub fn open() {{}}
=== src/own.rs
=== src/far.rs
"#
        ),
    );
}

/// Một tên có quá nhiều đích thì nói ra, không im lặng bỏ phần sau.
#[test]
fn qua_nhieu_dich_thi_bao() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-cut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"app\"\nedition = \"2021\"\n").unwrap();
    let mut lib = String::new();
    for i in 0..400 {
        lib.push_str(&format!("mod m{i};\n#[cfg(feature = \"f{i}\")] use crate::m{i} as k;\n"));
        std::fs::write(root.join(format!("src/m{i}.rs")), "pub fn x() {}\n").unwrap();
    }
    lib.push_str("fn f() { k::x(); }\n");
    std::fs::write(root.join("src/lib.rs"), lib).unwrap();
    let resolver = Resolver::new(&root);
    let cut = |f: &str| resolver.dependencies(Lang::Rust, f, Vec::new()).iter().any(|d| d.targets == [Resolved::Cut]);
    assert!(!cut("src/m0.rs"));
    assert!(cut("src/lib.rs"));
    let _ = std::fs::remove_dir_all(&root);
}

/// `use crate::*;` rồi dùng tên trần: là phụ thuộc tới nơi khai tên đó, như `use crate::T;`.
#[test]
fn ten_tran_toi_tu_glob() {
    kiem(
        "glob-tran",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
redis = "1"
=== src/lib.rs
pub mod a; pub mod b; pub mod net; pub mod facade; pub mod own; pub mod c; pub mod e;
pub use net::{T, U, open, close, LIMIT, twice};
pub use e::*;
pub use redis::Client;
=== src/net.rs
pub struct T; pub struct U; pub fn open() {} pub fn close() {} pub fn twice() {} pub const LIMIT: u8 = 1;
=== src/facade.rs
pub use crate::net::T;
=== src/a.rs
use crate::*; // § lib
pub fn f(x: T) { // § net
    let y = LIMIT; // § net
    open(); // § net
    let c: Client; // § @redis
    s.close(); // § -
}
=== src/b.rs
use crate::*; // § lib
pub struct W<T>(T); // § -
pub fn g<U: Copy, V>(open: impl Fn(), x: U) { open(); } // § -
pub fn h() { let close = 1; k(|close| close(2)); } // § -
pub fn i() { let _ = || { let open = 1; }; } fn j() { open(); } // § net
pub fn n<T: Default>() { T::default(); } // § -
fn o(x: T) {} // § net
mod inner { fn f(x: U) {} } // § -
mod with { use crate::*; fn f(x: U) {} } // § lib net
=== src/c.rs
fn f() { crate::twice(); crate::e::only(); } // § net e
=== src/e.rs
pub fn twice() {} pub fn only() {}
=== src/own.rs
use crate::facade::*; // § facade
pub fn f(x: T) {} // § -
"#,
    );
}

/// Macro khai ở file khác, thân viết `super::…` hay ghép `$crate::$n`: lời gọi quá dài vẫn
/// phải nói ra module mà nó có thể dùng.
#[test]
fn macro_qua_dai_viet_super_hay_crate() {
    let rows = "1, ".repeat(5_000);
    let many: String = (0..300).map(|i| format!("n{i}, ")).collect();
    kiem_moi(
        "dai-super",
        &format!(
            r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
#[macro_use] mod mac; pub mod a; pub mod net; pub mod deep; pub use net::open;
=== src/mac.rs
macro_rules! table {{ ($($v:expr,)*) => {{ pub static T: &[super::net::R] = &[$(super::net::R($v)),*]; }} }}
macro_rules! of {{ ($n:ident, $($v:expr,)*) => {{ $crate::$n::open() }} }}
macro_rules! up {{ ($n:ident, $($v:expr,)*) => {{ super::$n::open() }} }}
macro_rules! item {{ ($n:ident, $($v:expr,)*) => {{ $crate::deep::$n() }} }} // § deep
macro_rules! root {{ ($n:ident) => {{ $crate::$n() }} }}
=== src/net.rs
pub struct R(pub u32); pub fn open() {{}}
=== src/deep.rs
pub fn go() {{}}
=== src/a.rs
table! {{ {rows} }} // § ?net
fn f() {{ of!(net, {rows}); }} // § ?net
fn g() {{ up!(net, {rows}); }} // § ?net
fn h() {{ item!(go, {rows}); }} // § -
fn j() {{ root!(open); }} // § net
fn i() {{ of!({many} net, {rows}); }} // § ?net
"#
        ),
    );
}

/// Kết quả đã cụt được giữ lại cho file sau: file sau cũng phải nói là cụt.
#[test]
fn cham_tran_roi_thi_file_sau_cung_bao() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-cut2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"app\"\nedition = \"2021\"\n").unwrap();
    let mut lib = String::from("mod a; mod b; mod c;\n");
    for i in 0..300 {
        lib.push_str(&format!("mod m{i};\n#[cfg(target_os = \"o{i}\")] pub use crate::m{i} as k;\n"));
        std::fs::write(root.join(format!("src/m{i}.rs")), "pub fn x() {}\n").unwrap();
    }
    std::fs::write(root.join("src/lib.rs"), lib).unwrap();
    std::fs::write(root.join("src/a.rs"), "fn f() { crate::k::x(); }\n").unwrap();
    std::fs::write(root.join("src/b.rs"), "#[cfg(target_os = \"o299\")] fn f() { crate::k::x(); }\n").unwrap();
    // 70 thư mục cho một `mod` có thân, và chỉ thư mục thường lệ có file.
    let dirs: String = (0..70).map(|i| format!("#[cfg_attr(feature = \"f{i}\", path = \"p{i}\")]\n")).collect();
    std::fs::write(root.join("src/c.rs"), format!("{dirs}mod q {{ mod net; }}\nfn f() {{ q::net::x(); }}\n")).unwrap();
    std::fs::create_dir_all(root.join("src/c/q")).unwrap();
    std::fs::write(root.join("src/c/q/net.rs"), "pub fn x() {}\n").unwrap();
    let cut = |r: &Resolver, f: &str| r.dependencies(Lang::Rust, f, Vec::new()).iter().any(|d| d.targets == [Resolved::Cut]);
    let all = Resolver::new(&root);
    assert!(cut(&all, "src/a.rs") && cut(&all, "src/b.rs"));
    assert!(cut(&Resolver::new(&root), "src/c.rs"));
    let _ = std::fs::remove_dir_all(&root);
}

/// `cfg_attr(…, path)` nối nhau qua ba file là 27.000 module của cùng một file 2.000 hàm.
#[test]
fn nhieu_thu_muc_noi_nhau_khong_treo() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-views-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"app\"\nedition = \"2021\"\n").unwrap();
    std::fs::write(root.join("src/lib.rs"), "mod net; mod l0;\n").unwrap();
    std::fs::write(root.join("src/net.rs"), "").unwrap();
    for n in 0..3 {
        let dirs: String = (0..30).map(|i| format!("#[cfg_attr(feature = \"g{n}_{i}\", path = \"s{i}\")]\n")).collect();
        std::fs::write(root.join(format!("src/l{n}.rs")), format!("{dirs}mod w {{ #[path = \"../l{}.rs\"] pub mod y; }}\n", n + 1)).unwrap();
        for i in 0..30 {
            std::fs::create_dir_all(root.join(format!("src/s{i}"))).unwrap();
        }
    }
    let leaf: String = (0..2_000).map(|i| format!("pub fn f{i}() {{ crate::net::q{i}(); }}\n")).collect();
    std::fs::write(root.join("src/l3.rs"), leaf).unwrap();
    let clock = testclock::Clock::start();
    let deps = Resolver::new(&root).dependencies(Lang::Rust, "src/l3.rs", Vec::new());
    assert!(deps.iter().any(|d| d.targets.contains(&Resolved::Path("src/net.rs".into()))));
    assert!(clock.elapsed().as_secs() < 30, "{:?}", clock.elapsed());
    let _ = std::fs::remove_dir_all(&root);
}

/// Tên trần viết thường: hàm đưa làm giá trị, kiểu của C. Biến, tham số, trường, phương thức
/// cùng tên thì không phải nó.
#[test]
fn ten_tran_viet_thuong_toi_tu_glob() {
    kiem(
        "glob-thuong",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod a; mod b; mod c; mod d; mod e; mod f; mod g; mod h; mod i; mod j; mod k; mod net;
pub use net::{open, fd_t};
=== src/net.rs
pub fn open(x: u8) -> u8 { x } pub struct fd_t;
=== src/a.rs
use crate::*; // § lib
fn f(v: Option<u8>) {
    v.map(open); // § net
}
=== src/b.rs
use crate::*; // § lib
fn f(x: fd_t) {} // § net
=== src/c.rs
use crate::*; // § lib
struct S { open: u8 }
impl S {
    fn open(&self) -> u8 { self.open }
    fn g(&self) -> u8 { open(self.open()) } // § net
}
=== src/d.rs
use crate::*; // § lib
fn f() {
    let open = open; // § net
}
=== src/e.rs
use crate::*; // § lib
fn f(v: Option<u8>) {
    match v { Some(open) if open > 1 => g(open), _ => {} }
    if let Some(open) = v { g(open); }
    for open in 0..3 { g(open); }
    v.map(|open| g(open)); let (open, _) = (1, 2); g(open);
}
=== src/f.rs
use crate::*; // § lib
fn f(v: Option<u8>) {
    v.map(|open| g(open)); if let Some(open) = v { g(open); }
    v.map(open); // § net
}
=== src/g.rs
use crate::*; // § lib
struct S { open: u8 } enum E { open, fd_t }
fn f((open, _): (u8, u8)) { let s = S { open }; let S { open } = s; matches!(s, S { open } if open > 1); }
=== src/h.rs
use crate::*; // § lib
extern "C" { fn open(x: u8); }
fn f() { open(1); }
=== src/i.rs
use crate::*; // § lib
trait T { type fd_t; }
impl T for u8 { type fd_t = fd_t; } // § net
=== src/j.rs
use crate::*; // § lib
mod open {}
fn f() { open(1); } // § net
=== src/k.rs
use crate::*; // § lib
fn f() { println!("{open}", open = 1); let x: fd_t = g(); } // § net
"#,
    );
}

/// Gói tên trùng từ khóa: viết `r#type`, mà tên gói và thư mục là `type`.
#[test]
fn goi_ten_trung_tu_khoa() {
    kiem(
        "ten-tu-khoa",
        r#"=== a/Cargo.toml
[package]
name = "a"
edition = "2021"
[dependencies]
type = { path = "../type" }
=== a/src/lib.rs
use r#type::r#use::go; // § type/src/use
=== type/Cargo.toml
[package]
name = "type"
edition = "2021"
=== type/src/lib.rs
pub mod r#use;
=== type/src/use.rs
pub fn go() {}
"#,
    );
}

/// Các cách viết từng làm sót hay báo nhầm tên trần tới từ glob.
#[test]
fn ten_tran_cac_cach_viet_kho() {
    let one = |name: &str, body: &str| format!("=== src/{name}.rs\nuse crate::*; // § lib\n{body}\n");
    let mut repo = String::from(
        "=== Cargo.toml\n[package]\nname = \"app\"\nedition = \"2024\"\n=== src/net.rs\npub struct T; pub struct Error; pub fn K() {} pub struct st { a: u8 } pub fn st(x: u8) {} pub fn open(x: u8) -> u8 { x } pub const LIMIT: u8 = 1; pub static mut COUNT: u8 = 0; pub const low: u8 = 1; pub fn r#move(a: u8) {} pub enum Shape { Red, Sq(u8), Circle { r: u8 }, Call(u8), Item } pub use Shape::*;\n#[macro_export] macro_rules! unrelated { () => {} } macro_rules! mac { () => { 1 } } pub(crate) use mac;\n",
    );
    let cases = [
        ("a1", "fn f(p: *const T) {} // § net"),
        ("a2", "use std::error::Error as StdError; // § @std\nfn f() -> Error { Error } // § net"),
        ("a3", "fn f<F: Fn(u8, T)>(f: F) {} // § net"),
        ("a4", "fn f<'a>(v: &'a [u8]) -> impl Iterator<Item = u8> + use<'a> { v.iter().map(|x| open(*x)) } // § net"),
        ("a5", "fn f() -> u8 { mac!() } // § net"),
        ("a6", "fn f() { println!(\"{LIMIT:>3} {{T}}\"); } // § net"),
        ("a7", "#[cfg(windows)] fn open(x: u8) -> u8 { 0 }\nfn f() { open(1); } // § net"),
        ("a8", "fn f(v: Option<u8>) { match v { Some(_) if true => {} None => { open(1); } _ => {} } } // § net"),
        ("b1", "fn f(v: Option<u8>) { if let Some(open) = v && open > 1 { g(open); } }"),
        ("b2", "fn f(v: Option<u8>) { if let Some(open) = unsafe { g() } { g(open); } }"),
        ("b3", "fn f(v: Option<u8>) { for open in match v { Some(_) => 0..1, _ => 0..2 } { g(open); } }"),
        ("b4", "fn f(v: Option<u8>) { match v { Some(open) => if open > 1 { g(open) } Some(open) => g(open), _ => {} } }"),
        ("b5", "macro_rules! id { ($n:ident) => { struct $n; } }\nid!(T);\nfn f(x: T) {}"),
        ("b6", "fn f() { let open = 1; println!(\"{open}\"); }"),
        ("a9", "#[cfg(windows)] fn f() { open(1); } // § net\n#[cfg(unix)] fn open(x: u8) {}"),
        ("c1", "fn f(t: T) {} // § net"),
        ("c2", "fn g<I: Iterator<Item = T>, T>(i: I, t: T) {}"),
        ("c3", "#[cfg(windows)] fn open(x: u8) {}\n#[cfg(windows)] fn f() { open(1); }"),
        ("c4", "fn f() { let v = vec![\"{LIMIT}\"]; println!(\"{}\", \"{LIMIT}\"); assert_eq!(1, 1, \"{LIMIT}\"); } // § net"),
        ("c5", "fn f() { let v = vec![\"{LIMIT}\"]; println!(\"{}\", \"{LIMIT}\"); assert_eq!(\"{LIMIT}\", v); }"),
        ("c6", "fn f(v: Option<u8>) -> u8 { match v { None => 'a: { break 'a 1 } Some(open) => open } }"),
        ("c7", "use crate::own::mac; // § own\nfn f() -> u8 { mac!() }"),
        ("d1", "fn T() {}\nfn f(x: Vec<T>) { T(); } // § net"),
        ("d2", "fn f(st: *mut st) { g(st); } // § net"),
        ("d3", "fn f() { let st: st = g(); h(st); } // § net"),
        ("d4", "struct st { a: u8 }\nfn f(x: st) {}\nfn g() { st(1); } // § net"),
        ("d5", "macro_rules! k { ($n:ident, $e:expr) => { let $n = $e; }; }\nfn f() { k!(open, 1); g(open); }"),
        ("d6", "macro_rules! k { ($n:ident, $e:expr) => { let $n = $e; }; }\nfn f() { k!(z, open); } // § net"),
        ("d7", "fn f(x: K) {} // § own"),
        ("d8", "fn f() { K(); } // § net"),
        ("d9", "fn f<const LIMIT: usize>(x: [u8; LIMIT]) {} fn g(x: [u8; LIMIT]) {} // § net"),
        ("e1", "#[cfg(test)] mod tests {\n use super::*;\n fn t() { open(1); } // § net\n}"),
        ("e2", "#[derive(Debug)] struct S {\n #[arg(long, default_value_t = LIMIT)] a: u8, // § net\n}"),
        ("e3", "fn f() { println!(\"{:0COUNT$}\", 3); } // § net"),
        ("e4", "fn f() { let p = &raw const LIMIT; } // § net"),
        ("e5", "fn f(o: Option<u8>) { match o { Some(v) => p::<_, u8>(v, open), None => 0 } } // § net"),
        ("e6", "macro_rules! k { ($v:expr) => { $v }; ($n:ident = $v:expr) => { let $n = $v; } }\nfn f() { k!(LIMIT) } // § net"),
        ("e7", "macro_rules! k { ($n:ident) => { let $n = $n()?; } }\nfn f() { k!(open); } // § net"),
        ("e8", "impl Foo<{ 1 }> { fn open(&self) { open(1) } } // § net"),
        ("e9", "fn f(a: &Set, open: u8) { for x in a.union(&b) { g(open); } let h: fn(u8) -> u8 = g(open); S { r#type: k, open } }"),
        ("g1", "fn f() { const LIMIT: usize = 2; let a: Buf<LIMIT> = Buf; }"),
        ("g2", "fn f() { select! { x = open => { g(x); } } } // § net"),
        ("g3", "fn f() { o.map(|open| p::<u8, u8>(open, |q| q)); }"),
        ("g4", "struct J { r#use: u8, k: T } // § net"),
        ("g5", "fn f() { let a = j.r#use + open(); } // § net"),
        ("g6", "fn f<T>() { let v = [0u8; size_of::<T>()]; }"),
        ("g7", "fn f(st: u8) { let v = [0u8; size_of::<st>()]; } // § net"),
        ("g8", "fn f(open: u8) { g(r#type as u8, open); for r#type in v { g(open); } }"),
        ("g9", "#[instrument(fields(a = open))]\npub fn f(open: u8) {}"),
        ("h1", "#[wasm_bindgen(js_name = open)] pub fn f() {}"),
        ("h2", "#[case(open(1), 1)] fn f() {} // § net"),
        ("h3", "#[uses(open(), 1)] fn f() {} // § net"),
        ("h4", "#[uses(x = mac!())] fn f() {} // § net"),
        ("h5", "#[case(open(1), 1)] fn f(#[case] open: u8) {} // § net"),
        ("h6", "#[case::one(open, 1)] fn f(#[case] g: G) {} // § net @case"),
        ("h7", "#[wasm_bindgen(js_name = T)] pub struct J;"),
        ("h8", "#[wasm_bindgen(extends = T)] pub struct J; // § net"),
        ("h9", "#[deco(a = |open| open)] pub struct J;"),
        ("k1", "#[uses(open, 1)] fn f() {} // § net"),
        ("k2", "#[uses(open)] fn f(open: u8) {}"),
        ("k3", "struct S {\n #[arg(open)] a: u8,\n #[serde(open)] b: u8,\n}"),
        ("k4", "#[error(\"{}\", open(.0))] struct S; // § net"),
        ("k5", "#[display(\"{} {}\", open, 1)] struct S { open: u8 }"),
        ("k6", "#[deco(a = |open| open, b = open())] pub struct J; // § net"),
        ("k7", "fn a() { fn open(x: u8) {} { use crate::*; open(1) } } // § net lib"),
        ("k8", "fn a() { let open = 1; { use crate::*; let open = 2; g(open); } g(open); }"),
        ("k9", "fn a() { use crate::*; let open = 1; { use crate::*; g(open); } } // § net lib"),
        ("m1", "fn f(#[from(open)] s: u8) {} // § net"),
        ("m2", "enum E {\n #[snafu(display(\"{} {}\", open(id), st))] A { id: u8, st: u8 }, // § net\n}"),
        ("m3", "struct S {\n #[garde(custom(open))] a: u8, // § net\n}"),
        ("m4", "#[display(\"{}\", v.map(open))] struct S { v: u8 } // § net"),
        ("m5", "fn a(open: u8) { use crate::*; open(1) } // § net lib"),
        ("m6", "fn a() { let open = 1; { use crate::*; { use self::K::*; open(1) } } } // § net lib"),
        ("m7", "fn a() { use crate::*; fn open(x: u8) {} open(1) }"),
        ("m8", "fn a() { struct T {} { use crate::*; let a = T; } } // § net lib"),
        ("m9", "#[display(\"{} {}\", open, st)] pub struct S<K, V> where K: A, V: B { open: K, st: V }"),
        ("n1", "fn a() { struct T { a: u8 } { use self::K::*; let c = T { a: 1 }; } }"),
        ("n2", "fn a() { const LIMIT: usize = 2; { use self::K::*; let a: Buf<LIMIT> = Buf; } }"),
        ("o1", "#[derive(Debug)] struct S {\n #[serde(default = \"open\")] a: u8, // § net\n}"),
        ("o2", "#[derive(Debug)] struct S {\n #[serde(with = \"crate::net\")] a: u8, // § net\n}"),
        ("o3", "#[derive(Debug)] struct S {\n #[serde(skip_serializing_if = \"crate::net::open\")] a: u8, // § net\n}"),
        ("o4", "#[derive(Debug)] struct S {\n #[serde(rename = \"open\", alias = \"crate::net\")] a: u8,\n}"),
        ("o5", "#[derive(Debug)] struct S {\n #[cfg_attr(feature = \"s\", serde(from = \"Vec<T>\"))] a: u8, // § net\n}"),
        ("o6", "fn f() { asm!(\"{}\", const LIMIT); } // § net"),
        ("o7", "#[derive(Debug)] struct S {\n #[br(if(open(1)))] a: u8, // § net\n}"),
        ("o8", "#[derive(Debug)] struct S {\n #[debug(\"{}\", open(1))] a: u8, // § net\n}"),
        ("o9", "#[derive(Debug)] enum E {\n #[snafu(source(from(u8, open)))] A, // § net\n}"),
        ("p1", "#[derive(Debug)] enum E {\n #[error(\"max {LIMIT} {a}\")] A { a: u8 }, // § net\n}"),
        ("p2", "#[derive(Debug)] enum E {\n #[error(\"{LIMIT}\", LIMIT = 1)] A { a: u8 },\n #[error(\"{open}\")] B { open: u8 },\n}"),
        ("p3", "fn f(a: u8) { match a { low => 1, _ => 0 }; } // § net"),
        ("p4", "fn f(a: u8) { match a { open => 1, _ => 0 }; if let S { low } = a {} let k = |low: u8| 1; }"),
        ("p5", "fn f(r#use: u8) { match r#use { 1 => open(1), _ => 2 }; } // § net"),
        ("p6", "fn f() { r#move(1); } // § net"),
        ("q1", "#[derive(Debug)] #[serde(bound(serialize = \"X: crate::net::Tr\"), rename(serialize = \"open\"))] struct S<X> { a: X } // § net"),
        ("q2", "#[derive(Debug)] struct S {\n #[debug(\"{}\", open)] open: u8, #[debug(\"{low}\")] low: u8, #[garde(inner(open(min = 1)))] b: u8,\n #[prost(string, default = \"open\")] c: u8,\n}"),
        ("q3", "fn f(a: u8) { const low: u8 = 2; match a { low => 1, _ => 0 }; }"),
        ("q4", "fn f(a: u8) { match a { high => 1, _ => 0 }; } // § net"),
        ("q5", "#[derive(Debug)] enum E { A { #[debug(\"{}\", open)] open: u8, #[debug(\"{low}\")] low: u8 } }"),
        ("q6", "#[derive(Debug)] enum E { A { a: T } } // § net"),
        ("q7", "#[derive(Debug)] struct S {\n #[br(pre_assert(open(1)))] a: u8, // § net\n}"),
        ("q8", "#[derive(Debug)] struct S {\n #[br(map(open))] a: u8, // § net\n}"),
        ("q9", "enum E { A = unsafe { let open = 1; open + 1 }, B = 9 }"),
        ("r1", "#[derive(Debug)] struct S {\n #[x(check = \"crate::net::open\")] a: u8, // § net\n #[x(\"super::net::open\")] b: u8, // § net\n}"),
        ("r2", "#[derive(Debug)] struct S {\n #[x(with = \"open\")] a: u8, // § net\n}"),
        ("r3", "#[derive(Debug)] struct S {\n #[x(name = \"crate::net::open\")] a: u8, #[doc(alias = \"crate::net\")] b: u8, #[error(\"crate::net\")] c: u8,\n #[serde(rename(serialize = \"crate::net\"))] d: u8, #[x(label = \"open\")] e: u8,\n}"),
        ("r4", "fn f() { let g = st; } // § net"),
        ("r5", "struct K { a: u8 }\nfn f() { let g = K { a: 1 }; let h = K { a, b: 2 }; }"),
        ("r6", "fn f(a: u8) { match a { other => 1 }; }"),
        ("s1", "fn f() { let r = Red; g(Sq(1)); let c = Circle { r: 1 }; } // § net"),
        ("s2", "fn f(a: u8) { match a { again => 1, _ => 0 }; } // § net"),
        ("s6", "fn f() { let r = Inner; } // § own"),
        ("s7", "fn f() { let st { a } = g(); } // § net"),
        ("s3", "fn f() { rsx! { own { class: \"top\" } } }"),
        ("s4", "enum L { Red }\nuse L::Red; // § -\nfn f() { let r = Red; }"),
        ("s5", "#[case::one(\"crate::net::open\")] fn f() {}\n#[parameterized(input = {\"crate::net::open\"})] fn g() {}"),
        ("t1", "struct Circle { r: u8 }\nimpl Circle { fn a(&self) -> Circle { Circle { r: 1 } } }"),
        ("t2", "enum L { Red, Two }\nimpl L { fn f(&self) -> u8 { use L::*; match self { Red => 1, Two => 2 } } }\nfn f() { let r = Red; } // § net"),
        ("t3", "fn f() { g(Call(1)); } // § net\nfn g(c: Call) {} // § own"),
        ("t4", "fn f() -> Box<dyn Iterator<Item = u8>> { g() }\ntype Error = std::fmt::Error; // § @std"),
        ("t5", "fn f<T>(x: T) where\n    T: Clone,\n    Call: From<T> {} // § own"),
        ("t6", "fn f(a: u8) -> bool { a < Red as u8 } // § net\nfn g(i: usize, net: u8) -> bool { i < net as usize }"),
        ("t7", "struct Circle { r: u8 }\nfn f(c: Circle) { let Circle { r } = c; }"),
        ("t8", "enum L { Two }\nfn f() { #[cfg(windows)] use L::*; g(Two); g(Red); } // § net"),
        ("t9", "struct Q { x: <&'static Call as IntoIterator>::IntoIter } // § own"),
        ("t11", "fn f(x: <[Call] as AsRef<u8>>::Y) {} // § own"),
        ("t10", "struct Circle { r: u8 }\nfn f(c: Option<Circle>) { if let Some(Circle { r }) = c {} }\nfn g(c: Circle) { match c { Circle { r } if r > 1 => {} Circle { .. } => {} } }\nfn h(r: u8) -> Circle { Circle { r } }"),
        ("t12", "struct Circle { r: u8 }\nfn f(v: Vec<u8>) { v.into_iter().map(|r| Circle { r }); }\nfn g(c: Circle) { match c { Circle { ref r } if *r > 1 => {} _ => {} } }"),
        ("t13", "fn f(a: u8, b: usize, net: u8) -> bool { a < Red as u8 && b > ::std::mem::size_of::<u8>() } // § net @std"),
        ("t14", "fn f(a: usize, b: usize) -> bool { a < b || b > ::core::mem::size_of::<u8>() } // § @core\nfn g() { <Vec<(u8, &&u8)>>::std::mem(); }"),
        ("t15", "struct Circle { r: u8 }\nfn f(o: Option<u8>, mut c: Circle) { if let Some(r) = o { c = Circle { r }; } }"),
        ("t16", "fn f(a: u8, c: usize) { g(a < 10, c > ::core::mem::size_of::<u8>()); } // § @core\nfn g() { <Foo<&'static mut &&'static u8> as As>::Out::new(); Foo::<{ A || B }>::Out::new(); }"),
        ("t17", "const LIM: usize = 1;\nfn f(a: usize, c: usize) -> bool { if LIM < a { return false; } c > ::core::mem::size_of::<u8>() } // § @core"),
        ("t19", "fn f(a: usize, c: usize) { g(LIM < a, c > ::core::mem::size_of::<u8>()); } // § @core"),
        ("t20", "fn f<const N: usize>() -> bool { if N < 16 { g(); } N > ::core::mem::size_of::<u8>() } // § @core\nfn h() { <Foo<{ 1 }> as As>::Out::new(); }"),
        ("t21", "macro_rules! k { ($a:ident, $c:ident) => {{ $a < 10 && $c > ::core::mem::size_of::<u8>() }} } // § @core\nfn h(a: usize, c: usize) { k!(a, c); }"),
        ("t22", "fn f<const N: usize>(a: usize, c: usize) { g(N < a, c > ::core::mem::size_of::<u8>()); } // § @core"),
        ("t18", "fn f() { #[allow(unused)] <Foo<u8> as As>::Out::new(); loop { break <Foo<u8> as As>::Out::new() } }"),
        ("n3", "#[display(\"{}\", open)] fn f() { let open: u8 = 1; } // § net"),
        ("b7", "fn f() { { use crate::own::T; g::<T>(); } }"),
    ];
    let mods: String = cases.iter().map(|(name, _)| format!("mod {name}; ")).collect();
    repo.push_str(&format!("=== src/own.rs\npub use crate::net::low as again; pub struct Call {{ a: u8 }} pub enum Deep {{ Inner }} pub use Deep::*; pub struct T; pub struct K {{ a: u8 }} macro_rules! mac {{ () => {{ 1 }} }} pub(crate) use mac;\n=== src/lib.rs\n{mods}mod net; mod own; pub use net::{{T, Error, open, LIMIT, COUNT, st, K, low, low as high, open as other, r#move}}; pub use net::Shape::*; pub use own::*; pub(crate) use net::mac;\n"));
    for (name, body) in cases {
        repo.push_str(&one(name, &body.replace("use crate::own::T; g::<T>(); } }", "use crate::own::T; g::<T>(); } } // § own")));
    }
    kiem("glob-kho", &repo);
}

/// Mỗi hàm một `use crate::*`, module lồng rất sâu, một tên khai lại hàng nghìn lần: không treo.
#[test]
fn ten_tran_doi_khang_khong_treo() {
    let root = std::env::temp_dir().join(format!("archctl-rustmap-tran-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"app\"\nedition = \"2021\"\n").unwrap();
    std::fs::write(root.join("src/lib.rs"), "mod a; mod net; pub use net::T;\n").unwrap();
    std::fs::write(root.join("src/net.rs"), "pub struct T;\n").unwrap();
    for (line, times) in [
        ("fn q() { use crate::*; T::x(); }\n", 5_000),
        ("mod a { use crate::*; fn f(x: T) {} }\n", 5_000),
        ("mod a {", 20_000),
        ("use a ", 30_000),
        ("fn a ", 30_000),
        (" x => ", 30_000),
        ("matches!(a, ", 15_000),
        ("struct S(pub A ", 50_000),
    ] {
        std::fs::write(root.join("src/a.rs"), line.repeat(times)).unwrap();
        let clock = testclock::Clock::start();
        Resolver::new(&root).dependencies(Lang::Rust, "src/a.rs", Vec::new());
        assert!(clock.elapsed().as_secs() < 20, "{line}: {:?}", clock.elapsed());
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Biến thể tới qua hai glob khác `cfg`, và hằng tới qua các glob trỏ vòng nhau.
#[test]
fn bien_the_va_hang_qua_nhieu_glob() {
    kiem(
        "nhieu-glob",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod common; mod a; mod b; mod c; mod x; mod y; mod z; mod w;
#[cfg(windows)] mod win;
#[cfg(unix)] mod unix;
#[cfg(windows)] pub use win::*;
#[cfg(unix)] pub use unix::*;
pub use a::low as h1;
pub use b::low as h2;
=== src/common.rs
pub enum E { Red, thin }
pub use E::*;
=== src/win.rs
pub use crate::common::*; // § common
=== src/unix.rs
pub use crate::common::*; // § common
=== src/a.rs
pub use crate::b::*; // § b
pub use crate::c::*; // § c
=== src/b.rs
pub use crate::a::*; // § a
=== src/c.rs
pub const low: u8 = 1;
=== src/x.rs
use crate::*;
#[cfg(unix)] fn f() { g(Red) } // § common
=== src/w.rs
use crate::*;
fn f() { g(thin) } // § common
fn h(thin: u8) { g(thin) }
=== src/z.rs
use crate::*;
#[cfg(windows)] fn f() { g(Red) } // § common
=== src/y.rs
use crate::*;
fn f(a: u8) {
    match a { h1 => {} _ => {} } // § a
    match a { h2 => {} _ => {} } // § b
}
"#,
    );
}

/// `pub use e::Red;` mà `e` lấy `Red` từ `E::*`; kiểu và giá trị cùng tên không che nhau.
#[test]
fn bien_the_dua_lai_dich_danh() {
    kiem(
        "dich-danh",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
=== src/lib.rs
mod e; mod k; mod p; mod q; mod v; mod x; mod y; mod z;
pub use e::Red;
pub use p::Rec;
pub use e::Tup as Hai;
pub use q::Ef;
pub use k::*;
=== src/e.rs
pub enum E { Red, Tup(u8), Rec { a: u8 } }
pub use E::*;
=== src/p.rs
pub use crate::e::*; // § e
=== src/k.rs
pub struct Red2(pub u8);
pub const Ef: u8 = 1;
pub enum K { Cd { r: u8 }, Gh }
pub use K::*;
=== src/q.rs
pub enum Q { Ef { r: u8 } }
pub use Q::*;
=== src/x.rs
use crate::*;
fn f() { g(Red) } // § e
fn h() { g(Hai(1)) } // § e
fn i() { g(Rec { a: 1 }) } // § e
=== src/y.rs
use crate::*;
struct Red2 { a: u8 }
fn f() { g(Red2(1)) } // § k
fn h() { g(Red2 { a: 1 }) }
=== src/z.rs
use crate::*;
const Cd: u8 = 1;
fn f() { g(Cd) }
fn h() { g(Cd { r: 1 }) } // § k
=== src/v.rs
use crate::*;
fn f() { g(Ef { r: 1 }) } // § q
fn h() { let v = Ef; } // § k
fn i() { enum L { Gh, W } use L::*; g(Gh) }
"#,
    );
}

/// Kiểu ở gói ngoài hay `struct S { … }` không che biến thể cùng tên, dù nhập đích danh.
#[test]
fn kieu_nhap_dich_danh_khong_che_bien_the() {
    kiem(
        "kieu-che",
        r#"=== Cargo.toml
[package]
name = "app"
edition = "2021"
[dependencies]
uuid = "1"
[features]
a = []
=== src/lib.rs
mod circle; mod e; mod u; mod value; mod w; mod x; mod y;
#[cfg(not(feature = "a"))] mod z;
pub use uuid::Uuid; // § @uuid
use std::time::Duration;
pub use value::*;
#[cfg(feature = "a")] pub use e::{Red, Blue};
#[cfg(not(feature = "a"))] pub(crate) use e::{Red, Blue};
=== src/e.rs
pub enum E { Red, Blue(u8) }
pub use E::*;
=== src/circle.rs
pub struct Circle { pub r: u8 }
=== src/value.rs
pub enum Value { Uuid(uuid::Uuid), Duration(u64), Circle(crate::circle::Circle) } // § @uuid circle
pub use Value::*;
=== src/u.rs
use crate::*;
fn f(u: uuid::Uuid) { let v = Uuid(u); } // § @uuid value
=== src/w.rs
use crate::*;
fn f() { let v = Duration(1); } // § value
=== src/x.rs
use crate::*;
use uuid::Uuid; // § @uuid
fn f(u: Uuid) { let v = Uuid(u); } // § value
=== src/y.rs
use crate::*;
use crate::circle::Circle; // § circle
fn f(c: Circle) { let v = Circle(c); } // § value
=== src/z.rs
use crate::*;
fn f() { g(Blue(1)) } // § e
"#,
    );
}
