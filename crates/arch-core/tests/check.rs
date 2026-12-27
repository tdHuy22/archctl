//! Test đầu-tới-cuối trên dự án mẫu trong `examples/shop`.
//!
//! Dự án mẫu cố ý chứa hai vi phạm, hai import không phân giải được, một file
//! ngoài sơ đồ, và vài chuỗi trông giống import trong chú thích. Nhờ vậy một
//! lần chạy kiểm được cả đường đúng lẫn đường sai.

use arch_core::check::{Reason, Via, check};
use std::path::{Path, PathBuf};

fn shop() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shop")
}

fn report() -> arch_core::check::Report {
    let root = shop();
    let src = std::fs::read_to_string(root.join(arch_core::ARCH_FILE)).unwrap();
    let (doc, diags) = arch_core::load(&src);
    assert!(!arch_core::diag::has_errors(&diags), "file luật mẫu phải sạch: {diags:#?}");
    check(&root, &doc, &[])
}

#[test]
fn tim_dung_hai_vi_pham() {
    let r = report();
    let found: Vec<(&str, &str)> = r
        .violations
        .iter()
        .filter(|v| v.via == Via::Import)
        .map(|v| (v.from.as_str(), v.to.as_str()))
        .collect();
    assert_eq!(found, [("Stock", "Payment"), ("Web", "Stripe")], "nhận: {:#?}", r.violations);
}

#[test]
fn deny_duoc_neu_ten_va_goi_y_di_qua_dung_component() {
    let r = report();
    let v = r.violations.iter().find(|v| v.to == "Stripe").unwrap();
    assert_eq!(v.reason, Reason::Denied);
    assert_eq!(v.rule, "deny * -> Stripe except Payment");
    assert!(v.hint.contains("gọi Payment"), "nhận: {}", v.hint);
}

#[test]
fn khong_co_allow_thi_goi_y_liet_ke_dich_hop_le() {
    let r = report();
    let v = r.violations.iter().find(|v| v.from == "Stock").unwrap();
    assert_eq!(v.reason, Reason::NoAllow);
    assert!(v.hint.contains("Notify"), "nhận: {}", v.hint);
}

/// `src/payment/charge.ts` có một import bị chú thích, một trong chuỗi và một
/// trong template literal, tất cả đều trỏ tới `../user/profile`. Payment đã vào
/// diện kiểm, nên nếu bộ quét tính bất kỳ dòng nào trong số đó thì test này đổ.
#[test]
fn import_trong_chu_thich_va_chuoi_khong_sinh_vi_pham() {
    let r = report();
    assert!(
        !r.violations.iter().any(|v| v.from == "Payment"),
        "bộ quét tính cả chú thích hoặc chuỗi: {:#?}",
        r.violations
    );
}

#[test]
fn import_khong_phan_giai_duoc_thi_bao_ra_chu_khong_im_lang() {
    let r = report();
    let specs: Vec<&str> = r.unresolved.iter().map(|u| u.spec.as_str()).collect();
    assert_eq!(specs, ["../shared/cart-types", "@/lib/format"]);
}

#[test]
fn component_chua_co_allow_thi_chua_vao_dien_kiem() {
    let r = report();
    assert_eq!(r.unchecked, ["Notify", "User"]);
    assert_eq!(r.checked, ["Web", "Order", "Payment", "Stock"]);
}

#[test]
fn file_ngoai_so_do_duoc_dem_chu_khong_bi_coi_la_loi() {
    let r = report();
    assert_eq!(r.files_unmapped, 1, "src/shared/money.ts không thuộc component nào");
    assert!(!r.violations.iter().any(|v| v.file.contains("shared")));
}

/// `store OrderDB owned_by Order` là một `deny` ngầm. Nó không chờ component
/// vào diện kiểm, và không cần viết `deny` tay.
#[test]
fn chi_chu_so_huu_duoc_cham_vao_kho_du_lieu() {
    let r = report();
    assert!(
        !r.violations.iter().any(|v| v.to == "OrderDB" || v.to == "PaymentDB"),
        "dự án mẫu shop không có truy vấn SQL nào: {:#?}",
        r.violations
    );
}

#[test]
fn khong_quet_vao_node_modules_hay_arch() {
    let r = report();
    assert_eq!(r.files_scanned, 7, "chỉ các file .ts trong src/");
}

