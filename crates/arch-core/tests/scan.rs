//! Test cho bộ quét import của từng ngôn ngữ.
//!
//! Mỗi ngôn ngữ có hai nhóm: nhận đúng các dạng import, và **không** nhận
//! những chuỗi trông giống import nằm trong chú thích, chuỗi hay regex. Nhóm
//! thứ hai quan trọng hơn — báo động giả phá niềm tin vào công cụ nhanh hơn cả
//! bỏ sót.

use arch_core::scan::Lang;

// Đồng hồ thời gian CPU của luồng: máy bận không làm test tốc độ trượt.
#[path = "../src/testclock.rs"]
#[allow(dead_code)]
mod testclock;

fn specs(lang: Lang, src: &str) -> Vec<String> {
    lang.imports(src).into_iter().map(|i| i.spec).collect()
}

// ---------- TypeScript ----------

#[test]
fn ts_moi_dang_import_deu_duoc_thay() {
    let src = r#"
import def from 'a'
import { x, y } from 'b'
import 'c'
import type { T } from 'd'
import * as ns from 'e'
export { z } from 'f'
export type { U } from 'g'
export * from 'h'
const m = require('i')
const lazy = await import('j')
"#;
    assert_eq!(specs(Lang::TypeScript, src), ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
}

#[test]
fn ts_import_bac_qua_nhieu_dong() {
    let src = "import {\n  alpha,\n  beta,\n} from '../order/create'\n";
    assert_eq!(specs(Lang::TypeScript, src), ["../order/create"]);
}

#[test]
fn ts_chu_thich_chuoi_template_khong_duoc_tinh() {
    let src = r#"// import { a } from 'no1'
/* import { a } from 'no2' */
const s = "import { a } from 'no3'"
const t = `import { a } from 'no4'`
import { b } from 'yes'
"#;
    assert_eq!(specs(Lang::TypeScript, src), ["yes"]);
}

#[test]
fn ts_type_trong_ngoac_khong_lam_mat_import() {
    // `type` trong ngoặc là bổ ngữ của một tên (TS 4.5), không mở câu lệnh
    // mới. Vue core từng mất 363/1 728 import tĩnh vì coi nó là mốc dừng.
    let src = "\
import { type Foo, bar } from './a'
import { baz, type Qux } from './b'
export { type T } from './c'
import {
  type Ref,
  ref,
} from './d'
import type { X } from './e'
";
    assert_eq!(specs(Lang::TypeScript, src), ["./a", "./b", "./c", "./d", "./e"]);
}

/// Ngược lại, các từ khoá khác trong ngoặc vẫn là mốc dừng: `import()` và
/// `require()` trong `export default {...}` là lời gọi, không phải một phần của
/// câu export. Router và async component của Vue 2 viết đúng như vậy, thường
/// không có dấu chấm phẩy.
#[test]
fn ts_import_dong_trong_khoi_export_khong_bi_nuot() {
    let cases: [(&str, &[&str]); 5] = [
        (
            "export default {\n  components: { Foo: () => import('./Foo.vue') },\n  data() { return { x: require('./bar') } }\n}\n",
            &["./Foo.vue", "./bar"],
        ),
        (
            "export default new Router({ routes: [{ component: () => import('./views/Home.vue') }] })\n",
            &["./views/Home.vue"],
        ),
        ("export interface P { a: import('./types').A }\n", &["./types"]),
        ("export type T = { b: import('./t2').B }\n", &["./t2"]),
        ("export default { x: require('./bar'), type: 'y' }\n", &["./bar"]),
    ];
    for (src, want) in cases {
        assert_eq!(specs(Lang::TypeScript, src), want, "{src}");
    }
}

#[test]
fn ts_import_bang_require() {
    let src = "import fs = require('fs')\nexport import util = require('./util')\n";
    assert_eq!(specs(Lang::TypeScript, src), ["fs", "./util"]);
}

#[test]
fn ts_regex_va_phep_chia_khong_lam_lech_bo_quet() {
    let src = "const re = /from 'no'/g\nconst r = a / b / c\nimport { b } from 'yes'\n";
    assert_eq!(specs(Lang::TypeScript, src), ["yes"]);
}

// ---------- Python ----------

#[test]
fn py_moi_dang_import_deu_duoc_thay() {
    let src = "\
import os
import os.path
import numpy as np
import json, csv
from pkg.mod import thing
from . import sibling
from ..other.deep import thing
from .local import a, b
";
    assert_eq!(
        specs(Lang::Python, src),
        ["os", "os.path", "numpy", "json", "csv", "pkg.mod", ".", "..other.deep", ".local"]
    );
}

#[test]
fn py_import_nhieu_dong_trong_ngoac() {
    let src = "from pkg.mod import (\n    alpha,\n    beta,\n)\nimport sau\n";
    assert_eq!(specs(Lang::Python, src), ["pkg.mod", "sau"]);
}

#[test]
fn py_chu_thich_va_docstring_khong_duoc_tinh() {
    let src = "\
# import khong_phai
'''
import cung_khong
from day import kia
'''
s = \"import chuoi\"
import that_su
";
    assert_eq!(specs(Lang::Python, src), ["that_su"]);
}

/// Trong chuỗi ba nháy, `\"` vẫn là một ký tự đã thoát: chuỗi không đóng ở
/// `\"""`. Đóng sớm thì phần sau của chuỗi thành mã, sinh import giả, và ba
/// nháy cuối mở một chuỗi mới nuốt mất import thật (idlelib `pyparse.py`).
#[test]
fn py_chuoi_ba_nhay_co_ky_tu_thoat() {
    let src = "x = \"\"\"a\\\"\"\" vẫn ở trong\nimport khong_phai\n\"\"\"\nimport that\n";
    assert_eq!(specs(Lang::Python, src), ["that"]);
    assert_eq!(lines(Lang::Python, src), [4]);
}

/// f-string của Python 3.12 (PEP 701) và t-string của 3.14: biểu thức trong
/// `{}` được chứa chính loại nháy bọc ngoài, được xuống dòng, được có chú
/// thích. Đọc như chuỗi thường thì nháy bên trong đóng chuỗi sớm, và một
/// chuỗi ba nháy lạc nuốt phần sau của file (thư viện chuẩn `test_fstring.py`).
#[test]
fn py_f_string_long_nhay() {
    let cases = [
        "a = f\"{\"\"\"y\"\"\"}\"\n",
        "b = f'''{\n    \"\"\"lồng\n    ''' vẫn lồng\"\"\"\n}'''\n",
        "c = f\"{x[\"k\"]:'>10} {{không phải trường}} {f\"{z!r}\"}\" + '\"\"\"'\n",
        "d = rf\"\\d{n}\" + t\"{'''x'''}\" + T'{\"\"\"}\"\"\"}'\n",
        "e = f\"{w  # chú thích có nháy '''\n}\"\n",
    ];
    for head in cases {
        let src = format!("{head}import that\n");
        assert_eq!(specs(Lang::Python, &src), ["that"], "{head}");
        assert_eq!(lines(Lang::Python, &src), [head.lines().count() + 1], "{head}");
    }
    // Phần chữ của f-string vẫn là chuỗi: tên bảng trong SQL vẫn được thấy.
    let sql = "q = f\"SELECT * FROM payments WHERE id = {pid}\"\n";
    assert_eq!(Lang::Python.scan_all(sql, &Default::default(), &["payments"]).tables.len(), 1);
}

/// `yield from x` và `raise E from e` không phải import. Bản cũ coi chúng là
/// import (1 045 cái giả trên 9 repo của bộ đo), rồi bỏ qua "danh sách tên"
/// kéo sang dòng sau và nuốt import thật ngay sau đó: 15 cái, theo mẫu
/// `except ImportError: raise ... from e` rồi import tiếp (google-api-core
/// `rest_streaming_async.py:30`).
#[test]
fn py_yield_from_va_raise_from_khong_phai_import() {
    let src = "\
def g():
    yield from helpers
try:
    import fast
except ImportError as e:
    raise ImportError(\"cần fast\") from e
import after_raise
x = (yield
     from gen)
";
    assert_eq!(specs(Lang::Python, src), ["fast", "after_raise"]);
}

/// Nối dòng bằng `\` trong câu import. `from a \` xuống dòng `import b` từng
/// sinh thêm import giả `b`; `import a, \` xuống dòng `b` từng mất `b`.
#[test]
fn py_import_noi_dong_bang_gach_cheo() {
    let src = "from pkg.mod \\\n    import thing\nimport a, \\\n    b\nimport c\n";
    assert_eq!(specs(Lang::Python, src), ["pkg.mod", "a", "b", "c"]);
    assert_eq!(lines(Lang::Python, src), [1, 3, 3, 5]);
}

/// `from x import y; import z` là hai câu lệnh. Bỏ qua danh sách tên tới hết
/// dòng thì mất `z` (thư viện chuẩn `test_future_stmt/nested_scope.py`).
#[test]
fn py_hai_cau_import_tren_mot_dong() {
    let src = "from __future__ import nested_scopes; import site\nimport os; from x import (y,\n z); import w\n";
    assert_eq!(specs(Lang::Python, src), ["__future__", "site", "os", "x", "w"]);
}

#[test]
fn py_dong_sau_import_khong_bi_nuot() {
    let src = "import os\nduong_dan = os.path\n";
    assert_eq!(specs(Lang::Python, src), ["os"]);
}

// ---------- C và C++ ----------

#[test]
fn c_include_cuc_bo_va_he_thong() {
    let src = "\
#include <stdio.h>
#include \"parser.h\"
#include <sys/socket.h>
#include \"../net/packet.h\"
";
    let found = Lang::C.imports(src);
    let pairs: Vec<(&str, bool)> =
        found.iter().map(|i| (i.spec.as_str(), i.system)).collect();
    assert_eq!(
        pairs,
        [
            ("stdio.h", true),
            ("parser.h", false),
            ("sys/socket.h", true),
            ("../net/packet.h", false),
        ]
    );
}

#[test]
fn c_include_trong_ifdef_van_duoc_tinh() {
    // Có chủ ý: đoán nhánh nào được biên dịch cần biết toàn bộ cờ build.
    let src = "#ifdef LINUX\n#include <epoll.h>\n#else\n#include <kqueue.h>\n#endif\n";
    assert_eq!(specs(Lang::C, src), ["epoll.h", "kqueue.h"]);
}

#[test]
fn c_include_trong_chu_thich_va_chuoi_khong_duoc_tinh() {
    let src = "\
// #include \"no1.h\"
/* #include \"no2.h\" */
const char *s = \"#include \\\"no3.h\\\"\";
#include \"yes.h\"
";
    assert_eq!(specs(Lang::C, src), ["yes.h"]);
}

/// Chú thích khối mở trên dòng chỉ thị là chú thích tới tận `*/`. Bỏ qua cả
/// dòng chỉ thị làm mất dấu `/*`, và phần sau của chú thích bị đọc như mã:
/// `#include` đã bị chú thích hoá lại thành import, dấu nháy trong "it's" làm
/// lệch nhịp (redis `server.h`, libbpf, zstd).
#[test]
fn c_chu_thich_mo_tren_dong_chi_thi() {
    let src = "\
#include \"a.h\"
#define A 1 /* mã cũ:
#include \"old.h\"
   it's gone */
#include \"b.h\" /* đuôi
#include \"no.h\"
*/
#define S \"/*\"
#include \"c.h\"
";
    assert_eq!(specs(Lang::C, src), ["a.h", "b.h", "c.h"]);
    assert_eq!(lines(Lang::C, src), [1, 5, 9]);
}

/// Chỉ thị nối dòng bằng `\` kéo tới hết dòng nối cuối cùng. redis `tls.c`
/// có `#error "... Build against a \` cộng hai dòng chữ; phần chữ bị đọc như
/// mã thì sinh ký hiệu giả, và nháy kép lệch từng lộn ngược cả phần sau của
/// file — archctl thấy 0/31 lời gọi `serverLog`.
#[test]
fn c_chi_thi_noi_dong_bang_gach_cheo() {
    let src = "\
#error \"needs OpenSSL 1.0.2. Build against a \\
newer OpenSSL, never strcat\\
 into it.\"
#define MAX(a, b) \\
    ((a) > (b) ? (a) : (b))
#include \"b.h\"
void f(void) { strcpy(d, s); }
";
    assert_eq!(lines(Lang::C, src), [6]);
    let hits: Vec<String> =
        Lang::C.scan(src, &["strcat", "strcpy"]).symbols.into_iter().map(|h| h.symbol).collect();
    assert_eq!(hits, ["strcpy"]);
}

/// Dấu phân cách chữ số của C++14 và C23 không mở char literal. Với
/// `0xFFFF'FFFF; }` lexer từng nuốt cả dấu `}` đóng hàm, và mọi hàm định nghĩa
/// sau đó rơi vào "bên trong một khối", mất khỏi phần ghép FFI (abseil
/// `hash.h`, `numbers.cc`, `utf8.cc`).
#[test]
fn c_dau_phan_cach_chu_so() {
    let src = "\
int a(int x) { return x * 1'000'000; }
int b(int y) { return y & 0xFFFF'FFFF; }
int c(int z) { return z | 0b0111'1111 | 'q'; }
double d(void) { return 1.5e+3 + 0x1p-3; }
";
    let provides: Vec<String> =
        Lang::C.scan(src, &[]).foreign.provides.into_iter().map(|h| h.symbol).collect();
    assert_eq!(provides, ["a", "b", "c", "d"]);
}

/// Chuỗi thô của C++11 không có ký tự thoát, được chứa nháy kép lẫn xuống
/// dòng, và chỉ đóng ở `)delim"`. abseil `usage_test.cc` dùng `R"(...)"`,
/// matplotlib dùng `R"""(...)"""` cho docstring của pybind11.
#[test]
fn c_chuoi_tho_cpp() {
    let src = "\
const char* a = R\"(he said \"hi)\";
const char* b = R\"delim(
#include \"no.h\"
)\" vẫn ở trong
)delim\";
const char* c = u8R\"(x)\" LR\"(y)\";
const char* d = R\"\"\"(Docstring with \"quotes\" and don't
)\"\"\";
#include \"yes.h\"
";
    assert_eq!(specs(Lang::C, src), ["yes.h"]);
    assert_eq!(lines(Lang::C, src), [9]);
}

/// File lưu bằng UTF-8 có BOM (mặc định của nhiều trình soạn trên Windows).
/// BOM từng thành một token, nên `#` của dòng 1 không còn "ở đầu dòng":
/// `#include <a.h>` ở đó biến mất, và một chỉ thị khác ở đó bị đọc như mã.
#[test]
fn c_bom_khong_an_chi_thi_dong_dau() {
    let found = Lang::C.imports("\u{feff}#include <a.h>\n#include \"b.h\"\n");
    let pairs: Vec<(&str, bool)> = found.iter().map(|i| (i.spec.as_str(), i.system)).collect();
    assert_eq!(pairs, [("a.h", true), ("b.h", false)]);
}

#[test]
fn c_chi_thi_khac_khong_sinh_rac() {
    let src = "#define INCLUDE_ME 1\n#pragma once\n#include \"yes.h\"\n";
    assert_eq!(specs(Lang::C, src), ["yes.h"]);
}

// ---------- Rust ----------

#[test]
fn rust_moi_dang_use_deu_duoc_thay() {
    let src = "\
use crate::decode::Packet;
use super::helper;
use std::collections::HashMap;
pub use crate::report::Summary;
extern crate libc;
";
    assert_eq!(
        specs(Lang::Rust, src),
        [
            "crate::decode::Packet",
            "super::helper",
            "std::collections::HashMap",
            "crate::report::Summary",
            "libc",
        ]
    );
}

#[test]
fn rust_use_voi_ngoac_nhon_duoc_tach_ra() {
    let src = "use crate::decode::{Packet, Header};\n";
    assert_eq!(specs(Lang::Rust, src), ["crate::decode::Packet", "crate::decode::Header"]);
}

/// Tên sau `as` là tên mới, không phải một thành viên. Bản cũ coi nó là
/// thành viên: `use crate::{error as err}` sinh thêm `crate::err` — một module
/// không tồn tại, mà một khi `crate::X` biết trỏ về gốc crate thì nó thành một
/// cạnh giả tới `lib.rs`.
#[test]
fn rust_ten_sau_as_khong_phai_thanh_vien() {
    let src = "use crate::{error as err, Foo as _};\nuse crate::x::Y as Z;\n";
    assert_eq!(specs(Lang::Rust, src), ["crate::error", "crate::Foo", "crate::x::Y"]);
}

/// Ngoặc lồng giữ tiền tố của mình. Bản cũ cho `crate::a::C` thay vì
/// `crate::a::b::C`: một đường dẫn sai, phân giải ra một file sai.
#[test]
fn rust_ngoac_long_giu_tien_to() {
    let src = "use crate::a::{b::{C, D as Dd}, self};\n";
    assert_eq!(specs(Lang::Rust, src), ["crate::a::b::C", "crate::a::b::D", "crate::a"]);
}

#[test]
fn rust_ngoac_o_dau_va_hai_cham_dan_dau() {
    assert_eq!(specs(Lang::Rust, "use {crate::A, crate::b::C};\n"), ["crate::A", "crate::b::C"]);
    assert_eq!(specs(Lang::Rust, "use ::std::io;\n"), ["std::io"]);
}

/// Tên mà mỗi câu `use` đưa vào phạm vi. Bộ phân giải đọc chúng ở file gốc
/// crate để biết `crate::Error` thật ra là `crate::error::Error`.
#[test]
fn rust_ten_duoc_dua_vao_pham_vi() {
    let src = "\
use crate::Error;
pub use self::error::{Error as Failure, Code};
pub use libsqlite3_sys as ffi;
use crate::a::{b::{C, D as Dd}, self};
pub use crate::model::*;
use crate::x as _;
extern crate serde;
";
    let got = arch_core::scan::rust_bindings(src);
    assert_eq!(
        got,
        [
            ("Error".to_string(), "crate::Error".to_string()),
            ("Failure".into(), "self::error::Error".into()),
            ("Code".into(), "self::error::Code".into()),
            ("ffi".into(), "libsqlite3_sys".into()),
            ("C".into(), "crate::a::b::C".into()),
            ("Dd".into(), "crate::a::b::D".into()),
            ("a".into(), "crate::a".into()),
            ("serde".into(), "serde".into()),
        ]
    );
}

/// Trong `mod tests { ... }` viết lồng, `super` là module của chính file, không
/// phải module cha của nó. Không biết điều đó thì `#[cfg(test)] mod tests { use
/// super::*; }` — có ở gần như mọi file Rust — thành một cạnh tới module cha,
/// và ở module cấp một là một cạnh giả tới `lib.rs`.
#[test]
fn rust_mod_long_doi_super_va_self_ve_module_cua_file() {
    let cases = [
        ("mod tests { use super::*; }", vec!["self"]),
        ("mod tests { use super::super::X; }", vec!["super::X"]),
        ("mod a { mod b { use super::X; } }", vec!["self::a::X"]),
        ("mod tests { use self::helper::Y; }", vec!["self::tests::helper::Y"]),
        ("mod tests { use crate::x::Y; }", vec!["crate::x::Y"]),
        // Thân hàm không phải module.
        ("fn f() { use super::X; }", vec!["super::X"]),
        // `mod x;` khai một module file, không mở khối nào.
        ("mod decl;\nuse super::Q;", vec!["super::Q"]),
        // Khối đã đóng thì trở lại module của file.
        ("mod t { fn g() {} }\nuse super::Z;", vec!["super::Z"]),
    ];
    for (src, want) in cases {
        assert_eq!(specs(Lang::Rust, src), want, "{src}");
    }
}

/// Chỉ `use` ở tầng ngoài cùng của file mới đưa tên vào phạm vi của file — tức
/// vào `crate::` khi đó là file gốc crate.
#[test]
fn rust_ten_trong_ham_hay_mod_long_khong_vao_pham_vi_file() {
    let src = "mod inner { pub use crate::x::Y; }\nfn f() { use a::B; }\npub use c::D;\n";
    assert_eq!(arch_core::scan::rust_bindings(src), [("D".to_string(), "c::D".to_string())]);
}

/// Đường dẫn viết thẳng trong thân mã phụ thuộc y như `use`: trình biên dịch
/// không phân biệt hai cách. Bỏ qua chúng thì `deny A -> B` lách được bằng
/// cách viết `crate::b::g()` thay vì `use crate::b;`.
#[test]
fn rust_duong_dan_viet_thang_cung_la_phu_thuoc() {
    let cases: &[(&str, &[&str])] = &[
        ("fn f() { crate::b::g(); }", &["crate::b::g"]),
        ("fn f(x: crate::b::T) -> super::c::U { todo!() }", &["crate::b::T", "super::c::U"]),
        ("impl crate::b::Tr for X {}", &["crate::b::Tr"]),
        ("fn f() { <X as crate::b::Tr>::g(); crate::b::h::<u8>(); }", &["crate::b::Tr", "crate::b::h"]),
        ("fn f() { stripe::charge(1); ::reqwest::get(2); }", &["::stripe::charge", "::reqwest::get"]),
        ("#[tokio::main]\nfn main() {}", &["::tokio::main"]),
        ("fn f() { crate::b::m!(1); for x in crate::c::all() {} }", &["crate::b::m", "crate::c::all"]),
        // Trong `mod` viết lồng, `super` là module của chính file.
        ("mod t { fn f() { super::g(); super::super::h(); } }", &["self::g", "super::h"]),
        // Module con khai trong file này, không phải crate ngoài.
        ("mod a;\nfn f() { a::g(); }", &["self::a::g"]),
        // Nhiều lần cùng một đường dẫn là một phụ thuộc, ghi ở chỗ đầu tiên.
        ("fn f() { crate::b::g(); crate::b::g(); }", &["crate::b::g"]),
        ("use crate::b::g;\nfn f() { crate::b::g(); }", &["crate::b::g"]),
        ("use a::b;\nfn f() { ::a::b(); }", &["a::b"]),
        // Đi sâu hơn cái `use` đã nhập: ghi đường dẫn đầy đủ.
        ("use crate::net;\nfn f() { net::http::send(); }", &["crate::net", "crate::net::http::send"]),
        ("use crate as root;\nfn f() { root::b::x(); }", &["crate", "crate::b::x"]),
        ("fn f() { use super::net; net::db::x(); }", &["super::net", "super::net::db::x"]),
        // `::` dẫn đầu sau mũi tên, từ khoá, lifetime, `impl<T>`.
        ("fn f() -> ::a::T { return ::b::g(); }", &["::a::T", "::b::g"]),
        ("impl ::a::Tr for ::b::X {}", &["::a::Tr", "::b::X"]),
        ("impl<T: Into<u8>> ::a::Tr for X {}", &["::a::Tr"]),
        ("fn f(x: &'static ::a::T) { match x { _ => ::b::z() } }", &["::a::T", "::b::z"]),
        // Tên ở module khác không che được tên ở đây.
        ("fn f() { stripe::g(); }\nmod t { use crate::fake::stripe; }", &["::stripe::g", "crate::fake::stripe"]),
        ("fn f() { stripe::g(); }\nmod t { mod stripe {} }", &["::stripe::g"]),
        ("fn f() { stripe::g(); }\nfn h() { use crate::fake::stripe; }", &["::stripe::g", "crate::fake::stripe"]),
        ("mod log;\nmod t { fn g() { log::info(); } }", &["::log::info"]),
        ("macro_rules! m { () => { $crate::b::x() } }", &["crate::b::x"]),
        // Khoảng trắng, xuống dòng, chú thích giữa đường dẫn.
        ("fn f() { crate :: b\n  :: g(); crate::/* c */c::x(); }", &["crate::b::g", "crate::c::x"]),
        ("use crate :: b :: T;", &["crate::b::T"]),
        ("fn f(x: &'a ::a::T) -> u8 { return ::b::g() as ::c::U }", &["::a::T", "::b::g", "::c::U"]),
        // `*` trong ngoặc nhọn cũng là một lá.
        ("use crate::b::{*};", &["crate::b"]),
        // `use` qua tên mà `use` khác, hay `mod`, đã đưa vào phạm vi.
        ("use crate::net;\nuse net::http;", &["crate::net", "net::http", "crate::net::http"]),
        ("mod io;\nuse io::X;", &["io::X", "self::io::X"]),
        // Glob của module viết lồng trong chính file này.
        ("use crate::net;\nmod t { use super::*; fn f() { net::http::g(); } }", &["crate::net", "self", "crate::net::http::g"]),
        ("use crate::r#as::X;\nfn f() { crate::r#type::x(); }", &["crate::as::X", "crate::type::x"]),
    ];
    for (src, want) in cases {
        assert_eq!(specs(Lang::Rust, src), *want, "{src}");
    }
    assert_eq!(Lang::Rust.imports("\n\nfn f() { crate::b::g(); }")[0].line, 3);
}

/// Có `::` nhưng không phải phụ thuộc mới, hoặc `use` đã nói rồi.
#[test]
fn rust_duong_dan_khong_phai_phu_thuoc_thi_khong_tinh() {
    let cases: &[(&str, &[&str])] = &[
        ("fn f() { Vec::new(); Self::g(); u32::max_value(); str::from_utf8(b); }", &[]),
        ("use crate::b::T;\nfn f() { T::g(); }", &["crate::b::T"]),
        // Phạm vi nhìn thấy, không phải lời gọi.
        ("pub(in crate::b) fn f() {}", &[]),
        ("#[rustfmt::skip]\n#[allow(clippy::all)]\nfn f() {}", &[]),
        ("enum kind { A }\nfn f() { kind::A; }", &[]),
        ("fn f() { <Vec<u8>>::x::y(); }", &[]),
        ("// crate::b::g()\nfn f() { let s = \"crate::b::g()\"; }", &[]),
    ];
    for (src, want) in cases {
        assert_eq!(specs(Lang::Rust, src), *want, "{src}");
    }
}

/// `mod` lồng hàng chục nghìn tầng, đường dẫn hàng chục nghìn đoạn: hook chạy
/// sau mỗi lần sửa, không được treo.
#[test]
fn rust_duong_dan_doi_khang_khong_treo() {
    let n = 40_000;
    let paths: String = (0..n / 2).map(|i| format!("self::x{i}::y;")).collect();
    let nested = format!("{}{paths}{}", "mod a{".repeat(n), "}".repeat(n));
    let blocks = format!("fn f() {}{}{}", "{".repeat(n), "zz::y;".repeat(n), "}".repeat(n));
    let long = format!("fn f() {{ crate{}; super{}; }}", "::a".repeat(n), "::super".repeat(n));
    let start = testclock::Clock::start();
    for src in [nested, blocks, long] {
        let longest = Lang::Rust.imports(&src).iter().map(|i| i.spec.split("::").count()).max();
        assert!(longest.is_some_and(|m| m <= 200), "{longest:?}");
    }
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn rust_lifetime_khong_bi_nham_la_chuoi() {
    // `'a` không đóng. Nếu lexer coi nó là chuỗi thì sẽ nuốt hết phần sau và
    // bỏ sót dòng `use` phía dưới.
    let src = "fn f<'a>(x: &'a str) -> &'a str { x }\nuse crate::sau::Thing;\n";
    assert_eq!(specs(Lang::Rust, src), ["crate::sau::Thing"]);
}

#[test]
fn rust_char_literal_van_duoc_hieu_dung() {
    let src = "const C: char = '\\n';\nconst D: char = 'x';\nuse crate::sau::Thing;\n";
    assert_eq!(specs(Lang::Rust, src), ["crate::sau::Thing"]);
}

#[test]
fn rust_raw_string_va_chu_thich_long_nhau() {
    let src = "\
let s = r#\"use crate::khong::Co;\"#;
/* một /* chú thích lồng */ use crate::cung_khong::Co; */
use crate::that_su::Thing;
";
    assert_eq!(specs(Lang::Rust, src), ["crate::that_su::Thing"]);
}

/// `br"..."` và `cr"..."` là chuỗi thô như `r"..."`, không có ký tự thoát.
/// Đọc như chuỗi thường thì `br"\"` không đóng, và vì chuỗi Rust được bắc qua
/// dòng, nó nuốt mọi `use` phía sau.
#[test]
fn rust_chuoi_tho_byte_va_c() {
    let cases = [
        "const A: &[u8] = br\"\\\";\n",
        "const B: &[u8] = br#\"he said \"hi\"#;\n",
        "const C: &CStr = cr\"\\\";\n",
        "const D: &CStr = cr#\"\"\"#;\n",
        "const E: &[u8] = br#\"use crate::no::X;\"#;\n",
    ];
    for head in cases {
        let src = format!("{head}use crate::sau::Thing;\n");
        assert_eq!(specs(Lang::Rust, &src), ["crate::sau::Thing"], "{head}");
        assert_eq!(lines(Lang::Rust, &src), [2], "{head}");
    }
}

// ---------- Go ----------

#[test]
fn go_import_don_va_khoi() {
    let src = "\
package main

import \"fmt\"

import (
    \"os\"
    alias \"net/http\"

    \"github.com/acme/app/internal/auth\"
)
";
    assert_eq!(
        specs(Lang::Go, src),
        ["fmt", "os", "net/http", "github.com/acme/app/internal/auth"]
    );
}

/// Tên đặt lại ngay sau `import`, không có ngoặc: `go/parser` tìm ra etcd 4
/// file (`import bolt "go.etcd.io/bbolt"` ở
/// `server/storage/backend/config_default.go:19`) và hugo 1 file mà archctl
/// từng bỏ sót.
#[test]
fn go_import_don_co_ten_dat_lai() {
    let src = "\
package main

import bolt \"go.etcd.io/bbolt\"
import . \"strings\"
import _ \"embed\"
";
    assert_eq!(specs(Lang::Go, src), ["go.etcd.io/bbolt", "strings", "embed"]);
    assert_eq!(lines(Lang::Go, src), [3, 4, 5]);
}

/// Chuỗi thô của Go không có ký tự thoát và không có nội suy: `` `C:\` `` và
/// `` `${HOME` `` đóng ở dấu backtick kế tiếp. Đọc như template JS thì `\` nuốt
/// dấu đóng và `${` nuốt cả phần sau — hugo 15 file, etcd 5, có
/// `common/paths/url.go:129` — và lời gọi cgo phía sau biến mất.
#[test]
fn go_chuoi_tho_khong_co_ky_tu_thoat() {
    let src = "package main\n\nimport \"C\"\n\nvar p = `C:\\`\nvar q = `${HOME`\nvar r = `a\\\nb`\n\nfunc main() { C.native_call() }\n";
    let calls: Vec<(String, usize)> =
        Lang::Go.scan(src, &[]).foreign.calls.into_iter().map(|h| (h.symbol, h.line)).collect();
    assert_eq!(calls, [("native_call".to_string(), 10)]);
    // Ở ngôn ngữ không có backtick, nó chỉ là một ký hiệu lạc.
    assert_eq!(specs(Lang::Python, "x = 1 ` 2\nimport z\n"), ["z"]);
}

#[test]
fn go_chu_thich_va_chuoi_khong_duoc_tinh() {
    let src = "// import \"no1\"\nconst s = \"import no2\"\nimport \"yes\"\n";
    assert_eq!(specs(Lang::Go, src), ["yes"]);
}

// ---------- Chung ----------

#[test]
fn phan_mo_rong_quyet_dinh_ngon_ngu() {
    assert_eq!(Lang::for_path("a/b.ts"), Some(Lang::TypeScript));
    assert_eq!(Lang::for_path("a/b.py"), Some(Lang::Python));
    assert_eq!(Lang::for_path("a/b.hpp"), Some(Lang::C));
    assert_eq!(Lang::for_path("a/b.rs"), Some(Lang::Rust));
    assert_eq!(Lang::for_path("a/b.go"), Some(Lang::Go));
    assert_eq!(Lang::for_path("a/b.md"), None);
    assert_eq!(Lang::for_path("Makefile"), None);
}

/// CUDA là C++ (vllm có 167 file `.cu`, `.cuh`), Cython là Python cộng thêm
/// `cimport` (scikit-learn có 77 file), `.vue` là TypeScript trong `<script>`.
/// Trước đây chúng không được quét, và bộ đo cũng không thấy vì nó chỉ đếm
/// những đuôi đã hỗ trợ.
#[test]
fn duoi_cua_cuda_cython_vue() {
    assert_eq!(Lang::for_path("csrc/attention.cu"), Some(Lang::C));
    assert_eq!(Lang::for_path("csrc/attention.cuh"), Some(Lang::C));
    assert_eq!(Lang::for_path("pkg/_fast.pyx"), Some(Lang::Python));
    assert_eq!(Lang::for_path("pkg/_fast.pxd"), Some(Lang::Python));
    assert_eq!(Lang::for_path("pkg/_fast.pxi"), Some(Lang::Python));
    assert_eq!(Lang::for_path("src/App.vue"), Some(Lang::TypeScript));
    // `.inc` thì không: abseil dùng cho C++, nhưng curl dùng cho Makefile và
    // scikit-learn cho reStructuredText.
    assert_eq!(Lang::for_path("docs/Makefile.inc"), None);
}

/// Component một file của Vue: mã nằm trong `<script>`. `<template>` và
/// `<style>` là HTML và CSS — có chữ như "Don't import './no'", và không có
/// import nào. Số dòng vẫn tính theo file gốc.
#[test]
fn vue_chi_doc_phan_script() {
    let src = "\
<template>
  <p>Don't import './no'</p>
</template>
<script setup lang=\"ts\">
import { type Ref, ref } from 'vue'
import Child from './Child.vue'
</script>
<style>
.a { content: \"import x from 'no2'\" }
</style>
";
    let (lang, got) = arch_core::scan::imports_for("src/App.vue", src).unwrap();
    assert_eq!(lang, Lang::TypeScript);
    let got: Vec<(String, usize)> = got.into_iter().map(|i| (i.spec, i.line)).collect();
    assert_eq!(got, [("vue".to_string(), 5), ("./Child.vue".to_string(), 6)]);
}

/// Cython: `cimport` và `from x cimport y` là import, và `cdef extern from
/// "math.h"` thì không (đó là header C, không phải module Python).
#[test]
fn cython_cimport() {
    let src = "\
from cython cimport floating
from sklearn.utils._typedefs cimport uint8_t, intp_t
cimport numpy as cnp
import numpy as np
from ..utils cimport _typedefs
cdef extern from \"math.h\":
    double sqrt(double x)
";
    assert_eq!(
        specs(Lang::Python, src),
        ["cython", "sklearn.utils._typedefs", "numpy", "numpy", "..utils"]
    );
}

fn lines(lang: Lang, src: &str) -> Vec<usize> {
    lang.imports(src).iter().map(|i| i.line).collect()
}

/// `\` cuối dòng trong chuỗi nối chuỗi sang dòng sau. Bỏ qua `\n` đó mà không
/// đếm thì mọi token phía sau lệch một dòng: vllm `deepseek_v2.py:488` lệch 1,
/// matplotlib `tests/test_axes.py` lệch 3.
#[test]
fn chuoi_noi_dong_khong_lam_lech_so_dong() {
    assert_eq!(lines(Lang::Python, "s = 'a\\\nb'\nimport x\n"), [3]);
    assert_eq!(lines(Lang::C, "const char *s = \"a\\\nb\";\n#include \"x.h\"\n"), [3]);
    assert_eq!(lines(Lang::TypeScript, "const s = `a\\\nb`\nimport x from './x'\n"), [3]);
}

/// Chuỗi thường và char literal không bắc qua dòng, trừ khi nối bằng `\`.
/// Một dấu nháy lạc từng nuốt phần còn lại của file: `excalidraw-app/App.tsx`
/// mất 386 dòng sau `<h1>I'm not a pretzel!</h1>`. Giờ thiệt hại dừng ở cuối
/// dòng chứa nó.
#[test]
fn dau_nhay_lac_chi_hong_mot_dong() {
    let tsx = "import a from 'a'\nconst v = <h1>I'm here</h1>\nconst b = require('./b')\n";
    assert_eq!(specs(Lang::TypeScript, tsx), ["a", "./b"]);
    let c = "#include \"a.h\"\n#if 0\nDon't compile this\n#endif\n#include \"b.h\"\n";
    assert_eq!(specs(Lang::C, c), ["a.h", "b.h"]);
    // Rust thì khác: chuỗi thường được phép trải nhiều dòng.
    let rs = "const S: &str = \"dòng một\ndòng hai\";\nuse crate::sau::X;\n";
    assert_eq!(specs(Lang::Rust, rs), ["crate::sau::X"]);
    // Nối dòng bằng `\` vẫn nối, kể cả khi file xuống dòng kiểu Windows.
    assert_eq!(lines(Lang::C, "const char *s = \"a\\\r\nb\";\r\n#include \"x.h\"\r\n"), [3]);
}

#[test]
fn so_dong_dung_voi_vi_tri_that() {
    assert_eq!(Lang::TypeScript.imports("\n\n\nimport { a } from 'x'\n")[0].line, 4);
    assert_eq!(Lang::Python.imports("\n\nimport os\n")[0].line, 3);
    assert_eq!(Lang::C.imports("\n\n\n\n#include \"x.h\"\n")[0].line, 5);
    assert_eq!(Lang::Rust.imports("\n\nuse crate::x;\n")[0].line, 3);
}

// ---------- Java ----------

fn words(src: &str) -> Vec<(usize, String)> {
    use arch_core::scan::lexer::Tok;
    Lang::Java.tokens(src).into_iter().filter_map(|t| match t.tok {
        Tok::Word(w) => Some((t.line, w)),
        _ => None,
    }).collect()
}

/// Text block, chuỗi, char literal, chú thích không nuốt mã sau chúng; tên
/// đầy đủ gộp thành một từ; import trong chuỗi, chú thích không tính (TM-68).
#[test]
fn java_chuoi_text_block_va_chu_thich() {
    let src = "import hipstershop.AdServiceGrpc;\nclass A {\n  String t = \"\"\"\n    \"quoted\" // not a comment /* nor this\n    \\\"\"\" still inside\n    \"\"\";\n  char q = '\"'; char e = '\\''; String s = \"a\\\"b // x\";\n  /* block \"\"\" */ int after1;\n  // line \"\"\" \n  hipstershop.AdServiceGrpc.AdServiceImplBase base;\n}\n";
    let w = words(src);
    let names: Vec<&str> = w.iter().map(|(_, s)| s.as_str()).collect();
    assert!(names.contains(&"after1"), "{names:?}");
    assert!(w.contains(&(10, "hipstershop.AdServiceGrpc.AdServiceImplBase".to_string())), "{w:?}");
    assert!(!names.iter().any(|n| *n == "quoted" || *n == "still" || *n == "block" || *n == "line"), "{names:?}");
    let specs: Vec<String> = Lang::Java.imports(src).into_iter().map(|i| i.spec).collect();
    assert_eq!(specs, ["hipstershop.AdServiceGrpc"]);
    assert_eq!(Lang::for_path("src/main/java/A.java"), Some(Lang::Java));
}

/// Text block, chú thích không đóng: dừng ở cuối file, tuyến tính (TM-69).
#[test]
fn java_khoi_khong_dong_khong_treo() {
    let t = testclock::Clock::start();
    let big = format!("class A {{ String s = \"\"\"\n{}", "x \" y\n".repeat(200_000));
    assert_eq!(words(&big).len(), 4, "class A String s, rồi hết file");
    let big = format!("class A {{ /* {}", "x \"\"\" y\n".repeat(200_000));
    assert_eq!(words(&big).len(), 2);
    assert!(t.elapsed().as_secs() < 5);
}

/// `use` lồng `{` rất sâu không làm tràn stack, kể cả trên luồng stack nhỏ
/// như luồng của `serve` (claude-security F4).
#[test]
fn rust_use_long_sau_khong_tran_stack() {
    // Lồng đủ đóng, để `use` sau nó vẫn được đọc; không đóng thì phần sau là
    // thân của cây đó, như rustc thấy.
    let src = format!("use {}{};\nuse crate::a::{{b, c::{{d}}}};\nuse {};\n", "{".repeat(200_000), "}".repeat(200_000), "{".repeat(200_000));
    let imports = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || Lang::Rust.imports(&src).into_iter().map(|i| i.spec).collect::<Vec<_>>())
        .unwrap()
        .join()
        .expect("không tràn stack");
    assert!(imports.iter().any(|s| s == "crate::a::c::d"), "{imports:?}");
}

// ---------- hết dòng ----------

/// Python, JS, Java và GCC coi CR đứng riêng là hết dòng, nên mã sau
/// `chú thích\r` vẫn chạy. Lexer chỉ biết LF thì giấu được import cấm
/// (claude-security F9).
#[test]
fn cr_dung_rieng_ket_thuc_chu_thich() {
    assert_eq!(specs(Lang::Python, "# warm cache\rimport payments.ledger\n"), ["payments.ledger"]);
    assert_eq!(specs(Lang::TypeScript, "// x\rimport l from '../payments/ledger'\n"), ["../payments/ledger"]);
    assert_eq!(specs(Lang::Java, "// x\rimport com.acme.payments.Ledger;\n"), ["com.acme.payments.Ledger"]);
    // CRLF vẫn là một lần xuống dòng.
    let crlf = Lang::Python.imports("import a\r\n\r\nimport b\r\n");
    assert_eq!(crlf.iter().map(|i| i.line).collect::<Vec<_>>(), [1, 3]);
}

#[test]
fn ts_ls_ps_ket_thuc_chu_thich() {
    assert_eq!(specs(Lang::TypeScript, "// x\u{2028}import a from './a'\n"), ["./a"]);
    assert_eq!(specs(Lang::TypeScript, "// x\u{2029}import b from './b'\n"), ["./b"]);
    // Trong chuỗi thì LS hợp lệ (ES2019): không được đóng chuỗi sớm rồi nuốt
    // import phía sau (review opus).
    assert_eq!(
        specs(Lang::TypeScript, "const s = \"x\u{2028}\"; import a from '../payments/ledger'\n"),
        ["../payments/ledger"]
    );
}

/// Go và Rust không coi CR là hết dòng: `// x\rimport` vẫn là chú thích, còn
/// rune `'\r'` thô của Go là một ký tự hợp lệ.
#[test]
fn go_rust_cr_khong_phai_het_dong() {
    assert!(specs(Lang::Go, "package a\n// x\rimport \"payments\"\n").is_empty());
    assert!(specs(Lang::Rust, "// x\ruse payments::ledger;\n").is_empty());
}

/// Mã trong `${…}` của template có regex, template lồng, chú thích. Đọc sai
/// chỗ đóng thì mọi `import` phía sau bị nuốt vào chuỗi.
#[test]
fn ts_noi_suy_trong_template_khong_nuot_import() {
    for q in [
        r#"`${v.replace(/'/g, "x")}`"#,
        r#"`${v.replace(/[`{]/g, '')}`"#,
        "`${a ? `it's ${b} }` : c}`",
        "`${a /* it's } */ + 1}`",
        "`${a // it's }\n}`",
        "`${a / 2 + b / 3}`",
        "`${() => { return /}/ }}`",
        "`\\${'`${a}'`",
    ] {
        let src = format!("const q = {q}\nimport a from './z'\nconst r = '`'\n");
        let got = Lang::TypeScript.imports(&src);
        assert_eq!(got.iter().map(|i| (i.spec.as_str(), i.line)).collect::<Vec<_>>(), [("./z", 2 + q.matches('\n').count())], "{q}");
    }
}

/// `/` trong `${…}` là phép chia, thẻ JSX hay địa chỉ web: đọc thành regex hay
/// chú thích thì mất chỗ đóng, và mọi `import` phía sau mất theo.
#[test]
fn ts_dau_gach_cheo_trong_template_khong_phai_luc_nao_cung_la_regex() {
    for q in [
        "`${total! / 100}%`",
        "`${i++ / 2} a/b`",
        "`${i-- / 2} a/b`",
        "`${sizes.in / 2} a/b`",
        "`${x?.of / 2} a/b`",
        "`${r(<App x={1} />)}`",
        "`${r(<App></App>)}`",
        "`${<a>http://x.y</a>}`",
        "`${a = b\n / c}`",
        // Ngược lại: đúng là regex, và backtick trong đó không mở template.
        "`${ /* c */ /`/.test(a) }`",
        "`${!/`/.test(a) }`",
        "`${v.replace(/>/g, '`')}`",
        // Không phân biệt được `if (a) /…/` với `f(a) / …`: đọc lại kiểu đơn giản.
        "`${(()=>{ if (a) /`/.test(b) })()}`",
    ] {
        let src = format!("const q = {q}\nimport a from './z'\n");
        let got = Lang::TypeScript.imports(&src);
        assert_eq!(got.iter().map(|i| (i.spec.as_str(), i.line)).collect::<Vec<_>>(), [("./z", 2 + q.matches('\n').count())], "{q}");
    }
}

/// Dấu nháy trong chữ của JSX không mở chuỗi: `it's` từng nuốt chỗ đóng của
/// `${…}`, và mọi `import` phía sau mất theo.
#[test]
fn ts_dau_nhay_trong_chu_jsx_khong_mo_chuoi() {
    let mut wrong = Vec::new();
    for q in [
        "`${<p>it's</p>}`",
        "`${r(<p>it's</p>)} x`",
        "`${<p>'tis</p>}`",
        "`${<p>the '90s</p>}`",
        "`${<p>it's {n} o'clock</p>}`",
        "`${<p>5\" wide</p>}`",
        "`${a ? <p>it's</p> : `b ${<i>I'm</i>}`}`",
        // Ngoài template: phần còn lại của dòng là chữ, không phải mã.
        "<li>Don't edit src/* by hand</li>",
        "<li>Don't type ` here</li>",
        "<p>Don't call require('fs') here</p>",
        // Ngược lại: đúng là chuỗi, dù đứng sát một từ khoá.
        "`${(()=>{ switch (a) { case'}': return'`' } })()}`",
        "`${a in'}'}`",
        "`${typeof'}`'}`",
        "`${a > '}'}`",
        "`${a['}']}`",
        "if (a) /['\"`]/.test(b)",
        "`${'a\\\n}'}`",
    ] {
        let src = format!("const q = {q}\nimport a from './z'\n");
        let got = Lang::TypeScript.imports(&src);
        let got: Vec<_> = got.iter().map(|i| (i.spec.as_str(), i.line)).collect();
        if got != [("./z", 2 + q.matches('\n').count())] {
            wrong.push(format!("{q}: {got:?}"));
        }
        // File cụt ở đâu cũng không sập.
        for (end, _) in src.char_indices() {
            Lang::TypeScript.imports(&src[..end]);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for src in ["import\"./z\"", "import{a}from\"./z\"", "export*from\"./z\"", "import a,{b}from\"./z\"", "import'./z'", "import a from'./z'", "export * from'./z'", "const {a}=await import('./z')"] {
        assert_eq!(Lang::TypeScript.imports(src).len(), 1, "{src}");
    }
}

/// Chữ giữa hai thẻ JSX là chữ: nháy, backtick, `/*`, `//` trong đó không mở gì.
/// Và thứ trông như JSX mà không phải (tham số kiểu, ép kiểu, so sánh) vẫn là mã.
#[test]
fn ts_jsx_la_chu_giua_hai_the() {
    let mut wrong = Vec::new();
    for q in [
        "<p>it's {`a\n${b}`}</p>",
        "<p>I'm {a ? 'x' : `y\nz`}</p>",
        "<p>Don't use {x} or src/* here</p>",
        "<li>edit src/* by hand</li>",
        "<li>type ` here</li>",
        "<li>5\" and 'tis // http://x.y</li>",
        "<><b>it's</b> `</>",
        "<A.B c='it\\' d={{ e: `}` }} {...f}>`</A.B>",
        "<List<Item> a=\"x\ny\" render={() => <i>it's</i>}>`</List>",
        "<a b=<i/>>`</a>",
        "<p>{/* it's } ` */}`</p>",
        "<p>{a < b ? <i>`</i> : c > d}</p>",
        "<svg:a data-b2=\"'\">it's</svg:a >",
        "a && <p>it's `</p>",
        "`${<p>it's } ` {`x`}</p>}`",
        "`${<p>'tis</p>} ${'}'}`",
        "(() => { return <p>it's `</p> })()",
        "<p>`</p> / 2 + '/' + a",
        "(() => { if (x) /don'`t/.test(y) })()",
        "(() => { while (f(x)) /[`]/.test(y) })()",
        "(async () => { for await (const a of b) /[`]/.test(a) })()",
        "(() => { if(e)!/[`]/.test(x)&&f() })()",
        "(() => { while(e)!/[`]/.test(x) })()",
        "(function(){ var t;if(e)!/'/.test(x)&&f();return 1 })()",
        // Không phải regex.
        "f(e)! / b + `/`",
        "this.#with(b) / 2 + `/`",
        "this.#if(1) / 2 + `/`",
        "x.with(0, 1) / b + `a/b`",
        "x.if(0) / b + `a/b`",
        "i++ / 2 + `/`",
        "a! / b + `/`",
        "a.in / 2 + `/`",
        // Kiểu có `{ }` trong thẻ; khoảng trắng sau `<`; `<` sau một toán tử.
        "<Table<{ id: string, k: `a${b}` }> data={x}>it's ` t</Table>",
        "<a>< b>`</ b>< /a>",
        "< p>`</p>",
        "!<p>`</p>",
        "[...<p>`</p>]",
        "c > <p>`</p>",
        "'' + <p>`</p>",
        "(() => { if (a) return 1; else if (b) <p>`</p> })()",
        "f(x) / 2 + '`' + 1 / 3",
        // Không phải JSX.
        "<T>(x: T) => { return '`' }",
        "<T,>(x: T) => { return '`' }",
        "<T extends U>(x: { a: T }) => '`'",
        "<any>window['`']",
        "f(a <b, c> '`')",
        "a <b || c> d ? '`' : \"'\"",
        "<div>{'`'}",
        "(<p>a > '`'</p>)",
    ] {
        let src = format!("const q = {q}\nimport a from './z'\nconst r = 1\n");
        let scan = Lang::TypeScript.scan(&src, &[]);
        let got: Vec<_> = scan.imports.iter().map(|i| (i.spec.as_str(), i.line)).collect();
        if got != [("./z", 2 + q.matches('\n').count())] || scan.unread_from.is_some() {
            wrong.push(format!("{q}: {got:?} {:?}", scan.unread_from));
        }
        for (end, _) in src.char_indices() {
            Lang::TypeScript.imports(&src[..end]);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // Mã trong JSX vẫn được đọc; chữ thì không.
    let src = "const a = <p onClick={() => import('./b')}>Don't require('fs') {require('./c')} from './d'</p>";
    let got = Lang::TypeScript.imports(src);
    assert_eq!(got.iter().map(|i| i.spec.as_str()).collect::<Vec<_>>(), ["./b", "./c"]);
}

/// `.ts` không có JSX: `<T>x` là ép kiểu, dù phía sau có chữ giống thẻ đóng.
#[test]
fn ts_khong_co_jsx_trong_file_ts() {
    let src = "const q = <any>x;\nimport a from './a'\nconst s = '</any>';\n";
    let count = |path: &str, src: &str| arch_core::scan::imports_for(path, src).map(|(_, i)| i.len());
    for path in ["a.ts", "a.mts", "a.cts"] {
        assert_eq!(count(path, src), Some(1), "{path}");
    }
    let jsx = "const q = <li>type ` here</li>\nimport a from './a'\n";
    for (path, src, n) in [
        ("a.tsx", jsx.to_string(), 1),
        ("a.js", jsx.to_string(), 1),
        ("a.vue", format!("<script lang=\"ts\">\n{src}</script>\n"), 1),
        ("a.vue", format!("<script setup lang=\"tsx\">\n{jsx}</script>\n"), 1),
        ("a.vue", format!("<script lang='jsx'>{jsx}</script>\n"), 1),
        ("a.vue", format!("<script lang=tsx>{jsx}</script>\n"), 1),
        ("a.vue", format!("<script\n  setup\n  lang=\"tsx\"\n>\n{jsx}</script>\n"), 1),
        ("a.vue", format!("<script\n  data-lang=\"tsx\"\n  lang=\"ts\"\n>\n{src}</script>\n"), 1),
    ] {
        assert_eq!(count(path, &src), Some(n), "{path} {src}");
    }
}

/// Không tìm thấy chỗ đóng thì nói ra, không im lặng bỏ phần sau của file.
#[test]
fn ts_khong_co_cho_dong_thi_noi_ra() {
    for (src, line) in [
        ("import a from './a'\nconst b = `x\nimport c from './c'\n", Some(2)),
        ("import a from './a'\n/* x\nimport c from './c'\n", Some(2)),
        ("import a from './a'\n\nconst b = `${`x\n", Some(3)),
        ("const a = `x`\n/* y */\n", None),
        ("const a = <T>(b: T) => `x`", None),
    ] {
        assert_eq!(Lang::TypeScript.scan(src, &[]).unread_from, line, "{src}");
    }
}

/// Mỗi tên tra qua mọi glob, mỗi `/` dò tới hết dòng: hai chỗ dễ thành bậc hai.
#[test]
fn doi_khang_nhieu_glob_va_gach_cheo() {
    let n = 20_000;
    let t = testclock::Clock::start();
    let many: String = (0..n).map(|i| format!("use g{i}::*;\nfn f{i}() {{ d{i}::x(); }}\n")).collect();
    Lang::Rust.imports(&many);
    let mods: String = (0..n).map(|i| format!("mod m{i} {{}} use self::m{i}::*;\n")).collect();
    Lang::Rust.imports(&format!("{mods}{}", "fn f() { z::x(); }\n".repeat(n)));
    Lang::TypeScript.imports(&format!("`${{{}", "=/[".repeat(n * 5)));
    Lang::TypeScript.imports(&"`${ `".repeat(n * 5));
    assert!(t.elapsed().as_secs() < 8, "{:?}", t.elapsed());
}

/// Dấu nháy không đóng và macro lồng: mỗi chỗ dò tới hết dòng hay hết ngoặc.
#[test]
fn doi_khang_nhay_lac_va_macro_long() {
    let n = 40_000;
    let t = testclock::Clock::start();
    Lang::TypeScript.imports(&format!("`${{{}", "\\'".repeat(n)));
    Lang::TypeScript.imports(&format!("`${{{}", "\\'\\\"".repeat(n)));
    Lang::TypeScript.imports(&"\\'".repeat(n));
    Lang::TypeScript.imports(&"a'\\\"".repeat(n));
    for hostile in ["=<a>", "=<a>{", "<a>", "`${<a>", "=<a b='", "=<a>{`${", "=<a></b>", "if(/", "=<a>{<b>x}"] {
        Lang::TypeScript.imports(&hostile.repeat(n));
    }
    Lang::Rust.imports(&"a!{b ".repeat(n));
    Lang::Rust.imports(&"a!(b ".repeat(n));
    assert!(t.elapsed().as_secs() < 8, "{:?}", t.elapsed());
}

#[test]
fn rust_ham_trung_ten_khong_che_module() {
    for src in [
        "mod b; use b::b; fn z() { b(); b::http::f(); }",
        "use b::b; mod b; fn z() { b(); b::http::f(); }",
    ] {
        let got = Lang::Rust.imports(src);
        assert!(got.iter().any(|i| i.spec == "self::b::http::f"), "{src}: {got:?}");
    }
    for src in ["use crate::b::{self, b}; fn z() { b::http::f(); }", "use crate::b::{b, self}; fn z() { b::http::f(); }"] {
        let got = Lang::Rust.imports(src);
        assert!(got.iter().any(|i| i.spec == "crate::b::http::f"), "{src}: {got:?}");
    }
    // So sánh với một đường dẫn, không phải nối tiếp một kiểu.
    assert!(Lang::Rust.imports("fn z() { if x > ::b::C {} }").iter().any(|i| i.spec == "::b::C"));
    assert!(Lang::Rust.imports("fn z() { <Vec<[u8; 3]>>::b::c(); }").is_empty());
}

/// File cụt ở mọi chỗ trong `${…}` thì không sập.
#[test]
fn ts_file_cut_trong_template_khong_sap() {
    let src = "import './z'\nconst s = `${/a\\[b]\\/c/.test(`x${'\\n'}`) /* c */ // d\n / 2}\\``";
    for end in 13..=src.len() {
        assert_eq!(Lang::TypeScript.imports(&src[..end]).len(), 1, "{}", &src[..end]);
    }
}

/// `#ident::x` trong `quote!` là biến của macro, không phải crate.
#[test]
fn rust_bien_cua_quote_khong_phai_crate() {
    assert!(Lang::Rust.imports("fn f() { quote! { #krate::x() } }").is_empty());
}
