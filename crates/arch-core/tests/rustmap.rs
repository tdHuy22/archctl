//! Tên trong mã Rust trỏ tới file nào, tính theo từng crate, từng cấu hình `cfg` và sau
//! khi khai triển macro.

use arch_core::resolve::{Resolved, Resolver};
use arch_core::scan::Lang;
use std::collections::BTreeSet;

/// `repo` là các file nối nhau, mỗi file mở bằng `=== đường dẫn`. Dòng có `§` ở chú thích
/// cuối phải ra đúng các đích đó: file (bỏ `src/` và `.rs`), `@gói`, `?tên không chắc`,
/// `-` là không có gì. Dòng khác mà ra tên không chắc thì cũng là trượt.
fn kiem(tag: &str, repo: &str) {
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
            if want.map_or_else(|| got.iter().any(|g| g.starts_with('?')), |want: BTreeSet<String>| want != *got) {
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