#[test]
fn import_hop_le_khong_sinh_vi_pham() {
    let r = report();
    // Order -> Stock, Payment, Notify đều có allow; Web -> Order, User cũng vậy.
    assert!(!r.violations.iter().any(|v| v.from == "Order"), "nhận: {:#?}", r.violations);
    assert!(
        !r.violations.iter().any(|v| v.from == "Web" && v.to == "Order"),
        "nhận: {:#?}",
        r.violations
    );
}

// ---------- flow, contract, boundary, invariant ----------

/// Bước khai báo nhưng không có trong mã nghĩa là sơ đồ đã lạc hậu. Sơ đồ sai
/// còn tệ hơn không có sơ đồ.
#[test]
fn buoc_cua_flow_khong_co_trong_ma_thi_bi_bao() {
    let r = report();
    let names: Vec<&str> = r.missing.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["updateAnalytics"], "nhận: {:#?}", r.missing);
    assert!(r.missing[0].source.contains("flow PlaceOrder"));
}

/// Kiểm một tập file (hook, `check <file>`) chỉ thấy tên trong các file đó,
/// nên không kết luận được một bước "không có trong mã". `reserve.ts` không
/// chứa `confirmOrder`, `refund`, nhưng chúng có ở file khác.
#[test]
fn kiem_mot_file_khong_bao_buoc_o_file_khac_la_lac_hau() {
    let root = shop();
    let src = std::fs::read_to_string(root.join(arch_core::ARCH_FILE)).unwrap();
    let (doc, _) = arch_core::load(&src);
    let r = arch_core::check::check_files(&root, &doc, &["src/stock/reserve.ts".to_string()], true);
    assert!(r.missing.is_empty(), "nhận: {:#?}", r.missing);
    assert!(r.vacuous.is_empty(), "nhận: {:#?}", r.vacuous);
    // Phần xét được từng file một vẫn chạy: vi phạm import của chính file đó.
    assert!(r.violations.iter().any(|v| v.from == "Stock" && v.to == "Payment"), "nhận: {:#?}", r.violations);
}

#[test]
fn buoc_co_trong_ma_thi_khong_bi_bao() {
    let r = report();
    for step in ["validateCart", "reserveStock", "charge", "confirmOrder", "releaseStock", "refund", "sendEmail"] {
        assert!(!r.missing.iter().any(|m| m.name == step), "`{step}` có thật: {:#?}", r.missing);
    }
}

#[test]
fn nang_luc_va_loai_loi_cua_contract_phai_ton_tai() {
    let r = report();
    for name in ["charge", "Declined", "Timeout", "Unavailable"] {
        assert!(!r.missing.iter().any(|m| m.name == name), "`{name}`: {:#?}", r.missing);
    }
}

#[test]
fn trang_thai_cua_invariant_phai_ton_tai() {
    let r = report();
    for state in ["CREATED", "RESERVED", "PAID", "SHIPPED"] {
        assert!(!r.missing.iter().any(|m| m.name == state), "`{state}`: {:#?}", r.missing);
    }
}

/// `contain Timeout` nghĩa là lỗi hạ tầng không được lọt ra khỏi vùng. Web
/// nằm ngoài boundary Checkout nên dùng `Timeout` là rò rỉ.
#[test]
fn loi_lot_ra_ngoai_vung_bi_bat() {
    let r = report();
    let leak = r
        .violations
        .iter()
        .find(|v| v.reason == Reason::Leaked)
        .expect("phải bắt được rò rỉ");
    assert_eq!((leak.from.as_str(), leak.to.as_str()), ("Web", "Timeout"));
    assert_eq!(leak.file, "src/web/checkout-page.ts");
    assert_eq!(leak.count, 2, "gộp theo file, không in từng vị trí");
    assert!(leak.hint.contains("Order, Stock, Payment"), "nhận: {}", leak.hint);
}

/// `Unavailable` chỉ nằm trong Payment, tức là trong vùng — không phải rò rỉ.
#[test]
fn ten_nam_dung_trong_vung_thi_khong_bi_bao() {
    let r = report();
    assert!(
        !r.violations.iter().any(|v| v.to == "Unavailable"),
        "nhận: {:#?}",
        r.violations
    );
}

/// `deny A -> B` phải bắt cả lời gọi viết đường dẫn đầy đủ, trong cùng crate
/// lẫn sang crate anh em, và cả gói ngoài.
#[test]
fn rust_goi_thang_bang_duong_dan_day_du_van_bi_deny() {
    let root = std::env::temp_dir().join(format!("archctl-rust-inline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (file, body) in [
        ("app/Cargo.toml", "[package]\nname = \"app\"\n[dependencies]\nother-kit = { path = \"../kit\" }\n[target.'cfg(unix)'.dependencies.stripe]\nversion = \"1\"\n"),
        ("app/src/lib.rs", "mod a;\nmod b;\n"),
        ("app/src/a.rs", "pub fn f() {\n    crate::b::g();\n    other_kit::h();\n    stripe::charge();\n}\nmod t {\n    use super::super::*;\n    fn g() { b::g(); kit::z(); }\n}\n"),
        ("app/src/b.rs", "pub fn g() {}\n"),
        ("kit/Cargo.toml", "[package]\nname = \"other-kit\"\n"),
        ("kit/src/lib.rs", "pub fn h() {}\n"),
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let law = "component A at app/src/a.rs @human #accepted\n\
               component B at app/src/b.rs @human #accepted\n\
               component Kit at kit/src/** @human #accepted\n\
               external Stripe at stripe @human #accepted\n\
               deny A -> B, Kit, Stripe @human #accepted\n";
    let (doc, diags) = arch_core::load(law);
    assert!(!arch_core::diag::has_errors(&diags), "{diags:#?}");
    let r = check(&root, &doc, &[]);
    let _ = std::fs::remove_dir_all(&root);
    let mut found: Vec<(&str, usize)> = r.violations.iter().map(|v| (v.to.as_str(), v.line)).collect();
    found.sort();
    assert_eq!(found, [("B", 2), ("B", 8), ("Kit", 3), ("Stripe", 4)], "{:#?}", r.violations);
}

/// Hai phía của việc gọi thẳng: crate ngoài trùng tên một module ở gốc không
/// thành cạnh giả, còn `use` một module rồi gọi sâu hơn thì vẫn bị bắt. Gọi
/// đúng thứ `use` đã nhập không bị báo hai lần.
#[test]
fn rust_goi_thang_phan_giai_dung_dich() {
    let root = std::env::temp_dir().join(format!("archctl-rust-inline2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (file, body) in [
        ("app/Cargo.toml", "[package]\nname = \"app\"\n[dependencies]\nlog = \"1\"\nother-kit = { path = \"../kit\" }\n"),
        ("app/src/lib.rs", "mod a;\nmod log;\nmod net;\n"),
        ("app/src/a.rs", "use crate::net;\npub fn f() {\n    log::info!(1);\n    net::up();\n    net::http::send();\n    kitlib::h();\n}\n"),
        ("app/src/log.rs", ""),
        ("app/src/net/mod.rs", "pub mod http;\n"),
        ("app/src/net/http.rs", ""),
        ("kit/Cargo.toml", "[package]\nname = \"other-kit\" # tên gói\n[lib]\nname = \"kitlib\"\n"),
        ("kit/src/lib.rs", "pub fn h() {}\n"),
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let law = "component A at app/src/a.rs @human #accepted\n\
               component Log at app/src/log.rs @human #accepted\n\
               component Net at app/src/net/mod.rs @human #accepted\n\
               component Http at app/src/net/http.rs @human #accepted\n\
               component Kit at kit/src/** @human #accepted\n\
               external LogCrate at log @human #accepted\n\
               deny A -> Log, Net, Http, Kit, LogCrate @human #accepted\n";
    let (doc, diags) = arch_core::load(law);
    assert!(!arch_core::diag::has_errors(&diags), "{diags:#?}");
    let r = check(&root, &doc, &[]);
    let _ = std::fs::remove_dir_all(&root);
    let mut found: Vec<(&str, usize)> = r.violations.iter().map(|v| (v.to.as_str(), v.line)).collect();
    found.sort();
    assert_eq!(found, [("Http", 5), ("Kit", 6), ("LogCrate", 3), ("Net", 1)], "{:#?}", r.violations);
}

fn vi_pham(tag: &str, files: &[(&str, &str)], law: &str) -> Vec<(String, String, usize)> {
    let root = std::env::temp_dir().join(format!("archctl-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (file, body) in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let (doc, diags) = arch_core::load(law);
    assert!(!arch_core::diag::has_errors(&diags), "{diags:#?}");
    let r = check(&root, &doc, &[]);
    let _ = std::fs::remove_dir_all(&root);
    let mut found: Vec<_> = r.violations.iter().map(|v| (v.file.clone(), v.to.clone(), v.line)).collect();
    found.sort();
    found
}

/// Tên tới từ glob: tra trong module mà glob trỏ tới, theo cả glob của nó.
/// `use` riêng tư của module khác thì không đi qua glob được.
#[test]
fn rust_ten_toi_tu_glob_duoc_lan_ra() {
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nmd-5 = \"0.10\"\nlog = \"1\"\n"),
        ("src/lib.rs", "mod a;\nmod c;\nmod d;\nmod e;\nmod log;\nmod net;\nmod pre;\n"),
        ("src/a.rs", "use crate::*;\nfn f() {\n    net::http::x();\n    md5::compute();\n}\n"),
        ("src/c.rs", "use crate::pre::*;\nfn f() {\n    web::x();\n    log::info!();\n}\n"),
        ("src/d.rs", "use serde::*;\nfn f() { md5::compute(); }\n"),
        ("src/e.rs", "use crate::pre::Kind::*;\nfn f() { md5::compute(); }\n"),
        ("src/log.rs", ""),
        ("src/net/mod.rs", "pub mod http;\n"),
        ("src/net/http.rs", ""),
        ("src/pre.rs", "pub use crate::net::http as web;\nuse crate::log;\npub enum Kind { A }\n"),
    ];
    let law = "component All at src/a.rs, src/c.rs, src/d.rs, src/e.rs @human #accepted\n\
               component Http at src/net/http.rs @human #accepted\n\
               component Log at src/log.rs @human #accepted\n\
               external Md5 at md5 @human #accepted\n\
               external LogCrate at log @human #accepted\n\
               deny All -> Http, Log, Md5, LogCrate @human #accepted\n";
    let want = [
        ("src/a.rs", "Http", 3),
        // Tên thư viện khác tên gói: không khai trong `Cargo.toml`, nhưng cũng
        // không tới từ đâu khác được.
        ("src/a.rs", "Md5", 4),
        ("src/c.rs", "Http", 3),
        ("src/c.rs", "LogCrate", 4),
        // `use serde::*` không đọc được, nhưng gói có khai `md-5`.
        ("src/d.rs", "Md5", 2),
        ("src/e.rs", "Md5", 2),
    ];
    let want: Vec<_> = want.iter().map(|(f, t, l)| (f.to_string(), t.to_string(), *l)).collect();
    assert_eq!(vi_pham("rust-glob", &files, law), want);
}

/// Glob không đọc được thì `Cargo.toml` phân xử: có gói nào mang tên gần giống
/// thì là crate đó, không thì không kết luận.
#[test]
fn rust_glob_ngoai_doi_chieu_voi_cargo() {
    let law = "component A at src/a.rs @human #accepted\n\
               external X at md5 @human #accepted\n\
               external Y at crypto @human #accepted\n\
               deny A -> X, Y @human #accepted\n";
    let mut wrong = Vec::new();
    for (dep, n) in [("md-5", 1), ("md5", 1), ("rust-crypto", 1), ("crypto-rs", 1), ("serde", 0), ("md-55", 0), ("cryptography", 0)] {
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\n{dep} = \"1\"\n");
        let files = [
            ("Cargo.toml", cargo.as_str()),
            ("src/lib.rs", "mod a;\n"),
            ("src/a.rs", "use serde::*;\nfn f() { md5::compute(); crypto::x(); }\n"),
        ];
        let got = vi_pham("rust-glob-ngoai", &files, law).len();
        if got != n {
            wrong.push(format!("{dep}: {got}, cần {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `gen!{redis}` có thể sinh ra `mod redis`: không báo là crate `redis`, trừ
/// khi gói khai nó. `mod` trong thân hàm thì chỉ hàm đó thấy.
#[test]
fn rust_ten_module_do_macro_sinh_ra() {
    let law = "component A at src/a.rs, src/b.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> Redis @human #accepted\n";
    let dep = "[dependencies]\nredis = \"1\"\n";
    let mut wrong = Vec::new();
    for (m, dep, n) in [
        ("gen! { redis }", "", 0),
        ("gen!(kafka, pub redis);", "", 0),
        ("gen! { redis => \"x\" }", "", 0),
        ("macro_rules! g { () => { pub mod redis { pub fn x() {} } } }", "", 0),
        ("cfg_if! { if #[cfg(x)] { pub mod redis { pub fn x() {} } } }", "", 0),
        ("gen! { redis }", dep, 2),
        // Không phải chỗ đặt tên module.
        ("gen! { fn y() { let redis = 1; } }", "", 2),
        ("lazy! { static ref C: u8 = redis::open(); }", "", 3),
        ("fn y() { mod redis { pub fn x() {} } redis::x(); }", "", 2),
        ("fn y() { gen! { redis } }", "", 2),
        ("fn y(a: [u8; 3]) { cfg! { mod redis {} } }", "", 2),
    ] {
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n{dep}");
        let a = format!("{m}\nfn z() {{ redis::x(); }}\n");
        let files = [
            ("Cargo.toml", cargo.as_str()),
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", a.as_str()),
            ("src/b.rs", "use crate::a::*;\nfn z() { redis::x(); }\n"),
        ];
        let got = vi_pham("rust-gen", &files, law).len();
        if got != n {
            wrong.push(format!("{m} {dep}: {got}, cần {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Khối biểu thức trong macro không phải module: `use` và `mod` ở đó không che
/// crate ở ngoài. Nhánh `cfg` thì có thể che, nhưng crate vẫn dùng ở nhánh kia.
#[test]
fn rust_khoi_trong_macro_khong_che_crate() {
    let law = "component A at src/a.rs @human #accepted\n\
               component M at src/mock/redis.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> M, Redis @human #accepted\n";
    let mut wrong = Vec::new();
    for (m, crate_too, mock_too) in [
        ("lazy_static! { static ref A: u8 = { use crate::mock::*; redis::N }; }", true, true),
        ("cfg_x! { const A: u8 = { use crate::mock::*; 1 }; }", true, false),
        ("cfg_x! { const A: u8 = if B { 1 } else { use crate::mock::*; 1 }; }", true, false),
        ("cfg_x! { impl S { const A: u8 = { use crate::mock::*; 1 }; } }", true, false),
        ("t! { describe \"q\" { it \"w\" { use crate::mock::*; } } }", true, false),
        ("lazy! { static ref A: u8 = { mod redis {} 1 }; }", true, false),
        ("cfg_x! { fn f(a: [u8; {3}]) { use crate::mock::*; } }", true, false),
        ("cfg_x! { fn f(a: Foo<{3}>) { use crate::mock::*; } }", true, false),
        ("cfg_x! { fn f<T>(a: Foo<T, {3}>) where T: X, { use crate::mock::*; } }", true, false),
        ("fn y(a: [u8; {3}]) { cfg! { mod redis {} } }", true, false),
        ("gen! { type redis => 1 }", true, false),
        ("cfg_if! { if #[cfg(test)] { use crate::mock as redis; } }", true, false),
        ("cfg_if! { if #[cfg(any(a, b))] { mod q {} } else { use crate::mock::*; } }", false, true),
        ("cfg_select! { unix => { use crate::mock::*; } }", false, true),
        ("cases! { one => { use crate::mock::*; } }", true, false),
        ("macro_rules! t { ($n:ident, $b:block) => { fn $n() $b } }\ncfg_if! { if #[cfg(a)] { use crate::mock::*; } }", false, true),
    ] {
        let a = format!("{m}\nfn z() {{ redis::x(); }}\n");
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[ dependencies . redis ]\nversion = \"1\"\n"),
            ("src/lib.rs", "mod a; mod mock;\n"),
            ("src/a.rs", a.as_str()),
            ("src/mock.rs", "pub mod redis;\n"),
            ("src/mock/redis.rs", ""),
        ];
        let got: Vec<_> = vi_pham("rust-khoi", &files, law).into_iter().map(|v| v.1).collect();
        if (got.iter().any(|t| t == "Redis"), got.iter().any(|t| t == "M")) != (crate_too, mock_too) {
            wrong.push(format!("{m}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Như trên, khi tên tới file khác qua glob.
#[test]
fn rust_mock_trong_nhanh_cfg_khong_che_crate_qua_glob() {
    let law = "component A at src/a/c.rs, src/d.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> Redis @human #accepted\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nredis = \"1\"\n"),
        ("src/lib.rs", "mod a; mod d; mod mock;\n"),
        ("src/a.rs", "mod c;\ncfg_if! { if #[cfg(test)] { pub use crate::mock::redis; } }\n"),
        ("src/a/c.rs", "use super::*;\nfn z() { redis::x(); }\n"),
        ("src/d.rs", "use crate::a::*;\nfn z() { redis::x(); }\n"),
        ("src/mock.rs", "pub mod redis;\n"),
        ("src/mock/redis.rs", ""),
    ];
    assert_eq!(vi_pham("rust-mock-glob", &files, law).len(), 2);
}

/// Khai báo hàm không thân trong `macro_rules!` không lây sang macro sau.
#[test]
fn rust_fn_khong_than_trong_macro_khong_lay() {
    let law = "component A at src/a.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> Redis @human #accepted\n";
    let a = "macro_rules! t { ($n:ident, $b:block) => { fn $n() $b } }\n\
             macro_rules! g { () => { pub mod redis {} } }\ng!();\nfn z() { redis::x(); }\n";
    let files = [("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"), ("src/lib.rs", "mod a;\n"), ("src/a.rs", a)];
    assert_eq!(vi_pham("rust-fn-lay", &files, law), []);
}

/// `use` nằm trong macro bọc item của module thì cả module thấy tên đó.
#[test]
fn rust_use_trong_macro_boc_item() {
    let law = "component A at src/a.rs, src/c.rs @human #accepted\n\
               component B at src/net.rs @human #accepted\n\
               deny A -> B @human #accepted\n";
    let mut wrong = Vec::new();
    for (m, n) in [
        ("cfg_net! { pub use crate::x::*; }\n", 2),
        ("cfg_net! { use crate::x::*; }\n", 1),
        ("fn y() { use crate::x::*; }\n", 0),
        ("fn y() { cfg_net! { use crate::x::*; } }\n", 0),
    ] {
        let a = format!("{m}fn z() {{ net::g(); }}\n");
        let c = format!("{}fn z() {{ net::g(); }}\n", if n == 2 { "use crate::a::*;\n" } else { "" });
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"),
            ("src/lib.rs", "mod a; mod c; mod x; mod net;\n"),
            ("src/a.rs", a.as_str()),
            ("src/c.rs", c.as_str()),
            ("src/x.rs", "pub use crate::net;\n"),
            ("src/net.rs", ""),
        ];
        let got: Vec<_> = vi_pham("rust-use-macro", &files, law).into_iter().filter(|v| v.2 == 2).collect();
        if got.len() != n {
            wrong.push(format!("{m}: {got:?}, cần {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Edition 2015: `::b::f()` tính từ gốc crate. Từ 2018 thì `b` là crate.
#[test]
fn rust_edition_2015_hai_cham_dan_dau_la_goc_crate() {
    let law = "component A at src/a.rs @human #accepted\n\
               component B at src/b.rs @human #accepted\n\
               deny A -> B @human #accepted\n";
    for (edition, n) in [("", 1), ("edition = \"2015\"\n", 1), ("edition = \"2021\"\n", 0), ("edition.workspace = true\n", 0)] {
        let cargo = format!("[package]\nname = \"app\"\n{edition}");
        let files = [
            ("Cargo.toml", cargo.as_str()),
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "fn f() { ::b::g(); }\n"),
            ("src/b.rs", ""),
        ];
        assert_eq!(vi_pham("rust-2015", &files, law).len(), n, "{edition}");
    }
}

/// Glob trỏ vào `mod` viết lồng thì lấy tên của `mod` đó, không phải của file.
#[test]
fn rust_glob_vao_mod_long_va_mod_trong_macro() {
    let law = "component A at src/a.rs, src/m.rs, src/x.rs, src/p.rs, src/q.rs @human #accepted\n\
               component B at src/b.rs @human #accepted\n\
               component L at src/log.rs @human #accepted\n\
               component R at src/m/redis.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> B, L, R, Redis @human #accepted\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nlog = \"1\"\n"),
        (
            "src/lib.rs",
            "extern crate redis as r;\nmod a; mod b; mod c; mod m; mod x; mod log; mod p; mod q; mod real;\n\
             pub mod prelude { pub use crate::c::q; pub use crate::b as store; use crate::b as hidden; }\n\
             pub use real as other;\n",
        ),
        // `log` là crate; `store` tới từ prelude; `hidden` riêng tư.
        ("src/a.rs", "use crate::prelude::*;\nfn z() {\n    log::info!();\n    store::g();\n    hidden::g();\n}\n"),
        ("src/b.rs", ""),
        ("src/c.rs", ""),
        ("src/log.rs", ""),
        // `mod` do macro bọc vẫn là module con của file.
        ("src/m.rs", "cfg_if! { if #[cfg(x)] { mod redis; } }\nfn z() {\n    redis::x();\n}\n"),
        ("src/m/redis.rs", ""),
        // `extern crate … as` ở gốc crate có hiệu lực ở mọi file.
        ("src/x.rs", "fn z() {\n    r::x();\n}\n"),
        ("src/real.rs", "pub use crate::b as store;\n"),
        ("src/p.rs", "use crate::other::*;\nfn z() {\n    store::g();\n}\n"),
        // `mod redis;` riêng tư của `m`: glob không đưa ra, nên đây là crate.
        ("src/q.rs", "use crate::m::*;\nfn z() {\n    redis::x();\n}\n"),
    ];
    let want = [("src/a.rs", "B", 4), ("src/m.rs", "R", 3), ("src/p.rs", "B", 3), ("src/q.rs", "Redis", 3), ("src/x.rs", "Redis", 2)];
    let want: Vec<_> = want.iter().map(|(f, t, l)| (f.to_string(), t.to_string(), *l)).collect();
    assert_eq!(vi_pham("rust-glob-long", &files, law), want);
}

/// `mod q; pub use q::*;`: glob tính từ module viết nó, không phải từ gốc crate.
#[test]
fn rust_glob_tuong_doi_va_glob_ca_crate() {
    let law = "component A at src/a.rs, src/e.rs, src/i.rs, src/main.rs @human #accepted\n\
               component B at src/b.rs @human #accepted\n\
               component C at src/c.rs @human #accepted\n\
               deny A -> B, C @human #accepted\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"),
        (
            "src/lib.rs",
            "mod a; pub mod b; mod c; mod e; mod i; mod p; mod types;\n\
             mod real { pub use crate::b as store; }\npub use real as prelude;\n",
        ),
        ("src/main.rs", "use app::*;\nfn main() {\n    b::g();\n}\n"),
        ("src/p/mod.rs", "mod types; mod q; pub use types::*; pub use q::*;\n"),
        ("src/p/types.rs", "pub mod inner { pub fn g() {} }\n"),
        ("src/p/q.rs", "pub use crate::b as shop;\n"),
        // Trùng tên với `p::types`, và cũng có `inner`.
        ("src/types.rs", "pub use crate::c as inner;\n"),
        ("src/a.rs", "use crate::p::*;\nfn z() {\n    inner::g();\n    shop::g();\n}\n"),
        ("src/e.rs", "use crate::prelude::*;\nfn z() {\n    store::g();\n}\n"),
        ("src/i.rs", "mod own { pub use crate::b as mine; }\nuse own::*;\nfn z() {\n    mine::g();\n}\n"),
        ("src/b.rs", ""),
        ("src/c.rs", ""),
    ];
    let want = [("src/a.rs", 4), ("src/e.rs", 3), ("src/main.rs", 3)];
    let mut got = vi_pham("rust-glob-tuong-doi", &files, law);
    // Cùng đích với câu `use` ở dòng 1 thì gộp vào dòng đó.
    assert!(got.iter().any(|v| v.0 == "src/i.rs"), "{got:?}");
    let want: Vec<_> = want.iter().map(|(f, l)| (f.to_string(), "B".to_string(), *l)).collect();
    got.retain(|v| v.0 != "src/i.rs");
    assert_eq!(got, want);
}
