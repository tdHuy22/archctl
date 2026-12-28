//! Test đầu-tới-cuối trên dự án mẫu trong `examples/shop`.
//!
//! Dự án mẫu cố ý chứa hai vi phạm, hai import không phân giải được, một file
//! ngoài sơ đồ, và vài chuỗi trông giống import trong chú thích. Nhờ vậy một
//! lần chạy kiểm được cả đường đúng lẫn đường sai.

use arch_core::check::{Reason, Via, check};
use std::path::{Path, PathBuf};

#[path = "../src/testclock.rs"]
#[allow(dead_code)]
mod testclock;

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
    kiem(tag, files, law).0
}

/// Vi phạm, và những chỗ `check` nói là chưa phân giải được.
fn kiem(tag: &str, files: &[(&str, &str)], law: &str) -> (Vec<(String, String, usize)>, Vec<String>) {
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
    (found, r.unresolved.iter().map(|u| u.spec.clone()).collect())
}

/// `gen! { redis }` có sinh `mod redis` hay không thì đọc định nghĩa mới biết.
/// Không đọc được thì nói ra, không im lặng bỏ qua.
#[test]
fn rust_khai_trien_macro_de_biet_module() {
    const LAW: &str = "component A at src/a.rs @human #accepted\n\
                       external Redis at redis @human #accepted\n\
                       deny A -> Redis @human #accepted\n";
    const EACH: &str = "macro_rules! gen { ($($n:ident),* $(,)?) => { $(pub mod $n { pub fn x() {} })* } }\n";
    const DEP: &str = "[dependencies]\nredis = \"1\"\n";
    let mut wrong = Vec::new();
    for (lib, a, dep, violations, unsure) in [
        ("", format!("{EACH}gen! {{ kafka, redis }}"), DEP, 0, 0),
        (EACH, "gen! { redis, }".into(), DEP, 0, 0),
        ("#[macro_export] macro_rules! gen { ($n:ident) => { mod $n {} } }", "crate::gen!(redis);".into(), DEP, 0, 0),
        (EACH, "gen! { kafka }".into(), DEP, 1, 0),
        (EACH, "mod t { gen! { redis } }".into(), DEP, 1, 0),
        ("macro_rules! gen { () => { pub mod redis {} } }", "gen!();".into(), DEP, 0, 0),
        ("", "macro_rules! gen { ($n:ident) => { fn $n() {} } }\ngen! { redis }".into(), DEP, 1, 0),
        ("", "macro_rules! gen { ($a:ident => $b:ident) => { mod $a {} } }\ngen! { kafka => redis }".into(), DEP, 1, 0),
        ("", "macro_rules! gen { ($a:ident => $b:ident) => { mod $a {} } }\ngen! { redis => kafka }".into(), DEP, 0, 0),
        (
            "",
            "macro_rules! gen { ($(#[$m:meta])* $v:vis $n:ident { $($t:tt)* }) => { $(#[$m])* $v mod $n { $($t)* } } }\n\
             gen! { #[doc = \"x\"] pub(crate) redis { fn x() {} } }"
                .into(),
            DEP,
            0,
            0,
        ),
        (
            "",
            "macro_rules! inner { ($n:ident) => { mod $n {} } }\nmacro_rules! gen { ($($t:tt)*) => { inner! { $($t)* } } }\ngen! { redis }".into(),
            DEP,
            0,
            0,
        ),
        ("", format!("{EACH}macro_rules! cfg_net {{ ($($i:item)*) => {{ $($i)* }} }}\ncfg_net! {{ gen! {{ redis }} }}"), DEP, 0, 0),
        // `paste!` ghép tên.
        ("", "paste! { pub mod [<red is>] {} }".into(), DEP, 0, 0),
        ("", "macro_rules! gen { ($n:ident) => { paste::paste! { mod [<$n:lower is>] {} } } }\ngen! { Red }".into(), DEP, 0, 0),
        ("", "macro_rules! gen { ($n:ident) => { paste::paste! { mod [<$n:lower is>] {} } } }\ngen! { Bad }".into(), DEP, 1, 0),
        // Chỉ sinh ra khi thử nghiệm thì không che crate.
        ("", "macro_rules! gen { ($n:ident) => { #[cfg(test)] mod $n {} } }\ngen! { redis }".into(), DEP, 1, 0),
        ("", format!("{EACH}#[cfg(test)] gen! {{ redis }}"), DEP, 1, 0),
        ("", format!("{EACH}#[cfg(feature = \"mock\")] gen! {{ redis }}"), DEP, 1, 0),
        ("", "cfg_test! { mod redis {} }".into(), DEP, 1, 0),
        ("macro_rules! gen { ($n:ident) => { #[cfg(test)] pub mod $n {} } }\npub mod net { gen! { redis } }", "use crate::net::*;".into(), DEP, 1, 0),
        // `literal` không nhận tên; `$n` nằm giữa một đường dẫn.
        ("", "macro_rules! gen { ($l:literal) => {}; ($n:ident) => { mod $n {} } }\ngen! { redis }".into(), DEP, 0, 0),
        ("", "macro_rules! gen { ($l:literal, $n:ident) => { mod $n {} } }\ngen! { -1.5e3f64, redis }".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { ($p:ident) => { use crate::m::$p; } }\ngen! { redis }".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { () => { use crate::m::*; } }\ngen!();".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! w { ($($i:item)*) => { $($i)* } }\nw! { use crate::m::*; }".into(), DEP, 0, 0),
        // Bản khai trùng tên ở chỗ khác không phải macro được gọi: không biết macro đó
        // sinh ra gì.
        (EACH, "use foo::gen;\ngen! { redis }".into(), DEP, 0, 1),
        ("mod t { macro_rules! gen { ($n:ident) => { mod $n {} } } }", "gen! { redis }".into(), DEP, 0, 1),
        ("", "mod t { macro_rules! gen { ($n:ident) => { mod $n {} } } }\ngen! { redis }".into(), DEP, 0, 1),
        ("mod t { macro_rules! gen { ($n:ident) => { mod $n {} } } pub(crate) use gen; }", "use crate::t::gen;\ngen! { redis }".into(), DEP, 0, 0),
        // Kiểu có dấu phẩy; đường dẫn ghép từ từng đoạn; `mod` lồng trong phần
        // khai triển.
        ("", "macro_rules! gen { ($($n:ident: $v:ty),+) => { $(pub mod $n { type A = $v; })+ } }\ngen! { kafka: Map<A, B>, redis: u8 }".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { ($($n:ident)::*) => { use $($n)::*; } }\ngen! { crate::m::redis }".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { ($p:path) => { use $p; } }\ngen! { crate::m::redis }".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { ($p:ident) => { mod inner { pub use crate::m::$p; } pub use inner::*; } }\ngen! { redis }".into(), DEP, 0, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { ($p:ident) => { mod inner { use crate::m::$p; } pub use inner::*; } }\ngen! { redis }".into(), DEP, 1, 0),
        // Macro bọc item tự thêm `#[cfg(test)]`.
        ("pub mod m { pub mod redis {} }", "macro_rules! w { ($($i:item)*) => { $(#[cfg(test)] $i)* } }\nw! { use crate::m::redis; }".into(), DEP, 1, 0),
        ("pub mod m { pub mod redis {} }", "macro_rules! w { ($($i:item)*) => { $(#[cfg(test)] $i)* } }\nw! { use crate::m::*; }".into(), DEP, 1, 0),
        ("", "macro_rules! w { ($($i:item)*) => { $(#[cfg(test)] $i)* } }\nw! { mod redis {} }".into(), DEP, 1, 0),
        ("", "macro_rules! w { ($($i:item)*) => { $(#[cfg(test)] $i)* } }\nw! { mod redis {} }".into(), "", 0, 1),
        ("", "macro_rules! w { ($($i:item)*) => { $(#[cfg(unix)] $i)* } }\nw! { mod redis {} }".into(), DEP, 0, 1),
        ("pub mod n { macro_rules! w { ($($i:item)*) => { $(#[cfg(test)] $i)* } }\nw! { pub mod redis {} } }", "use crate::n::*;".into(), DEP, 1, 0),
        // `gen` là của `foo`: bản riêng tư ở file, hàm, module khác không thấy được.
        ("mod n { macro_rules! gen { ($n:ident) => { mod $n {} } } }", "use foo::*;\ngen! { redis }".into(), DEP, 0, 1),
        ("", "fn q() { macro_rules! gen { ($n:ident) => { mod $n {} } } }\ngen! { redis }".into(), DEP, 0, 1),
        ("#[macro_use] mod n { macro_rules! gen { ($n:ident) => { mod $n {} } } }", "gen! { redis }".into(), DEP, 0, 0),
        ("", "#[macro_use] mod n { macro_rules! gen { ($n:ident) => { mod $n {} } } }\ngen! { redis }".into(), DEP, 0, 0),
        // `not(feature = "x")` chỉ là chỗ thay cho crate khi `x` nói về crate đó.
        ("", "#[cfg(not(feature = \"use-redis\"))] mod redis {}".into(), DEP, 1, 0),
        ("", "#[cfg(not(feature = \"std\"))] mod redis {}".into(), DEP, 0, 1),
        ("", "#[cfg(not(feature = \"std\"))] mod redis {}".into(), "", 0, 0),
        ("", "macro_rules! w { ($($i:item)*) => { $(#[cfg(not(feature = \"std\"))] $i)* } }\nw! { mod redis {} }".into(), DEP, 0, 1),
        ("", "cfg_if! { if #[cfg(unix)] { mod redis {} } }".into(), DEP, 0, 1),
        ("", "cfg_if! { if #[cfg(unix)] { mod redis {} } }".into(), "", 0, 0),
        // Mọi cấu hình đều có module.
        ("", "cfg_if! { if #[cfg(unix)] { mod redis {} } else { mod redis {} } }".into(), DEP, 0, 0),
        ("", "#[cfg(not(feature = \"std\"))] mod redis {}\n#[cfg(feature = \"std\")] mod redis {}".into(), DEP, 0, 0),
        ("", "#[cfg(test)] mod redis {}\n#[cfg(not(test))] mod redis {}".into(), DEP, 0, 0),
        ("", "#[cfg(test)] mod redis {}\n#[cfg(feature = \"mock\")] mod redis {}".into(), DEP, 1, 0),
        ("", "#[cfg(unix)] mod redis {}\n#[cfg(not(unix))] mod redis {}\nuse redis::X;".into(), "", 0, 0),
        ("", "#[cfg(all(unix, not(feature = \"redis\")))] mod redis {}\n#[cfg(all(windows, not(feature = \"redis\")))] mod redis {}".into(), DEP, 1, 0),
        ("", "#[cfg(not(feature = \"runtime-redisx\"))] mod redis {}".into(), DEP, 0, 1),
        ("", "cfg_if! { if #[cfg(test)] { mod redis {} } else { mod redis {} } }".into(), DEP, 0, 0),
        ("mod m { pub mod redis {} }", "cfg_if! { if #[cfg(test)] { use crate::m::redis; } else { use crate::m::redis; } }".into(), DEP, 0, 0),
        ("", "cfg_if! { if #[cfg(test)] { mod redis {} } else if #[cfg(unix)] { mod redis {} } }".into(), DEP, 0, 1),
        ("", "cfg_if! { if #[cfg(unix)] { cfg_if! { if #[cfg(test)] { mod redis {} } else { mod redis {} } } } }".into(), DEP, 0, 1),
        // Tên macro có chữ `test` mà không phải mock.
        ("", "cfg_not_test! { mod redis {} }".into(), DEP, 0, 0),
        ("", "testing::w! { mod redis {} }".into(), DEP, 0, 0),
        // Lời gọi quá dài thì không biết, không phải là không sinh gì.
        ("", format!("{EACH}gen! {{ {} redis }}", "n, ".repeat(3_000)), "", 0, 1),
        ("", format!("macro_rules! w {{ ($($i:item)*) => {{ $(#[cfg(test)] $i)* }} }}\nw! {{ mod redis {{}} fn f() {{ {} }} }}", "x(); ".repeat(1_500)), DEP, 0, 1),
        ("pub mod t { macro_rules! gen { ($n:ident) => { mod $n {} } }\npub(crate) use gen; }", "use crate::t::gen as g;\ng! { redis }".into(), DEP, 0, 0),
        // Lời gọi dài không liên quan thì không đổi gì.
        ("", format!("cfg_net! {{ mod redis {{}} }}\nother! {{ {} }}", "n, ".repeat(3_000)), DEP, 0, 0),
        // Đường dẫn đã viết nói rõ macro của crate nào.
        ("", "macro_rules! gen { ($n:ident) => { mod $n {} } }\nfoo::gen! { redis }".into(), DEP, 0, 1),
        ("", "mod t { macro_rules! gen { ($n:ident) => { mod $n {} } }\npub(crate) use gen; }\nt::gen! { redis }".into(), DEP, 0, 0),
        // `$crate`.
        ("pub mod m { pub mod redis {} }", "macro_rules! gen { ($n:ident) => { use $crate::$n::redis; } }\ngen! { m }".into(), DEP, 0, 0),
        // Tham số thiếu, hay viết dở.
        ("", "macro_rules! op { ($($l:literal)* ; $t:tt) => {} }\nop! { 1 2 ; - }".into(), DEP, 1, 0),
        ("", "macro_rules! op { ($l:literal) => {} }\nop! { - }".into(), DEP, 1, 0),
        // Macro của crate ngoài.
        ("", "gen! { redis }".into(), DEP, 0, 1),
        ("", "gen! { redis }".into(), "", 0, 1),
        ("", "gen! { Red }".into(), "", 0, 1),
        ("", "gen! { kafka }".into(), "", 1, 0),
        // Không dừng, hay không khớp nhánh nào.
        ("", "macro_rules! g { ($($t:tt)*) => { g! { a $($t)* } } }\ng! { redis }".into(), DEP, 1, 0),
        ("", "macro_rules! g { (x) => { mod redis {} } }\ng! { redis }".into(), "", 0, 1),
    ] {
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n{dep}");
        let (lib, src) = (format!("{lib}\nmod a;\n"), format!("{a}\nfn z() {{ redis::x(); }}\n"));
        let files = [("Cargo.toml", cargo.as_str()), ("src/lib.rs", lib.as_str()), ("src/a.rs", src.as_str())];
        let (v, u) = kiem("rust-khai-trien", &files, LAW);
        if (v.len(), u.len()) != (violations, unsure) {
            wrong.push(format!("{a} [{dep}]: {v:?} {u:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `use redis::X` mà `redis` là module ngay đó thì không phải crate `redis`.
#[test]
fn rust_use_qua_module_tai_cho_khong_phai_crate() {
    let law = "component A at src/a/** @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> Redis @human #accepted\n";
    let mut wrong = Vec::new();
    for (a, dep, n) in [
        ("mod redis { pub struct X; }\nuse redis::X;", false, 0),
        ("mod redis;\nuse redis::X;", false, 0),
        ("macro_rules! gen { ($n:ident) => { mod $n {} } }\ngen! { redis }\nuse redis::X;", false, 0),
        ("mod t { pub mod redis {} }\nuse t::*;\nuse redis::X;", false, 0),
        ("use crate::r::*;\nuse redis::X;", false, 0),
        ("mod redis {}\nuse ::redis::X;", false, 1),
        ("mod t { mod redis {} }\nuse redis::X;", false, 1),
        ("use redis::redis;\nuse redis::X;", false, 2),
        ("use crate::s::redis;\nuse redis::X;", true, 1),
        ("use crate::r::redis;\nuse redis::X;", true, 0),
        ("use crate::r::redis::X as redis;\nuse redis::X;", true, 1),
        ("use serde::*;\nuse redis::X;", false, 1),
        ("use redis::X;", false, 1),
    ] {
        let dep = if dep { "[dependencies]\nredis = \"1\"\n" } else { "" };
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n{dep}");
        let files = [
            ("Cargo.toml", cargo.as_str()),
            ("src/lib.rs", "mod a; mod r; mod s;\n"),
            ("src/a/mod.rs", a),
            ("src/r.rs", "pub mod redis { pub struct X; }\n"),
            ("src/s.rs", "pub fn redis() {}\n"),
        ];
        let got = vi_pham("rust-use-tai-cho", &files, law);
        if got.iter().map(|v| v.2).collect::<std::collections::HashSet<_>>().len() != n {
            wrong.push(format!("{a}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `rustls-webpki` có thư viện tên `webpki`: `Cargo.toml` không nói được điều đó.
/// Một tên trùng chỉ có ở một cấu hình thì không đủ để kết luận là không phải
/// crate.
#[test]
fn rust_ten_thu_vien_la_va_module_o_mot_cau_hinh() {
    let law = "component A at src/a/** @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> Redis @human #accepted\n";
    let mut wrong = Vec::new();
    for (a, unsure) in [
        ("#[cfg(test)] mod redis;\nuse redis::X;", true),
        ("#[cfg(feature = \"r\")] use redis::X;\n#[cfg(not(feature = \"r\"))] mod redis {}", true),
        ("#[cfg(test)] use crate::m::redis;\nuse redis::X;", true),
        ("#[cfg(test)] use crate::m::*;\nuse redis::X;", true),
        ("#[cfg(test)] use crate::m::redis;\nfn z() { redis::x(); }", true),
        ("mod redis;\nuse redis::X;", false),
    ] {
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nrustls-redis = \"1\"\n"),
            ("src/lib.rs", "mod a; mod m;\n"),
            ("src/a/mod.rs", a),
            ("src/m.rs", "pub mod redis {}\n"),
        ];
        let (v, u) = kiem("rust-ten-thu-vien", &files, law);
        if !v.is_empty() || u.is_empty() == unsure {
            wrong.push(format!("{a}: {v:?} {u:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Edition 2015: `use net::X` tính từ gốc crate, không theo glob ở đó.
#[test]
fn rust_2015_use_tinh_tu_goc() {
    let law = "component A at src/a.rs @human #accepted\n\
               component N at src/net.rs @human #accepted\n\
               deny A -> N @human #accepted\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        ("src/lib.rs", "mod a; mod m; mod net;\n"),
        ("src/a.rs", "use m::*;\nuse net::X;\n"),
        ("src/m.rs", "pub mod net {}\n"),
        ("src/net.rs", ""),
    ];
    assert_eq!(vi_pham("rust-2015-tinh-tu-goc", &files, law).len(), 1);
}

/// `$crate::m` trong phần khai triển là một cạnh thật. Macro của file khác chỉ
/// dùng được qua `#[macro_use]`, `use`, hay khi khai ở module chứa nó.
#[test]
fn rust_macro_giua_cac_file() {
    const LAW: &str = "component A at src/a.rs @human #accepted\n\
                       component M at src/m.rs @human #accepted\n\
                       external Redis at redis @human #accepted\n\
                       deny A -> M, Redis @human #accepted\n";
    const GEN: &str = "macro_rules! gen { ($n:ident) => { use $crate::m::$n; } }\n";
    let mut wrong = Vec::new();
    for (lib, a, net, want) in [
        ("#[macro_use] mod net;", "gen! { redis }", GEN.to_string(), "M"),
        ("mod net;", "gen! { redis }", GEN.to_string(), ""),
        ("mod net;\n#[macro_use] extern crate foo;", "gen! { redis }", GEN.to_string(), ""),
        ("mod net;", "use foo::*;\ngen! { redis }", GEN.to_string(), ""),
        ("mod net;", "use crate::net::gen;\ngen! { redis }", format!("{GEN}pub(crate) use gen;"), "M"),
        ("mod net;", "use crate::net::*;\ngen! { redis }", format!("{GEN}pub(crate) use gen;"), "M"),
        ("mod net;", "crate::gen! { redis }", format!("#[macro_export] {GEN}"), "M"),
        ("mod net;\nmod p { pub use foo::gen; }", "use crate::p::gen;\ngen! { redis }", format!("#[macro_export] {GEN}"), ""),
        ("mod net;\nmod p { pub use foo::gen; }", "use crate::p::*;\ngen! { redis }", format!("{GEN}pub(crate) use gen;"), ""),
        ("mod net;\nmod p { pub use crate::net::gen; }", "use crate::p::*;\ngen! { redis }", format!("{GEN}pub(crate) use gen;"), "M"),
        ("mod net;\npub(crate) use net::*;", "use crate::*;\ngen! { redis }", format!("{GEN}pub(crate) use gen;"), "M"),
        ("mod net;", "use foo::gen;\ngen! { redis }", format!("#[macro_export] {GEN}"), ""),
    ] {
        let lib = format!("{lib}\nmod a; mod m;\n");
        let a = format!("{a}\nfn z() {{ redis::x(); }}\n");
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nredis = \"1\"\n"),
            ("src/lib.rs", lib.as_str()),
            ("src/a.rs", a.as_str()),
            ("src/net.rs", net.as_str()),
            ("src/m.rs", "pub mod redis {}\n"),
        ];
        // Rỗng: `gen!` là của `foo`, nên không biết `redis` là module hay crate.
        let (found, unsure) = kiem("rust-macro-file", &files, LAW);
        let mut got: Vec<_> = found.into_iter().map(|(_, to, _)| to).collect();
        if !unsure.is_empty() {
            got.push(String::new());
        }
        if got != [want] {
            wrong.push(format!("{lib}{a}{net}: {got:?}, cần {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Từ edition 2018, có `src/redis.rs` không làm `redis` ở file khác thành module.
#[test]
fn rust_file_cung_ten_khong_che_crate() {
    let law = "component All at src/** @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny All -> Redis @human #accepted\n";
    let mut wrong = Vec::new();
    for (edition, lib, a, n) in [
        ("2021", "mod redis;", "use redis::X;", 1),
        ("2021", "mod redis;", "use ::redis::X;", 1),
        ("2021", "mod redis;", "use ::redis as r;\nfn z() { r::x(); }", 1),
        ("2021", "mod redis;", "use foo::*;\nuse redis::X;", 1),
        ("2021", "mod redis;", "fn z() { redis::x(); }", 1),
        ("2021", "mod redis;", "use crate::redis::X;", 0),
        ("2021", "mod redis;", "use super::redis;\nfn z() { redis::x(); }", 0),
        ("2021", "mod redis;\nfn z() { redis::x(); }", "", 0),
        ("2021", "mod redis;\npub use ::redis::Client;", "use crate::Client;", 2),
        ("2021", "#[cfg(test)] mod redis;\nuse redis::X;", "", 1),
        ("2021", "mod redis;\nmod t { use redis::X; }", "", 1),
        // Nhập đích danh thì là module; rustc chỉ từ chối tên tới từ glob.
        ("2021", "mod redis;", "use super::redis;\nuse redis::X;", 0),
        ("2021", "mod redis;", "use crate::redis::{self, X};\nfn z() { use redis::X; }", 0),
        ("2021", "mod redis;", "mod redis {}\nuse redis::X;", 0),
        ("2021", "mod redis;", "use super::*;\nuse redis::X;", 1),
        ("2021", "mod redis;\nextern crate redis as r;", "use ::r::X;", 2),
        ("2021", "mod redis;\nextern crate redis as r;", "use r::X;", 2),
        ("2021", "cfg_if! { if #[cfg(a)] { mod redis {} } else if #[cfg(b)] { mod redis {} } else { extern crate redis; } }\nfn z() { redis::x(); }", "", 2),
        ("2015", "mod redis;", "use redis::X;", 0),
        ("2015", "#[cfg(unix)] extern crate redis;\n#[cfg(not(unix))] mod redis;", "use redis::X;", 2),
        ("2015", "mod redis;", "use ::redis::X;", 0),
    ] {
        let lib = format!("{lib}\nmod a;\n");
        let cargo = format!("[package]\nname = \"app\"\nedition = \"{edition}\"\n[dependencies]\nredis = \"1\"\n");
        let files =
            [("Cargo.toml", cargo.as_str()), ("src/lib.rs", lib.as_str()), ("src/a.rs", a), ("src/redis.rs", "pub struct X;\n")];
        let got = vi_pham("rust-file-cung-ten", &files, law);
        if got.len() != n {
            wrong.push(format!("{edition} {lib}{a}: {got:?}, cần {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `redis_1 = { package = "redis" }`: luật viết tên gói hay tên trong mã đều được.
#[test]
fn rust_dependency_doi_ten() {
    let mut wrong = Vec::new();
    let long = format!("description = \"\"\"\n{}\"\"\"\n[dependencies]\nredis_1 = {{ package = \"redis\" }}\n", "x {\n".repeat(1_500));
    for (deps, shared, law, n) in [
        ("[dependencies]\nredis_1 = { version = \"1\", package = \"redis\" }\n", "", "redis", 1),
        ("[dependencies]\nredis_1 = { version = \"1\", package = \"redis\" }\n", "", "redis_1", 1),
        ("[dependencies.redis-1]\nversion = \"1\"\npackage = \"redis\"\n", "", "redis", 1),
        ("[target.'cfg(unix)'.dependencies]\nredis_1.package = \"redis\"\n", "", "redis", 1),
        ("[dependencies]\nredis-1 = \"1\"\n", "", "redis-1", 1),
        ("[dependencies]\nredis_1 = { features = [ # {\n  \"a\",\n], package = \"redis\" }\n", "", "redis", 1),
        (long.as_str(), "", "redis", 1),
        ("[dependencies]\nredis_1 = { \"package\" = \"redis\" }\n", "", "redis", 1),
        ("description = \"\"\"\nfoo {bar [it's] \\\"\"\" [\n\"\"\"\n[dependencies]\nredis_1 = { package = \"redis\" }\n", "", "redis", 1),
        ("description = '''\n[dependencies]\nx {\\'''\n[dependencies]\nredis_1 = { package = \"redis\" }\n", "", "redis", 1),
        ("[target.a.dependencies]\nredis_1 = { package = \"redis\" }\n[target.b.dependencies]\nredis_1 = { package = \"fred\" }\n", "", "redis", 1),
        ("[dependencies]\nredis_1.workspace = true\n", "redis_1 = { package = \"redis\", version = \"1\" }", "redis", 1),
        ("[dependencies]\nredis_1 = { workspace = true }\n", "redis_1 = { package = \"fred\", version = \"1\" }", "redis", 0),
        ("[dependencies]\nredis_1 = \"1\"\n", "redis_1 = { package = \"redis\", version = \"1\" }", "redis", 0),
    ] {
        let root = format!("[workspace]\nmembers = [\"app\"]\n[workspace.dependencies]\n{shared}\n");
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n{deps}");
        let files = [
            ("Cargo.toml", root.as_str()),
            ("app/Cargo.toml", cargo.as_str()),
            ("app/src/lib.rs", "use redis_1 as redis;\nfn z() { redis::x(); }\n"),
        ];
        let law = format!(
            "component All at app/src/** @human #accepted\nexternal Redis at {law} @human #accepted\ndeny All -> Redis @human #accepted\n"
        );
        let got = vi_pham("rust-doi-ten-goi", &files, &law);
        if got.len().min(1) != n {
            wrong.push(format!("{deps}{shared}: {got:?}, cần {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `use crate::api; use api::x::Y;`: phụ thuộc vào `api/x.rs` báo đúng một lần.
#[test]
fn rust_use_qua_ten_da_nhap_van_la_phu_thuoc() {
    let law = "component A at src/a.rs @human #accepted\n\
               component X at src/api/x.rs @human #accepted\n\
               deny A -> X @human #accepted\n";
    for (edition, a) in [
        ("2021", "use crate::api;\nfn z() { use api::x::Y; }"),
        ("2021", "use crate::api;\nuse api::x::Y;"),
        ("2021", "#[cfg(unix)] use crate::api;\n#[cfg(unix)] use api::x::Y;"),
        ("2021", "use crate::api;\nfn z() { api::x::y(); }"),
        ("2021", "use super::api::{self};\nuse api::x;"),
        ("2015", "use api::x::Y;"),
        // Qua một tên trung gian.
        ("2021", "mod k { pub(crate) use crate::api::x; }\nuse k::x;"),
        ("2021", "use crate::api;\nmod t { use super::api; use api::x::Y; }"),
        ("2021", "use crate::api;\n#[cfg(test)] mod tests { use super::api; use api::x::Y; }"),
        ("2021", "use crate::api;\nmod t { use super::api; fn z() { use api::x::Y; } }"),
        ("2021", "mod t { use crate::api; mod u { use super::api; use api::x::Y; } }"),
        ("2021", "use crate::prelude::api;\nuse api::x::Y;"),
        ("2021", "use crate::prelude::api;\nfn z() { api::x::y(); }"),
        ("2021", "mod k { pub(crate) use crate::api; }\nuse k::api;\nuse api::x::Y;"),
        ("2021", "use crate::all::api;\nuse api::x::Y;"),
        ("2021", "use crate::all::api;\nfn z() { api::x::y(); }"),
        // Module đặt bằng `#[path]`.
        ("2021", "use crate::imp::api;\nuse api::x::Y;"),
        ("2021", "mod k { pub(crate) use crate::api; }\nuse k::api::x::Y;"),
        ("2021", "pub mod api { pub use crate::api::*; }\nuse api::x::Y;"),
        // `api-rs` gọi là `api_rs`, không che module `api`.
        ("2021", "use super::*;\nuse api::x::Y;"),
        ("2021", "fn z() { use super::*; use api::x::Y; }"),
        ("2021", "use crate::prelude::*;\nuse api::x::Y;"),
    ] {
        let cargo = format!("[package]\nname = \"app\"\nedition = \"{edition}\"\n[dependencies]\napi-rs = \"1\"\n");
        let files = [
            ("Cargo.toml", cargo.as_str()),
            ("src/lib.rs", "mod a; mod api; mod prelude; mod all; mod all2;\n#[path = \"unix.rs\"] mod imp;\n"),
            ("src/prelude.rs", "pub(crate) use crate::api;\n"),
            ("src/unix.rs", "pub(crate) use crate::api;\n"),
            // Hai glob vòng qua nhau.
            ("src/all.rs", "pub(crate) use crate::all2::*;\n"),
            ("src/all2.rs", "pub(crate) use crate::all::*;\npub(crate) use crate::*;\n"),
            ("src/a.rs", a),
            ("src/api/mod.rs", "pub mod x;\n"),
            ("src/api/x.rs", "pub struct Y;\n"),
        ];
        assert_eq!(vi_pham("rust-qua-ten", &files, law).len(), 1, "{edition} {a}");
    }
}

/// `mod fill; use fill::fill;`: module và hàm cùng tên. Cả hai đều có, không phải
/// hai nhánh `cfg`.
#[test]
fn rust_module_va_ham_cung_ten() {
    let law = "component Root at src/lib.rs, tests/t.rs @human #accepted\n\
               component Fill at src/fill.rs, tests/fill.rs @human #accepted\n\
               deny Root -> Fill @human #accepted\n";
    for gate in ["", "#[cfg(unix)] "] {
        let code = format!("{gate}mod fill;\n{gate}pub use fill::{{fill, refill}};\n");
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"),
            ("src/lib.rs", code.as_str()),
            ("src/fill.rs", "pub fn fill() {}\npub fn refill() {}\n"),
            ("tests/t.rs", code.as_str()),
            ("tests/fill.rs", "pub fn fill() {}\npub fn refill() {}\n"),
        ];
        let got = vi_pham("rust-module-va-ham", &files, law);
        for file in ["src/lib.rs", "tests/t.rs"] {
            assert!(got.iter().any(|v| v.0 == file && v.2 == 2), "{gate}{file}: {got:?}");
        }
    }
}

/// Không lần được tên trung gian (hai nhánh `cfg`, `#[path]`, macro, `include!`)
/// thì tra theo tên từ gốc crate, không im lặng.
#[test]
fn rust_ten_dut_giua_duong_tra_theo_ten() {
    let law = "component A at src/a.rs, src/os/** @human #accepted\n\
               component X at src/api/x.rs @human #accepted\n\
               external Api at api @human #accepted\n\
               deny A -> X, Api @human #accepted\n";
    const MOCK: &str = "mod api { pub mod x { pub struct Y; } }";
    const GEN: &str = "macro_rules! g { ($i:ident) => { pub use crate::$i; } }\n";
    const UNIX: &str = "#[cfg(unix)] #[path = \"os/unix.rs\"] mod imp;\n";
    // `(thêm vào lib.rs, a.rs, prelude.rs, os/unix.rs, số vi phạm)`.
    let mut cases: Vec<(&str, String, &str, &str, usize)> = Vec::new();
    // Một tên khai ở hai nhánh `cfg`.
    for (one, two) in [
        ("#[cfg(not(test))] use crate::api;", format!("#[cfg(test)] {MOCK}")),
        ("#[cfg(not(test))] use crate::api;", "#[cfg(test)] use crate::mock as api;".into()),
        ("#[cfg(not(feature = \"m\"))] use crate::api;", "#[cfg(feature = \"m\")] use foo as api;".into()),
    ] {
        cases.push(("", format!("{one}\n{two}\nuse api::x::Y;"), "", "", 1));
        cases.push(("", format!("{two}\n{one}\nuse api::x::Y;"), "", "", 1));
    }
    let through = "use crate::prelude::api;\nuse api::x::Y;";
    cases.extend([
        ("", through.into(), "#[cfg(not(test))] pub use crate::api;\n#[cfg(test)] pub mod api { pub mod x {} }", "", 1),
        (
            "#[cfg(a)] mod k { pub mod api {} }\n#[cfg(not(a))] mod k { pub use crate::api; }\n",
            "use crate::k::api;\nuse api::x::Y;".into(),
            "",
            "",
            1,
        ),
        // `#[path]`.
        (UNIX, String::new(), "", "use super::api;\nuse api::x::Y;", 1),
        (UNIX, String::new(), "", "use super::*;\nuse api::x::Y;", 1),
        (UNIX, through.into(), "pub use crate::imp::api;", "pub use crate::api;", 1),
        (UNIX, through.into(), "pub use crate::imp::*;", "pub use crate::api;", 1),
        (UNIX, "use crate::imp;\nuse imp::api;\nuse api::x::Y;".into(), "", "pub use crate::api;", 1),
        (UNIX, "use crate::imp::*;\nuse api::x::Y;".into(), "", "pub use crate::api;", 1),
        (UNIX, "use crate::imp::api;\nmod t { use super::api; use api::x::Y; }".into(), "", "pub use crate::api;", 1),
        // Macro và `include!`.
        (GEN, through.into(), "g! { api }", "", 1),
        ("", through.into(), "include!(\"names.in\");", "", 1),
        ("", "include!(\"names.in\");\nuse api::x::Y;".into(), "", "", 1),
        ("", "use foo::*;\ninclude!(\"names.in\");\nmod t { use super::api; use api::x::Y; }".into(), "", "", 1),
        ("", "use crate::prelude::*;\nuse api::x::Y;".into(), "include!(\"names.in\");", "", 1),
        // Đường vòng.
        ("", "use self::super::api;\nuse api::x::Y;".into(), "", "", 1),
        ("", "mod api { pub use crate::prelude::*; }\nuse api::x::Y;".into(), "pub use crate::api::*;", "", 1),
        ("", "fn z() { mod k { pub use crate::api; } use k::api; use api::x::Y; }".into(), "", "", 1),
        // Tên trung gian tới từ một glob.
        ("", "use crate::prelude::*;\nuse api::x::Y;".into(), "pub mod api { pub use crate::api::x; }", "", 1),
        ("", "use crate::prelude::*;\nuse api::x::Y;".into(), "mod i { pub use crate::*; }\npub use self::i::api;", "", 1),
        (GEN, "mod m { pub use crate::prelude::api; }\nuse m::*;\nuse api::x::Y;".into(), "g! { api }", "", 1),
        ("", "use crate::prelude::*;\nuse api::x::Y;".into(), "pub mod api { pub mod x { pub struct Y; } }", "", 0),
        // Lần được, và không phải `src/api`.
        ("", format!("{MOCK}\nuse api::x::Y;"), "", "", 0),
        ("", format!("{MOCK}\nmod t {{ use super::api; use api::x::Y; }}"), "", "", 0),
        ("", through.into(), "pub mod api { pub mod x { pub struct Y; } }", "", 0),
    ]);
    let mut wrong = Vec::new();
    for (lib, a, prelude, unix, n) in &cases {
        for dep in ["", "api-rs = \"1\"\n"] {
            let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nfoo = \"1\"\n{dep}");
            let lib = format!("{lib}pub mod api; mod a; mod prelude;\n#[cfg(test)] mod mock;\n");
            let files = [
                ("Cargo.toml", cargo.as_str()),
                ("src/lib.rs", lib.as_str()),
                ("src/a.rs", a.as_str()),
                ("src/prelude.rs", prelude),
                ("src/os/unix.rs", unix),
                ("src/mock.rs", "pub mod x { pub struct Y; }\n"),
                ("src/api/mod.rs", "pub mod x;\n"),
                ("src/api/x.rs", "pub struct Y;\n"),
            ];
            let got = vi_pham("rust-dut-giua-duong", &files, law);
            if got.len() != *n || got.iter().any(|v| v.1 != "X") {
                wrong.push(format!("{dep}{a} | {prelude} | {unix}: {got:?}, cần {n}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Tên đi qua nhiều câu `use` trong cùng file: đích ở câu cuối vẫn được báo, và
/// chỉ một lần.
#[test]
fn rust_nhieu_cau_use_noi_nhau() {
    let law = "component A at src/a.rs, src/os/** @human #accepted\n\
               component X at src/net/http/x.rs @human #accepted\n\
               deny A -> X @human #accepted\n";
    let mut wrong = Vec::new();
    for (a, unix) in [
        ("use crate::net;\nLAST", ""),
        ("use crate::net;\nmod t { use super::net;\nLAST }", ""),
        ("use crate::net;\n#[cfg(test)]\nmod tests { use super::net;\nLAST }", ""),
        ("use crate::net;\nmod t { use super::*;\nLAST }", ""),
        ("use crate::pre::net;\nLAST", ""),
        ("use crate::pre::net;\nfn z() { LAST }", ""),
        ("use crate::pre;\nuse pre::net;\nLAST", ""),
        ("use crate::pre::*;\nLAST", ""),
        ("use crate::pre::net::{self as n, http};\nuse http::x::Y;", ""),
        ("mod net { pub use crate::net::*; }\nLAST", ""),
        ("#[cfg(unix)] use crate::net;\n#[cfg(unix)] use net::http;\n#[cfg(unix)] use http::x::Y;", ""),
        ("#[cfg(not(test))] use crate::net;\n#[cfg(test)] use crate::mock::net;\nLAST", ""),
        ("", "use super::net;\nLAST"),
        ("use crate::imp::net;\nLAST", "pub use crate::net;"),
        // `net` trong `use net::http;` là tên ở nơi câu đó đứng, không phải ở chỗ dùng.
        ("use crate::net;\nuse net::http;\npub fn f() { use std::net; use http::x::Y; }", ""),
        ("use crate::net;\nuse net::http as web;\npub fn f() { use std::net; use web::x::Y; }", ""),
        ("use crate::net;\nuse net::http;\n#[cfg(test)]\nmod tests { use super::*; use std::net; use http::x::Y; }", ""),
        ("use crate::net;\nuse net::http;\nmod t { use super::*; mod net { pub fn fake() {} } use http::x::Y; }", ""),
        ("use crate::net;\nuse net::http;\nfn z() { use crate::mock::net; use http::x::Y; }", ""),
        ("use crate::pre::*;\nuse net::http;\nfn z() { use std::net; use http::x::Y; }", ""),
        // `made` không cho biết `net` là gì: tra `net::http`, không dừng ở `made.rs`.
        ("use crate::made;\nuse made::net;\nLAST", ""),
        ("use crate::made;\nuse made::net;\nmod t { use super::*;\nLAST }", ""),
    ] {
        for dep in ["", "[dependencies]\nhttp = \"1\"\n"] {
            let (a, unix) = (a.replace("LAST", "use net::http; use http::x::Y;"), unix.replace("LAST", "use net::http; use http::x::Y;"));
            let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n{dep}");
            let files = [
                ("Cargo.toml", cargo.as_str()),
                ("src/lib.rs", "pub mod net; mod a; mod pre; mod made;\n#[cfg(test)] mod mock;\n#[cfg(unix)] #[path = \"os/unix.rs\"] mod imp;\n"),
                ("src/a.rs", a.as_str()),
                ("src/pre.rs", "pub use crate::net;\n"),
                ("src/made.rs", "outside::reexport!{net}\n"),
                ("src/os/unix.rs", unix.as_str()),
                ("src/mock.rs", "pub mod net { pub mod http { pub mod x { pub struct Y; } } }\n"),
                ("src/net/mod.rs", "pub mod http;\n"),
                ("src/net/http/mod.rs", "pub mod x;\n"),
                ("src/net/http/x.rs", "pub struct Y;\n"),
            ];
            let got = vi_pham("rust-use-noi-nhau", &files, law);
            if got.len() != 1 {
                wrong.push(format!("{dep}{a} | {unix}: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Một tên khai ở nhiều nhánh `cfg`: mỗi nhánh là một phụ thuộc, dù viết theo thứ
/// tự nào, và mỗi dòng chỉ báo một lần.
#[test]
fn rust_mot_ten_hai_nhanh_cfg() {
    const TWO: &str = "#[cfg(unix)] pub use crate::net::x;\n#[cfg(windows)] pub use crate::mock::x;\n\
                       #[cfg(unix)] pub mod m { pub use crate::net::*; }\n#[cfg(windows)] pub use crate::mock as m;\n";
    let law = "component A at src/a.rs @human #accepted\n\
               component X at src/net/x.rs @human #accepted\n\
               deny A -> X @human #accepted\n";
    let arms = [
        "#[cfg(unix)] pub use crate::net as k; #[cfg(windows)] pub use ::winapi as k;",
        "#[cfg(windows)] pub use ::winapi as k; #[cfg(unix)] pub use crate::net as k;",
        "#[cfg(not(test))] pub use crate::net as k; #[cfg(test)] pub use crate::mock as k;",
        "#[cfg(test)] pub use crate::mock as k; #[cfg(not(test))] pub use crate::net as k;",
        "#[cfg(a)] pub use crate::net as k; #[cfg(b)] pub use crate::mock as k; #[cfg(c)] pub use ::winapi as k;",
        "cfg_if::cfg_if! { if #[cfg(windows)] { pub use winapi as k; } else { pub use crate::net as k; } }",
    ];
    // `(a.rs, các dòng bị báo)`; tên `k` khai ở chính file, ở module khác, ở gốc.
    let cases = [
        ("ARMS\nfn f() { k::x::Y; }", vec![2]),
        ("ARMS\nuse k::x::Y;", vec![2]),
        ("ARMS\nuse k::x;\nuse x::Y;", vec![2, 3]),
        ("ARMS\nfn f() { use k::x::Y; }", vec![2]),
        ("ARMS\nmod t { use super::k; use k::x::Y; }", vec![2]),
        ("ARMS\nmod t { use super::*; fn f() { k::x::Y; } }", vec![2]),
        ("use crate::pre::k;\nuse k::x::Y;", vec![2]),
        ("use crate::pre::k;\nfn f() { k::x::Y; }", vec![2]),
        ("use crate::pre::*;\nfn f() { k::x::Y; }", vec![2]),
        ("use crate::k;\nuse k::x::Y;", vec![2]),
        ("use crate::Y;", vec![1]),
        ("ARMS\npub use k as j;\nmod t { use super::j; use j::x::Y; }", vec![3]),
        ("ARMS\n#[cfg(a)] use k as j; #[cfg(not(a))] use crate::mock as j;\nfn f() { use j::x::*; }", vec![3]),
        // Một nhánh trỏ tới tên trung gian ở file khác.
        ("#[cfg(a)] use crate::pre::one as j;\n#[cfg(not(a))] use crate::mock as j;\nuse j::x::Y;", vec![3]),
        ("#[cfg(not(a))] use crate::mock as j;\n#[cfg(a)] use crate::pre::k as j;\nfn f() { use j::x::*; }", vec![3]),
        // Tên nhiều nhánh nằm sau một glob, đứng một mình, hay một nhánh là `mod` viết lồng.
        ("use crate::glob::k;\nuse k::x::Y;", vec![2]),
        ("use crate::two::x;\nuse x::*;", vec![2]),
        ("use crate::two::x;\nuse x as j;\nuse j::Y;", vec![2, 3]),
        ("use crate::two::m;\nuse m::x::Y;", vec![2]),
        // `sys` lại chia nhánh lần nữa.
        ("use crate::sys::unix;\nuse unix::m;\nuse m::x::Y;", vec![3]),
    ];
    let mut wrong = Vec::new();
    for arm in arms {
        for (a, lines) in &cases {
            let item = "#[cfg(windows)] pub use ::winapi::Y; #[cfg(unix)] pub use net::x::Y;";
            let lib = format!("mod a; mod pre; mod glob; mod two; mod sys; mod nix; mod mock; pub mod net;\n{arm}\n{item}\n");
            let (a, pre) = (a.replace("ARMS", arm), format!("{arm}\npub use crate::net as one;\n"));
            let files = [
                ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nwinapi = \"1\"\n"),
                ("src/lib.rs", lib.as_str()),
                ("src/a.rs", a.as_str()),
                ("src/pre.rs", pre.as_str()),
                ("src/sys.rs", "#[cfg(windows)] pub use ::winapi as unix;\n#[cfg(unix)] pub use crate::nix as unix;\n"),
                ("src/nix.rs", "#[cfg(linux)] pub use crate::net as m;\n#[cfg(macos)] pub use crate::mock as m;\n"),
                ("src/mock.rs", "pub mod x { pub struct Y; }\n"),
                ("src/glob.rs", "pub use crate::pre::*;\n"),
                ("src/two.rs", TWO),
                ("src/net/mod.rs", "pub mod x;\n"),
                ("src/net/x.rs", "pub struct Y;\n"),
            ];
            let got: Vec<usize> = vi_pham("rust-hai-nhanh", &files, law).into_iter().map(|(_, _, line)| line).collect();
            if got != *lines {
                wrong.push(format!("{arm} | {a}: {got:?}, cần {lines:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Đích ở nhánh `cfg` khác chỉ được thêm vào: không làm treo, không lấy mất vi phạm
/// ở file khác, không lặp hay nuốt vi phạm trên cùng dòng.
#[test]
fn rust_nhanh_cfg_khac_khong_dung_toi_dich_chinh() {
    const CARGO: &str = "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\napi = \"1\"\n";
    let run = |files: &[(&str, &str)]| -> Vec<(String, usize)> {
        let law = "component A at src/a.rs, src/b.rs @human #accepted\n\
                   component X at src/x.rs, src/net/x.rs, src/core2/net/x.rs @human #accepted\n\
                   deny A -> X @human #accepted\n";
        let files: Vec<_> = [("Cargo.toml", CARGO)].iter().chain(files).copied().collect();
        vi_pham("rust-nhanh-khac", &files, law).into_iter().map(|(file, _, line)| (file, line)).collect()
    };
    let at = |lines: &[(&str, usize)]| -> Vec<(String, usize)> { lines.iter().map(|(f, l)| (f.to_string(), *l)).collect() };

    let mut wrong = Vec::new();
    let mut expect = |case: &str, found: Vec<(String, usize)>, want: Vec<(String, usize)>| {
        if found != want {
            wrong.push(format!("{case}: {found:?}, cần {want:?}"));
        }
    };

    // `mod sync` cạnh `pub use … as sync`: rẽ mãi một chỗ thì hết ngân sách cho `b.rs`.
    let found = run(&[
        ("src/lib.rs", "mod a; mod b; mod shim; mod prelude; mod core2; mod alt;"),
        ("src/shim/mod.rs", "#[cfg(not(loom))] pub mod sync;\n#[cfg(loom)] pub use crate::alt::sync;\n"),
        ("src/shim/sync.rs", "pub mod x { pub struct Y; }"),
        ("src/alt.rs", "pub mod sync { pub mod x { pub struct Y; } }"),
        ("src/a.rs", "use crate::shim::sync;\nuse sync::x::Y;\n"),
        ("src/prelude.rs", "pub use crate::core2::*;"),
        ("src/core2/mod.rs", "pub mod net;"),
        ("src/core2/net/mod.rs", "pub mod x;"),
        ("src/core2/net/x.rs", "pub struct Y;"),
        ("src/b.rs", "use crate::prelude::net;\nuse net::x::Y;\n"),
    ]);
    expect("`mod` cạnh `use`", found, at(&[("src/b.rs", 2)]));

    // Đường dẫn của một nhánh mở đầu bằng chính tên đó.
    let found = run(&[
        ("src/lib.rs", "extern crate alloc; mod a; mod compat; mod x;"),
        ("src/compat.rs", "#[cfg(not(std))] pub use alloc::alloc;\n#[cfg(std)] pub use std::alloc;\n"),
        ("src/a.rs", "use crate::compat::alloc;\nuse alloc::Layout;\nuse crate::x::Y;\n"),
        ("src/x.rs", "pub struct Y;"),
    ]);
    expect("tự nhắc tên", found, at(&[("src/a.rs", 3)]));

    // Re-export tự nhắc tên của nó thì đường dẫn dài thêm ở mỗi bước.
    let found = run(&[
        ("src/lib.rs", "mod a; mod pre; mod x; mod net;"),
        ("src/pre.rs", "#[cfg(unix)] pub use crate::x as k;\n#[cfg(windows)] pub use crate::net::x as k;\npub use j::sys::j;\n"),
        ("src/a.rs", "use crate::pre::k;\nuse crate::pre::j;\nuse j::q::Y;\nuse k::Y as Z;\n"),
        ("src/net/mod.rs", "pub mod x;"),
        ("src/net/x.rs", "pub struct Y;"),
        ("src/x.rs", "pub struct Y;"),
    ]);
    expect("đường dẫn dài thêm mãi", found, at(&[("src/a.rs", 4)]));

    // Trong cùng file: `alloc` không được thay vào chính nó hết lần này tới lần khác.
    let src = "#[cfg(a)] pub mod alloc;\n#[cfg(b)] pub use alloc::x::{alloc, io};\nuse alloc::Layout;\n";
    let scan = arch_core::scan::Lang::Rust.scan_file("src/lib.rs", src, &Default::default(), &[]);
    let longest = scan.imports.iter().map(|i| i.spec.matches("alloc").count()).max();
    expect("tự thay vào chính nó", Vec::new(), if longest <= Some(2) { Vec::new() } else { at(&[("src/lib.rs", 3)]) });

    // Hai nhánh cùng dẫn tới một component: báo một lần, như khi chỉ có một nhánh.
    let found = run(&[
        ("src/lib.rs", "mod a; mod x; mod net;\n#[cfg(unix)] use x as sys;\n#[cfg(windows)] use net::x as sys;\n"),
        ("src/a.rs", "use crate::sys;\nuse sys::Y;\n"),
        ("src/net/mod.rs", "pub mod x;"),
        ("src/net/x.rs", "pub struct Y;"),
        ("src/x.rs", "pub struct Y;"),
    ]);
    expect("cùng component", found, at(&[("src/a.rs", 1), ("src/a.rs", 2)]));

    // Dòng dưới viết thẳng đúng đường dẫn mà một nhánh ở dòng trên dẫn tới.
    let found = run(&[
        ("src/lib.rs", "mod a; mod net; mod win;"),
        ("src/a.rs", "#[cfg(unix)] use crate::net;\n#[cfg(windows)] use crate::win as net;\nuse net::x::Y;\nfn b(_: crate::net::x::Y) {}\n"),
        ("src/net/mod.rs", "pub mod x;"),
        ("src/net/x.rs", "pub struct Y;"),
        ("src/win/mod.rs", "pub mod x;"),
        ("src/win/x.rs", "pub struct Y;"),
    ]);
    expect("viết thẳng ở dòng dưới", found, at(&[("src/a.rs", 3), ("src/a.rs", 4)]));

    // Không có tên nhiều nhánh nào: hai lời gọi trên một dòng vẫn là hai vi phạm.
    let found = run(&[
        ("src/lib.rs", "mod a; mod x;"),
        ("src/a.rs", "#[cfg(test)] use crate::x::*;\npub fn g() -> u8 { api::f(api::h()) }\n"),
        ("src/x.rs", "pub mod api { pub fn f(_: u8) -> u8 { 0 } pub fn h() -> u8 { 0 } }"),
    ]);
    expect("không có nhánh", found, at(&[("src/a.rs", 1), ("src/a.rs", 2), ("src/a.rs", 2)]));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Module `src/redis` cùng tên với crate `redis`: tên trong phạm vi là module thì
/// mọi đường dẫn đi qua nó là module, kể cả khi không lần được tới nơi.
#[test]
fn rust_module_trung_ten_crate() {
    let law = "component A at src/a.rs, src/os/** @human #accepted\n\
               component R at src/redis/x.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> R, Redis @human #accepted\n";
    const LAST: &str = "use redis::x::Y;";
    let mut wrong = Vec::new();
    // `(thêm vào lib.rs, a.rs, pre.rs, os/unix.rs, đích)`; luật báo ở dòng cuối.
    for (lib, a, pre, unix, want) in [
        ("", "use crate::redis;\nuse redis::x;\nuse x::Y;", "", "", "R"),
        ("", "mod t { use crate::redis; use redis::x;\nuse x::Y; }", "", "", "R"),
        ("", "fn z() { use crate::redis; use redis::x;\nuse x::Y; }", "", "", "R"),
        ("", "use crate::redis;\nmod t { use super::redis; use redis::x;\nuse x::Y; }", "", "", "R"),
        ("", "#[cfg(not(test))] use crate::redis;\n#[cfg(test)] mod redis { pub mod x { pub struct Y; } }\n{LAST}", "", "", "R"),
        ("", "#[cfg(test)] use crate::mock::redis;\n#[cfg(not(test))] use crate::redis;\n{LAST}", "", "", "R"),
        ("", "use crate::pre::redis;\n{LAST}", "#[cfg(not(test))] pub use crate::redis;\n#[cfg(test)] pub use crate::mock::redis;", "", "R"),
        ("", "use crate::imp::redis;\n{LAST}", "", "pub use crate::redis;", "R"),
        ("", "", "", "use super::redis;\n{LAST}", "R"),
        ("macro_rules! g { ($i:ident) => { pub use crate::$i; } }\n", "use crate::pre::redis;\n{LAST}", "g! { redis }", "", "R"),
        // Tên trong `pre` là crate.
        ("pub mod k { pub use ::redis; }\n", "use crate::k::redis;\n{LAST}", "", "", "Redis"),
        ("", "use crate::pre::redis;\n{LAST}", "pub fn redis() {}", "", "Redis"),
        ("", "{LAST}", "", "", "Redis"),
    ] {
        let fill = |s: &str| s.replace("{LAST}", LAST);
        let (a, unix) = (fill(a), fill(unix));
        let lib = format!("{lib}pub mod redis; mod a; mod pre;\n#[cfg(test)] mod mock;\n#[cfg(unix)] #[path = \"os/unix.rs\"] mod imp;\n");
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nredis = \"1\"\n"),
            ("src/lib.rs", lib.as_str()),
            ("src/a.rs", a.as_str()),
            ("src/pre.rs", pre),
            ("src/os/unix.rs", unix.as_str()),
            ("src/mock.rs", "pub mod redis { pub mod x { pub struct Y; } }\n"),
            ("src/redis/mod.rs", "pub mod x;\n"),
            ("src/redis/x.rs", "pub struct Y;\n"),
        ];
        let (file, code) = if a.is_empty() { ("src/os/unix.rs", &unix) } else { ("src/a.rs", &a) };
        let last = code.lines().count();
        let got = vi_pham("rust-trung-ten-crate", &files, law);
        let here: Vec<_> = got.iter().filter(|v| v.0 == file && v.2 == last).collect();
        if here.is_empty() || here.iter().any(|v| v.1 != want) {
            wrong.push(format!("{code} | {pre}: {got:?}, cần {want} ở dòng {last}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `md-5` gọi là `md5`: file `src/md5.rs` không che nó, trừ khi một glob thật sự
/// đưa module đó vào.
#[test]
fn rust_crate_gan_ten_va_glob() {
    let law = "component A at src/a.rs @human #accepted\n\
               component F at src/md5.rs @human #accepted\n\
               external Md at md5 @human #accepted\n\
               deny A -> Md, F @human #accepted\n";
    for (a, want) in [
        ("use md5::Md5;", "Md"),
        ("use md5::*;", "Md"),
        ("use foo::*;\nuse md5::Md5;", "Md"),
        ("use crate::net::*;\nuse md5::Md5;", "Md"),
        ("use super::*;\nuse md5::Md5;", "F"),
        ("use crate::X;", "Md"),
    ] {
        let lib = if want == "F" { "mod a; mod net; mod md5;\n" } else { "mod a; mod net;\npub use md5::X;\n" };
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nmd-5 = \"1\"\nfoo = \"1\"\n"),
            ("src/lib.rs", lib),
            ("src/a.rs", a),
            ("src/net.rs", "pub struct N;\n"),
            ("src/md5.rs", "pub struct Md5;\n"),
        ];
        let got = vi_pham("rust-gan-ten-glob", &files, law);
        assert!(!got.is_empty() && got.iter().all(|v| v.1 == want), "{a}: {got:?}");
    }
}

/// Module gom rất nhiều glob: glob cuối vẫn được xét, và nhiều đường dẫn đi qua
/// nó không làm chậm theo bình phương.
#[test]
fn rust_module_gom_nhieu_glob() {
    let law = "component A at src/a.rs @human #accepted\n\
               component X at src/api/x.rs @human #accepted\n\
               deny A -> X @human #accepted\n";
    let globs = |n: usize| (0..n).map(|i| format!("pub use crate::g{i}::*;")).collect::<String>();
    let run = |a: &str| {
        let files = [
            ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"),
            ("src/lib.rs", "mod a; mod api;\n"),
            ("src/a.rs", a),
            ("src/api/mod.rs", "pub mod x;\n"),
            ("src/api/x.rs", "pub struct Y;\n"),
        ];
        vi_pham("rust-nhieu-glob", &files, law).len()
    };
    assert_eq!(run(&format!("mod k {{ {} pub use crate::api::*; }}\nuse k::x::Y;", globs(100))), 1);
    let calls: String = (0..8_000).map(|i| format!("q::x{i}::f();")).collect();
    let started = std::time::Instant::now();
    assert_eq!(run(&format!("mod k {{ {} }}\nuse k as q;\nfn z() {{ {calls} }}", globs(8_000))), 0);
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

/// `kit = { package = "other-kit", path = "../kit" }` là crate trong repo; không có
/// `path` thì là bản trên crates.io.
#[test]
fn rust_crate_anh_em_doi_ten() {
    let law = "component App at app/src/** @human #accepted\n\
               component Kit at kit/src/** @human #accepted\n\
               deny App -> Kit @human #accepted\n";
    for (dep, code, n) in [
        ("k = { package = \"other-kit\", path = \"../kit\" }", "use k::net::X;", 1),
        ("k = { path = \"../kit\", package = \"other-kit\" }", "fn z() { k::net::x(); }", 1),
        ("k = { package = \"other-kit\", version = \"1\" }", "use k::net::X;", 0),
    ] {
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\n{dep}\n");
        let files = [
            ("app/Cargo.toml", cargo.as_str()),
            ("app/src/lib.rs", code),
            ("kit/Cargo.toml", "[package]\nname = \"other-kit\"\nedition = \"2021\"\n"),
            ("kit/src/lib.rs", "pub mod net;\n"),
            ("kit/src/net.rs", "pub struct X;\n"),
        ];
        assert_eq!(vi_pham("rust-anh-em-doi-ten", &files, law).len(), n, "{dep} {code}");
    }
}

/// Edition 2015: `use redis::X` khi gốc crate có tên `redis`.
#[test]
fn rust_2015_ten_o_goc() {
    let law = "component All at src/** @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny All -> Redis @human #accepted\n";
    let mut wrong = Vec::new();
    for (lib, a, n) in [
        ("mod redis { pub struct X; }", "use redis::X;", 0),
        ("mod m { pub mod redis {} }\nuse m::redis;", "use redis::X;", 0),
        ("macro_rules! g { ($n:ident) => { mod $n {} } }\ng! { redis }", "use redis::X;", 0),
        ("mod redis { pub struct X; }\nuse redis::X;", "", 0),
        ("extern crate redis;", "use redis::X;", 2),
        ("extern crate redis as r;", "use r::X;", 2),
        ("", "use redis::X;", 1),
        ("#[cfg(test)] mod redis {}", "extern crate redis;", 1),
        ("extern crate redis as redis_crate;\nmod redis {}", "use redis::X;", 1),
        ("cfg_if! { if #[cfg(x)] { extern crate redis; } else { mod redis {} } }", "use redis::X;", 2),
        ("cfg_if! { if #[cfg(x)] { extern crate redis; } else if #[cfg(y)] { mod redis {} } else { mod redis {} } }", "use redis::X;", 2),
    ] {
        let lib = format!("{lib}\nmod a;\n");
        let files = [("Cargo.toml", "[package]\nname = \"app\"\n[dependencies]\nredis = \"1\"\n"), ("src/lib.rs", lib.as_str()), ("src/a.rs", a)];
        let got = vi_pham("rust-2015-goc", &files, law);
        if got.len() != n {
            wrong.push(format!("{lib}{a}: {got:?}, cần {n}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Mã đối kháng: nhiều nhánh, nhiều lời gọi, nhiều bản khai trùng tên.
#[test]
fn rust_khai_trien_macro_khong_treo() {
    let law = "component A at src/a.rs @human #accepted\n";
    let tail = "\nfn z() { redis::x(); }\n";
    let nested = format!("macro_rules! g {{ () => {{ {} }} }}\n{}", "a! { x } ".repeat(6_000), "g!();\n".repeat(5));
    let arms = format!("macro_rules! g {{ {} }}\n{}", "($i:item) => {};".repeat(5_000), format!("g! {{ {} }}\n", "x ".repeat(4_000)).repeat(30));
    let wide = format!("macro_rules! g {{ () => {{ {} }} }}\n{}", "fn f() {} ".repeat(5_000), "g!();\n".repeat(5_000));
    let same = format!("{}{}", "macro_rules! g { () => {} }\n".repeat(5_000), "g!();\n".repeat(500));
    let used = format!("{}fn y() {{ {} }}", "h! { aaa bbb }\n".repeat(5_000), (0..5_000).map(|i| format!("m{i}::x();")).collect::<String>());
    let args = "a ".repeat(4_000);
    let copies = format!("macro_rules! g {{ ($( ( $($b:tt)* ) )*) => {{ $( $( {} )* )* }} }}\ng! {{ ({args}) }}", "$b ".repeat(20_000));
    let empty = format!("macro_rules! g {{ ($( a $( {} )* )*) => {{}} }}\n{}", "T ".repeat(50_000), format!("g! {{ {args} }}\n").repeat(10));
    let long = (0..4_000).map(|i| format!("{}{i:04}::x();", "abcdefghij".repeat(6))).collect::<String>();
    let globs = (0..60).map(|i| format!("mod q{i} {{ h! {{ zzz yyy }} }}\nuse q{i}::*;\n")).collect::<String>();
    let names = format!("{globs}fn y() {{ {long} }}");
    let hidden = format!("mod t {{ {} }}\n{}", "macro_rules! g { () => {} }\n".repeat(10_000), "g!();\n".repeat(30_000));
    let text = format!(
        "macro_rules! g {{ ($a:literal $($n:ident)*) => {{ $( #[cfg(feature = $a)] mod $n {{}} )* }} }}\n{}",
        format!("g! {{ \"{}\" {} }}\n", "x".repeat(100_000), "q ".repeat(4_000)).repeat(20)
    );
    // Mỗi tầng sinh một `mod` gọi lại chính nó: chia ngân sách không khéo thì nhân đôi mãi.
    let double = "macro_rules! g { ($($b:tt)*) => { mod a { g! { $($b)* } } g! { $($b)* } } }\ng! { x }\n".to_string();
    let t = testclock::Clock::start();
    for a in [nested, arms, wide, same, used, copies, empty, names, hidden, text, double] {
        let a = format!("{a}{tail}");
        let files = [("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n"), ("src/lib.rs", "mod a;\n"), ("src/a.rs", a.as_str())];
        vi_pham("rust-macro-treo", &files, law);
    }
    assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
}

/// Gốc crate gom hàng trăm module, module nào cũng `pub use crate::*`: khi chưa biết tên nào
/// ở module nào thì hỏi một tên là hỏi mọi module.
#[test]
fn rust_module_glob_lan_nhau_khong_treo() {
    let n = 460;
    let mut files = vec![("Cargo.toml".to_string(), "[package]\nname = \"app\"\nedition = \"2021\"\n".to_string())];
    let lib = (0..n).map(|i| format!("mod g{i};\n#[cfg(c{i})] pub use g{i}::*;\n")).collect::<String>();
    files.push(("src/lib.rs".into(), format!("mod a;\n{lib}")));
    files.push(("src/a.rs".into(), (0..n).step_by(10).map(|i| format!("use crate::X{i};\n")).collect()));
    files.extend((0..n).map(|i| (format!("src/g{i}.rs"), format!("pub use crate::*;\npub struct X{i};\n"))));
    let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
    let law = "component A at src/a.rs @human #accepted\n\
               component G at src/g*.rs @human #accepted\n\
               deny A -> G @human #accepted\n";
    let t = testclock::Clock::start();
    assert_eq!(vi_pham("rust-glob-lan-nhau", &files, law).len(), n / 10);
    assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
}

/// Mock chỉ có khi thử nghiệm thì không che crate thật: cả hai là phụ thuộc.
/// Điều kiện khác (`feature = "redis"`) thì chỗ dùng cũng nằm sau điều kiện đó.
#[test]
fn rust_ten_chi_co_khi_thu_nghiem_khong_che_crate() {
    let law = "component A at src/a.rs @human #accepted\n\
               component M at src/mock/redis.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> M, Redis @human #accepted\n";
    let mut wrong = Vec::new();
    for (m, crate_too, mock_too) in [
        ("#[cfg(test)] use crate::mock::redis;", true, true),
        ("#[cfg(test)]\nuse crate::mock::*;", true, true),
        ("#[cfg(any(test, feature = \"x\"))] #[allow(a)] pub(crate) use crate::mock::*;", true, true),
        ("#[cfg(feature = \"mocks\")] pub use crate::mock::redis;", true, true),
        ("#[cfg(test)] mod redis {}", true, false),
        // Tên gần giống gói đã khai (`md-5` cho `md5`) cũng là crate.
        ("#[cfg(test)] use crate::mock::redis;\n// re-dis", true, true),
        ("#[cfg(test)] use crate::mock::*;\n// re-dis", true, true),
        ("cfg_if! { if #[cfg(test)] { mod redis {} } }", true, false),
        ("#[cfg(test)] use crate::mock::redis;\nuse crate::mock::redis;", false, true),
        ("use crate::mock::redis;\n#[cfg(test)] use crate::mock::redis;", false, true),
        ("#[cfg(not(test))] use crate::mock::redis;", false, true),
        ("#[cfg(feature = \"redis\")] use crate::mock::*;", false, true),
        ("#[test] use crate::mock::redis;", false, true),
        // Theo từ, không theo chuỗi con.
        ("#[cfg(feature = \"latest\")] use crate::mock::redis;", false, true),
        ("#[cfg(feature = \"attestation\")] mod redis {}", false, false),
        ("#[cfg(feature = \"test-util\")] use crate::mock::redis;", true, true),
        // Chỗ thay cho crate khi không bật feature.
        ("#[cfg(not(feature = \"redis\"))] mod redis {}", true, false),
        ("use crate::mock::*;", false, true),
    ] {
        let a = format!("{m}\nfn z() {{ redis::x(); }}\n");
        let dep = if m.ends_with("re-dis") { "re-dis" } else { "redis" };
        let cargo = format!("[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\n{dep} = \"1\"\n");
        let files = [
            ("Cargo.toml", cargo.as_str()),
            ("src/lib.rs", "mod a; mod mock;\n"),
            ("src/a.rs", a.as_str()),
            ("src/mock.rs", "pub mod redis;\n"),
            ("src/mock/redis.rs", ""),
        ];
        let got: Vec<_> = vi_pham("rust-thu-nghiem", &files, law).into_iter().map(|v| v.1).collect();
        if (got.iter().any(|t| t == "Redis"), got.iter().any(|t| t == "M")) != (crate_too, mock_too) {
            wrong.push(format!("{m}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Cùng `net::g` viết ở hai module của một file là hai thứ khác nhau; viết hai
/// lần cho cùng một thứ thì báo một lần.
#[test]
fn rust_cung_duong_dan_o_hai_module() {
    let law = "component A at src/a.rs @human #accepted\n\
               component B at src/net.rs @human #accepted\n\
               external Log at log @human #accepted\n\
               deny A -> B, Log @human #accepted\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nnet = \"1\"\nlog = \"1\"\n"),
        ("src/lib.rs", "mod a; mod x; mod net;\n"),
        ("src/a.rs", "fn z() { net::g(); log::info!(); }\nmod t {\n    use crate::x::*;\n    fn y() { net::g(); log::info!(); }\n}\n"),
        ("src/x.rs", "pub use crate::net;\n"),
        ("src/net.rs", ""),
    ];
    assert_eq!(
        vi_pham("rust-hai-module", &files, law),
        [("src/a.rs".into(), "B".into(), 4), ("src/a.rs".into(), "Log".into(), 1)]
    );
}

/// Phần sau của file JS chưa đọc được thì `check` nói ra.
#[test]
fn ts_template_khong_dong_thi_canh_bao() {
    let law = "component A at src/a.ts @human #accepted\n";
    for (src, n) in [("const a = `x\nimport './b'\n", 1), ("const a = `x`\n", 0)] {
        assert_eq!(kiem("ts-chua-doc", &[("src/a.ts", src)], law).1.len(), n, "{src}");
    }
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
        // Không chắc thì cảnh báo, và chỉ khi có luật nhắc tới tên đó.
        let (got, unsure) = kiem("rust-glob-ngoai", &files, law);
        if (got.len(), unsure.len()) != (n, 2 - n) {
            wrong.push(format!("{dep}: {got:?} {unsure:?}, cần {n}"));
        }
        let (_, unsure) = kiem("rust-glob-ngoai", &files, "component A at src/a.rs @human #accepted\n");
        if !unsure.is_empty() {
            wrong.push(format!("{dep}: {unsure:?} dù không có luật"));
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
        ("macro_rules! g { () => { pub mod redis { pub fn x() {} } } }\ng!();", "", 0),
        ("macro_rules! g { () => { pub mod redis { pub fn x() {} } } }", "", 2),
        ("cfg_if! { if #[cfg(x)] { pub mod redis { pub fn x() {} } } }", "", 0),
        // Khai rồi thì không biết là module hay crate: cảnh báo.
        ("gen! { redis }", dep, 0),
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
        ("cfg_if! { if #[cfg(any(a, b))] { mod q {} } else { use crate::mock::*; } }", true, true),
        ("cfg_select! { unix => { use crate::mock::*; } }", true, true),
        ("cases! { one => { use crate::mock::*; } }", true, false),
        ("macro_rules! t { ($n:ident, $b:block) => { fn $n() $b } }\ncfg_if! { if #[cfg(a)] { use crate::mock::*; } }", true, true),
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
    let law = "component A at src/a.rs, src/m.rs, src/x.rs, src/y.rs, src/w.rs, src/p.rs, src/q.rs @human #accepted\n\
               component B at src/b.rs @human #accepted\n\
               component L at src/log.rs @human #accepted\n\
               component R at src/m/redis.rs @human #accepted\n\
               external Redis at redis @human #accepted\n\
               deny A -> B, L, R, Redis @human #accepted\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nlog = \"1\"\n"),
        (
            "src/lib.rs",
            "extern crate redis as r;\nmod a; mod b; mod c; mod m; mod x; mod log; mod p; mod q; mod real; mod y; mod w;\n\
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
        ("src/y.rs", "use r::X;\n"),
        ("src/w.rs", "use foo::*;\nuse r::X;\n"),
        ("src/real.rs", "pub use crate::b as store;\n"),
        ("src/p.rs", "use crate::other::*;\nfn z() {\n    store::g();\n}\n"),
        // `mod redis;` riêng tư của `m`: glob không đưa ra, nên đây là crate.
        ("src/q.rs", "use crate::m::*;\nfn z() {\n    redis::x();\n}\n"),
    ];
    let want = [("src/a.rs", "B", 4), ("src/m.rs", "R", 3), ("src/p.rs", "B", 3), ("src/q.rs", "Redis", 3), ("src/w.rs", "Redis", 2), ("src/x.rs", "Redis", 2), ("src/y.rs", "Redis", 1)];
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

/// `A` ở `a.rs`, `N` ở `net/`, crate ngoài `redis`; `A` không được dùng cả hai.
const SEVEN: &str = "component A at src/a.rs, src/a/** @human #accepted\n\
                     component N at src/net/** @human #accepted\n\
                     external Redis at redis @human #accepted\n\
                     deny A -> N, Redis @human #accepted\n";
const SEVEN_CARGO: &str = "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nredis = \"1\"\next = \"1\"\n";

/// Chạy từng ca trên khung chung; `(tên ca, file, các dòng bị báo ở A, số ⚠)`. File
/// trong ca thay file cùng tên của khung.
#[allow(clippy::type_complexity)]
fn bay_kieu(tag: &str, cases: &[(&str, &[(&str, &str)], &[usize], usize)]) {
    let mut wrong = Vec::new();
    for (name, files, lines, unsure) in cases {
        let mut all = vec![
            ("Cargo.toml", SEVEN_CARGO),
            ("src/lib.rs", "mod a; mod net; mod ok;\n"),
            ("src/net/mod.rs", "pub mod x;\n"),
            ("src/net/x.rs", "pub struct Y;\npub fn f() {}\npub const C: u8 = 1;\n"),
            ("src/ok.rs", "pub struct Y;\npub fn f() {}\n"),
        ];
        all.retain(|(file, _)| !files.iter().any(|(f, _)| f == file));
        all.extend_from_slice(files);
        let (found, unresolved) = kiem(tag, &all, SEVEN);
        let got: Vec<usize> = found.into_iter().map(|(_, _, line)| line).collect();
        if got != *lines || unresolved.len() != *unsure {
            wrong.push(format!("{name}: dòng {got:?}, cần {lines:?}; ⚠ {unresolved:?}, cần {unsure}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// `pub use self::net::x::*;` ở file gốc: `crate::Y` là thứ khai ở `net/x.rs`.
#[test]
fn rust_glob_o_goc_crate() {
    let root = "mod a; mod net; mod ok; pub use self::net::x::*;\n";
    bay_kieu(
        "rust-glob-goc",
        &[
            ("kiểu", &[("src/lib.rs", root), ("src/a.rs", "use crate::Y;\nfn g() { crate::Y::new(); }\n")], &[1, 2], 0),
            ("hàm", &[("src/lib.rs", root), ("src/a.rs", "use crate::Y;\nfn g() { crate::f(); }\n")], &[1, 2], 0),
            ("hằng", &[("src/lib.rs", root), ("src/a.rs", "use crate::C;\n")], &[1], 0),
            ("super", &[("src/lib.rs", root), ("src/a.rs", "use super::Y;\n")], &[1], 0),
            (
                "qua hai glob",
                &[
                    ("src/lib.rs", "mod a; mod net; pub use net::*;\n"),
                    ("src/net/mod.rs", "mod x; pub use x::*;\n"),
                    ("src/a.rs", "use crate::Y;\n"),
                ],
                &[1],
                0,
            ),
            (
                "glob đưa vào một module",
                &[("src/lib.rs", "mod a; mod net; pub use net::*;\n"), ("src/a.rs", "use crate::x::Y;\n")],
                &[1],
                0,
            ),
            (
                "glob đưa vào một tên nhập lại",
                &[
                    ("src/lib.rs", "mod a; mod net; mod pre; pub use pre::*;\n"),
                    ("src/pre.rs", "pub use crate::net::x::Y as Z;\n"),
                    ("src/a.rs", "use crate::Z;\n"),
                ],
                &[1],
                0,
            ),
            (
                "crate ngoài nhập lại qua glob",
                &[
                    ("src/lib.rs", "mod a; mod pre; pub use pre::*;\n"),
                    ("src/pre.rs", "pub use redis::Client;\n"),
                    ("src/a.rs", "use crate::Client;\n"),
                ],
                &[1],
                0,
            ),
            // `libc`: mỗi hệ điều hành một glob.
            (
                "hai glob theo cfg",
                &[
                    ("src/lib.rs", "mod a; mod net; mod ok;\n#[cfg(unix)] pub use ok::*;\n#[cfg(windows)] pub use net::x::*;\n"),
                    ("src/a.rs", "use crate::Y;\n"),
                ],
                &[1],
                0,
            ),
            (
                "hai glob trong cfg_if",
                &[
                    (
                        "src/lib.rs",
                        "mod a;\ncfg_if::cfg_if! { if #[cfg(windows)] { mod net; pub use net::x::*; } else { mod ok; pub use ok::*; } }\n",
                    ),
                    ("src/a.rs", "use crate::Y;\n"),
                ],
                &[1],
                0,
            ),
            // Khai thẳng ở gốc thì thắng glob.
            ("gốc khai", &[("src/lib.rs", "mod a; mod net; pub use net::x::*; pub struct Y;\n"), ("src/a.rs", "use crate::Y;\n")], &[], 0),
            ("gốc khai hàm", &[("src/lib.rs", "mod a; mod net; pub use net::x::*; pub fn f() {}\n"), ("src/a.rs", "use crate::f;\n")], &[], 0),
            ("gốc nhập", &[("src/lib.rs", "mod a; mod net; mod ok; pub use net::x::*; pub use ok::Y;\n"), ("src/a.rs", "use crate::Y;\n")], &[], 0),
            // Không tìm ra thì vẫn là file gốc, không thêm cảnh báo.
            ("không rõ", &[("src/lib.rs", root), ("src/a.rs", "use crate::Khac;\n")], &[], 0),
            (
                "tên riêng tư",
                &[("src/lib.rs", root), ("src/net/x.rs", "struct Y;\n"), ("src/a.rs", "use crate::Y;\n")],
                &[],
                0,
            ),
            (
                "hai glob vòng nhau",
                &[
                    ("src/lib.rs", "mod a; mod p; mod q; pub use p::*;\n"),
                    ("src/p.rs", "pub use crate::q::*;\n"),
                    ("src/q.rs", "pub use crate::p::*;\n"),
                    ("src/a.rs", "use crate::Y;\n"),
                ],
                &[],
                0,
            ),
        ],
    );
}

/// `#[path]` đặt module vào một file khác tên.
#[test]
fn rust_module_dat_bang_path() {
    let zed = "mod a; mod net; mod ok; #[path = \"net/x.rs\"] pub mod zed;\n";
    let two = "mod a; #[cfg(unix)] #[path = \"ok.rs\"] pub mod imp; #[cfg(windows)] #[path = \"net/x.rs\"] pub mod imp;\n";
    let owt = "mod a; #[cfg(windows)] #[path = \"net/x.rs\"] pub mod imp; #[cfg(unix)] #[path = \"ok.rs\"] pub mod imp;\n";
    let attr = "mod a; #[cfg_attr(unix, path = \"ok.rs\")] #[cfg_attr(windows, path = \"net/x.rs\")] pub mod imp;\n";
    let both = "use crate::imp::Y;\nfn g() { crate::imp::f(); }\nuse crate::imp;\n";
    bay_kieu(
        "rust-path",
        &[
            ("use", &[("src/lib.rs", zed), ("src/a.rs", "use crate::zed::Y;\n")], &[1], 0),
            ("thân", &[("src/lib.rs", zed), ("src/a.rs", "fn g() { crate::zed::f(); }\n")], &[1], 0),
            ("super", &[("src/lib.rs", zed), ("src/a.rs", "use super::zed;\nfn g() { zed::f(); }\n")], &[1], 0),
            ("glob", &[("src/lib.rs", zed), ("src/a.rs", "use crate::zed::*;\n")], &[1], 0),
            ("hai nhánh", &[("src/lib.rs", two), ("src/a.rs", both)], &[1, 2, 3], 0),
            ("hai nhánh, đổi thứ tự", &[("src/lib.rs", owt), ("src/a.rs", both)], &[1, 2, 3], 0),
            ("cfg_attr", &[("src/lib.rs", attr), ("src/a.rs", both)], &[1, 2, 3], 0),
            (
                "cfg_attr, còn lại là file cùng tên",
                &[
                    ("src/lib.rs", "mod a; #[cfg_attr(windows, path = \"net/x.rs\")] pub mod imp;\n"),
                    ("src/imp.rs", "pub struct Y;\n"),
                    ("src/a.rs", "use crate::imp::Y;\n"),
                ],
                &[1],
                0,
            ),
            // Tính từ thư mục của file viết nó, không phải thư mục module con.
            (
                "trong a.rs",
                &[("src/a.rs", "#[path = \"net/x.rs\"] mod z;\nuse z::Y;\nuse self::z::f;\n")],
                &[2, 3],
                0,
            ),
            (
                "trong mod viết lồng ở a.rs",
                &[("src/a.rs", "mod inl { #[path = \"../../net/x.rs\"] pub mod z; }\nuse self::inl::z::Y;\n")],
                &[2],
                0,
            ),
            (
                "trong mod viết lồng ở gốc",
                &[
                    ("src/lib.rs", "mod a; pub mod inl { #[path = \"../net/x.rs\"] pub mod z; }\n"),
                    ("src/a.rs", "use crate::inl::z::Y;\n"),
                ],
                &[1],
                0,
            ),
            // Module con của file đặt bằng `#[path]` nằm cùng thư mục với nó.
            (
                "module con",
                &[
                    ("src/lib.rs", "mod a; #[path = \"net/top.rs\"] pub mod zed;\n"),
                    ("src/net/top.rs", "pub mod x;\n"),
                    ("src/a.rs", "use crate::zed::x::Y;\n"),
                ],
                &[1],
                0,
            ),
            // `super` và `self` viết trong file đó.
            (
                "super trong file đặt bằng path",
                &[
                    ("src/lib.rs", "#[path = \"a/deep/imp.rs\"] mod imp; mod net; mod ok;\n"),
                    ("src/a/deep/imp.rs", "use super::net::x::Y;\nmod kid;\nuse self::kid::K;\n"),
                    ("src/a/deep/kid.rs", "pub struct K;\nuse super::super::net::x::Y;\n"),
                ],
                &[1, 2],
                0,
            ),
            (
                "super tới một item ở module cha",
                &[
                    ("src/lib.rs", "mod net;\n"),
                    ("src/net/mod.rs", "pub struct P; #[path = \"../a/imp.rs\"] mod imp;\n"),
                    ("src/a/imp.rs", "use super::P;\n"),
                ],
                &[1],
                0,
            ),
            // Tên thật của file không còn là đường dẫn module; và `#[path]` ra ngoài repo.
            (
                "ra ngoài repo",
                &[("src/lib.rs", "mod a; #[path = \"../../../../etc/x.rs\"] pub mod zed;\n"), ("src/a.rs", "use crate::zed::Y;\n")],
                &[],
                0,
            ),
            (
                "file không có",
                &[("src/lib.rs", "mod a; #[path = \"net/none.rs\"] pub mod zed;\n"), ("src/a.rs", "use crate::zed::Y;\n")],
                &[],
                0,
            ),
            (
                "chỗ khác cùng tên",
                &[
                    ("src/lib.rs", "mod a; #[path = \"ok.rs\"] pub mod net;\n"),
                    ("src/net.rs", "pub struct Y;\n"),
                    ("src/a.rs", "use crate::net::Y;\n"),
                ],
                &[],
                0,
            ),
        ],
    );
}

/// `mod k { pub use crate::net; }` viết lồng ở file gốc.
#[test]
fn rust_nhap_lai_trong_mod_viet_long() {
    let k = "mod a; mod net; mod ok; pub mod k { pub use crate::net; pub use crate::net::x::Y as Z; pub struct T; }\n";
    let g = "mod a; mod net; mod ok; pub mod k { pub use crate::net::*; pub mod j { pub use super::super::net::x; } }\n";
    bay_kieu(
        "rust-mod-long",
        &[
            ("thân", &[("src/lib.rs", k), ("src/a.rs", "fn g() { crate::k::net::x::f(); }\n")], &[1], 0),
            ("use", &[("src/lib.rs", k), ("src/a.rs", "use crate::k::net::x::Y;\n")], &[1], 0),
            ("super", &[("src/lib.rs", k), ("src/a.rs", "use super::k::net;\n")], &[1], 0),
            ("đổi tên", &[("src/lib.rs", k), ("src/a.rs", "use crate::k::Z;\n")], &[1], 0),
            ("glob", &[("src/lib.rs", g), ("src/a.rs", "use crate::k::x::Y;\n")], &[1], 0),
            ("hai tầng", &[("src/lib.rs", g), ("src/a.rs", "use crate::k::j::x::Y;\n")], &[1], 0),
            ("qua một use", &[("src/lib.rs", k), ("src/a.rs", "use crate::k;\nfn g() { k::net::x::f(); }\n")], &[2], 0),
            (
                "hai nhánh",
                &[
                    ("src/lib.rs", "mod a; mod net; mod ok; pub mod k { #[cfg(a)] pub use crate::ok as m; #[cfg(b)] pub use crate::net::x as m; }\n"),
                    ("src/a.rs", "use crate::k::m::Y;\n"),
                ],
                &[1],
                0,
            ),
            // Khai ngay trong `k` thì là file gốc.
            ("khai tại chỗ", &[("src/lib.rs", k), ("src/a.rs", "use crate::k::T;\nuse crate::k;\n")], &[], 0),
            (
                "vòng",
                &[("src/lib.rs", "mod a; pub mod k { pub use crate::k::*; pub use crate::k::q as p; pub use crate::k::p as q; }\n"),
                  ("src/a.rs", "use crate::k::p::Y;\nuse crate::k::z::Y;\n")],
                &[],
                0,
            ),
        ],
    );
}

/// Macro nhận `redis` rồi tự ghép thành `redis::open()`.
#[test]
fn rust_macro_ghep_duong_dan_tu_tham_so() {
    const G: &str = "macro_rules! g { ($n:ident) => { pub fn z() { $n::open(); } } }\n";
    const CALL: &str = "macro_rules! c { ($n:ident) => { $n::open() }; ($n:ident, $f:ident) => { $n::$f() } }\n";
    let case = |s: &str| format!("{G}{CALL}{s}");
    let own = [
        case("g! { redis }\n"),
        case("fn h() { c!(redis); }\n"),
        case("fn h() { let v = c!(redis, open); }\n"),
        case("use crate::net;\nmacro_rules! p { ($n:ident) => { $n::x::f() } }\nfn h() { p!(net); }\n"),
        case("use crate::ok as redis;\nfn h() { c!(redis); }\n"),
        case("mod redis { pub fn open() {} }\ng! { redis }\n"),
        case("fn h() { c!(serde); }\n"),
        "macro_rules! m { ($n:ident) => { mod $n { pub fn open() {} } pub fn z() { $n::open(); } } }\nm! { redis }\n".to_string(),
        "macro_rules! u { ($n:ident) => { use $n::Client; } }\nu! { redis }\n".to_string(),
        "macro_rules! u { ($n:ident) => { use $n::{Client, Cmd}; } }\nu! { redis }\n".to_string(),
        "macro_rules! i { ($n:ident) => { $n::open() } }\nmacro_rules! o { ($($t:tt)*) => { i!($($t)*) } }\nfn h() {\n o!(redis);\n}\n".to_string(),
        "macro_rules! w { ($($t:tt)*) => { $($t)* } }\nw! { fn h() { redis::open(); } }\n".to_string(),
        "macro_rules! s { ($n:ident) => { stringify!($n) } }\nfn h() { s!(redis); }\n".to_string(),
        "macro_rules! e { ($($n:ident),*) => { $( $n::open(); )* } }\nfn h() {\n e!(std,\n redis);\n}\n".to_string(),
    ];
    let wants: [&[usize]; 14] =
        [&[3], &[3], &[3], &[3, 5], &[], &[], &[], &[], &[2], &[2], &[4], &[2], &[], &[4]];
    let files: Vec<[(&str, &str); 1]> = own.iter().map(|a| [("src/a.rs", a.as_str())]).collect();
    let names: Vec<String> = (1..=own.len()).map(|i| format!("ca {i}")).collect();
    let mut cases = Vec::new();
    for ((name, files), want) in names.iter().zip(&files).zip(wants) {
        cases.push((name.as_str(), &files[..], want, 0));
    }
    let shared = "#[macro_use] mod mac; mod a; mod net; mod ok;\n";
    let elsewhere = [("src/lib.rs", shared), ("src/mac.rs", CALL), ("src/a.rs", "fn h() { c!(redis); }\n")];
    cases.push(("khai ở file khác", &elsewhere[..], &[1], 0));
    // Lời gọi không khớp luật nào: có thể là crate `redis`, và chỉ nó.
    const E: &str = "macro_rules! e { ($n:ident, $v:expr) => { $n::open($v) } }\n";
    let read = [
        format!("{E}fn h() {{ e!(redis, 'a'); }}\n"),
        format!("{E}fn h() {{ e!(redis, |a: u8, b: u8| a); }}\n"),
        format!("{E}fn h() {{ e!(redis, Map::<u8, u8>::new()); }}\n"),
        format!("{E}fn h() {{ e!(redis, |a: [u8; 2], b: u8| a); }}\n"),
        format!("{E}fn h() {{ e!(redis, || 1); }}\n"),
        "macro_rules! e { ($n:ident, $x:expr, $y:expr) => { $n::open($x, $y) } }\nfn h() { e!(redis, a || b, b || |x, y| x); }\n".to_string(),
        "macro_rules! e { ($o:ident . $n:ident) => { $n::open($o) } }\nfn h() { e!(app.redis); }\n".to_string(),
    ];
    let read: Vec<[(&str, &str); 1]> = read.iter().map(|a| [("src/a.rs", a.as_str())]).collect();
    cases.extend(read.iter().map(|files| ("tham số khó đọc", &files[..], &[2][..], 0)));
    let unread = [
        format!("{E}fn h() {{ e!(redis; 1); }}\n"),
        format!("{E}use std::cmp::min;\nfn h() {{ e!(min; 1); e!(core; 1); e!(other; 1); e!(self.redis; 1); }}\n"),
    ];
    // Macro chỉ chuyển một biểu thức cho macro khác thì không ghép được gì.
    let field = "macro_rules! note { ($n:expr) => { let _ = $n; } }\nmacro_rules! timed { ($c:expr, $f:expr) => {{ note!($c); $f }} }\npub struct S { redis: u32 }\nimpl S { fn h(&self) { timed!(self.redis; 1); let redis = 1; timed!(redis; 1); } }\n";
    let field = [("src/a.rs", field)];
    cases.push(("trường trùng tên gói", &field[..], &[], 0));
    // Thân macro tự nhập tên: `redis` là module của nó.
    let globs = [
        ("src/lib.rs", "macro_rules! o { ($n:ident) => {{ use $crate::ok::*; $n::connect() }} }\nmacro_rules! q { ($n:ident) => {{ use $crate::ok::*; $n::connect() }} }\nmod a; mod net; mod ok;\n"),
        ("src/ok.rs", "pub mod redis { pub fn connect() {} }\n"),
        ("src/a.rs", "fn g() { o!(redis); }\n"),
    ];
    cases.push(("glob trong thân macro", &globs[..], &[], 0));
    let other = [globs[0], ("src/ok.rs", "pub mod kafka {}\n"), globs[2]];
    cases.push(("glob trong thân macro, không có tên đó", &other[..], &[1], 0));
    let unread: Vec<[(&str, &str); 1]> = unread.iter().map(|a| [("src/a.rs", a.as_str())]).collect();
    cases.push(("không khai triển được", &unread[0], &[], 1));
    cases.push(("không khai triển được, không phải gói", &unread[1], &[], 0));
    bay_kieu("rust-macro-ghep", &cases);
}

/// Một file chỉ thấy nhánh `cfg` mà chính nó thuộc về: `sys/unix.rs` không bao giờ có
/// cùng `sys/windows.rs`, dù cả hai đều là `crate::sys`.
#[test]
fn rust_file_chi_thay_nhanh_cua_no() {
    let law = "component U at src/u/** @human #accepted\n\
               component W at src/w/** @human #accepted\n\
               component Lib at src/lib.rs, src/both.rs @human #accepted\n\
               deny U -> W @human #accepted\n\
               deny W -> U @human #accepted\n\
               deny Lib -> U, W @human #accepted\n";
    let cargo = ("Cargo.toml", "[package]\nname = \"app\"\nedition = \"2021\"\n");
    let mut wrong = Vec::new();
    // `(file gốc, câu trong u/mod.rs, đích mà Lib tới)`.
    for (name, lib, inside, want) in [
        (
            "#[path] theo cờ",
            "#[cfg_attr(a, path = \"u/mod.rs\")]\n#[cfg_attr(b, path = \"w/mod.rs\")]\nmod sys;\nmod both;\n",
            "use crate::sys::c::X;\n",
            vec!["U", "W"],
        ),
        (
            "glob ở hai nhánh",
            "cfg_if! { if #[cfg(unix)] { mod u; pub use u::*; } else if #[cfg(windows)] { mod w; pub use w::*; } }\nmod both;\n",
            "use crate::Y;\n",
            vec!["U", "W"],
        ),
        (
            "re-export có tên ở file gốc",
            "#[cfg_attr(a, path = \"u/mod.rs\")]\n#[cfg_attr(b, path = \"w/mod.rs\")]\nmod sys;\npub use sys::{Y, Z};\nmod both;\n",
            "use crate::Y;\n",
            vec!["U", "W"],
        ),
        (
            "nhánh sau của một chuỗi",
            "cfg_if! { if #[cfg(any(x, y))] { mod u; pub use u::*; } else { mod w; pub use w::*; } }\nmod both;\n",
            "use crate::Y;\n",
            vec!["U", "W"],
        ),
        (
            "#[cfg] trên từng câu",
            "#[cfg(unix)] mod u;\n#[cfg(unix)] pub use u::*;\n#[cfg(not(unix))] mod w;\n#[cfg(not(unix))] pub use w::*;\nmod both;\n",
            "use crate::Y;\n",
            vec!["U", "W"],
        ),
    ] {
        let body = format!("mod c;\npub struct Y;\npub struct Z;\n{inside}");
        let both = inside.replace("Y", "Z");
        let files = [
            cargo,
            ("src/lib.rs", lib),
            ("src/both.rs", both.as_str()),
            ("src/u/mod.rs", body.as_str()),
            ("src/w/mod.rs", body.as_str()),
            ("src/u/c.rs", inside),
            ("src/w/c.rs", inside),
        ];
        let (found, _) = kiem("rust-nhanh-cua-no", &files, law);
        let mut got: Vec<_> = found.iter().filter(|(f, _, _)| f == "src/both.rs").map(|(_, to, _)| to.as_str()).collect();
        got.sort_unstable();
        let crossed: Vec<_> = found.iter().filter(|(f, _, _)| f.starts_with("src/u/") || f.starts_with("src/w/")).collect();
        if got != want || !crossed.is_empty() {
            wrong.push(format!("{name}: {got:?}, chéo {crossed:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Một file đặt ở hơn một chỗ có mặt dưới mọi điều kiện của các chỗ đó; và crate mà
/// crate khác dùng thì không bao giờ có `cfg(test)`.
#[test]
fn rust_file_dat_o_nhieu_cho() {
    const TOML: &str = "[package]\nname = \"app\"\nedition = \"2021\"\n";
    const K: &str = "#[cfg(feature = \"t\")] pub use crate::p as k;\n#[cfg(not(feature = \"t\"))] pub use crate::q as k;\n";
    const GO: &str = "pub fn go() { crate::k::f() }\n";
    const LAW: &str = "component S at src/shared.rs @human #accepted\n\
                       component P at src/p.rs @human #accepted\n\
                       component Q at src/q.rs @human #accepted\n\
                       component R at src/** @human #accepted\n\
                       deny S -> P, Q @human #accepted\n";
    let two = "#[cfg(feature = \"t\")] mod ra;\n#[cfg(not(feature = \"t\"))] mod rb;\nmod p; mod q;\n";
    let same = "#[cfg(feature = \"t\")] mod shared;\n#[cfg(not(feature = \"t\"))] #[path = \"shared.rs\"] mod slow;\nmod p; mod q;\n";
    let plain = "#[cfg(feature = \"t\")] mod shared;\nmod p; mod q;\n";
    let mount = "#[path = \"shared.rs\"] mod shared;\n";
    let main = "#[path = \"shared.rs\"] mod wire;\n#[path = \"q.rs\"] mod q;\nuse q as k;\n";
    let it = "#[path = \"../src/shared.rs\"] mod wire;\n#[path = \"../src/q.rs\"] mod q;\nuse q as k;\n";
    type Files<'a> = Vec<(&'a str, &'a str)>;
    let sys = "#[cfg_attr(feature = \"t\", path = \"sys/a.rs\")] #[cfg_attr(not(feature = \"t\"), path = \"sys/b.rs\")] mod sys;\nmod p; mod q;\n";
    let common = "#[path = \"../shared.rs\"] mod shared;\n";
    let bin = format!("mod shared; mod p; mod q;\n{K}");
    let by_path = "#[cfg(feature = \"t\")] #[path = \"shared.rs\"] mod wire;\nmod p; mod q;\n";
    let cases: [(&str, &str, Files, Vec<&str>); 7] = [
        ("hai file của một mod", sys, vec![("src/sys/a.rs", common), ("src/sys/b.rs", common)], vec!["P", "Q"]),
        ("lib đặt bằng #[path], bin thường lệ", by_path, vec![("src/main.rs", &bin)], vec!["P", "Q"]),
        ("hai module", two, vec![("src/ra.rs", mount), ("src/rb.rs", mount)], vec!["P", "Q"]),
        ("chỗ thường lệ và #[path]", same, vec![], vec!["P", "Q"]),
        ("lib và bin", plain, vec![("src/main.rs", main)], vec!["P", "Q"]),
        ("lib và test", plain, vec![("tests/it.rs", it)], vec!["P", "Q"]),
        ("một chỗ", plain, vec![], vec!["P"]),
    ];
    for (name, lib, more, want) in cases {
        let lib = format!("{lib}{K}");
        let mut files = vec![("Cargo.toml", TOML), ("src/lib.rs", lib.as_str()), ("src/shared.rs", GO), ("src/p.rs", ""), ("src/q.rs", "")];
        files.extend(more);
        let (found, _) = kiem("rust-nhieu-cho", &files, LAW);
        let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
        got.sort_unstable();
        assert_eq!(got, want, "{name}");
    }

    // `mod common;` thường lệ trong hai file của một `mod`.
    let law = "component S at src/sys/common.rs @human #accepted\n\
               component P at src/p.rs @human #accepted\n\
               component Q at src/q.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny S -> P, Q @human #accepted\n";
    let lib = format!("{sys}{K}");
    let files = [
        ("Cargo.toml", TOML),
        ("src/lib.rs", lib.as_str()),
        ("src/sys/a.rs", "pub mod common;\n"),
        ("src/sys/b.rs", "pub mod common;\n"),
        ("src/sys/common.rs", GO),
        ("src/p.rs", ""),
        ("src/q.rs", ""),
    ];
    let (found, _) = kiem("rust-mod-chung", &files, law);
    let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    got.sort_unstable();
    assert_eq!(got, ["P", "Q"]);

    // Gốc crate không nằm ngay dưới thư mục của gói.
    let law = "component S at src/bin/x/shared.rs @human #accepted\n\
               component P at src/bin/x/p.rs @human #accepted\n\
               component Q at src/bin/x/q.rs @human #accepted\n\
               component R at src/**, tests/** @human #accepted\n\
               deny S -> P, Q @human #accepted\n";
    let x = "mod p; mod q;\n#[cfg(unix)] use p as k;\n#[cfg(windows)] use q as k;\n#[cfg(unix)] mod shared;\n";
    let at = |dir: &str| format!("#[path = \"{dir}shared.rs\"] mod shared;\n#[path = \"{dir}p.rs\"] mod p;\n#[path = \"{dir}q.rs\"] mod q;\nuse q as k;\n");
    for (other, text) in [
        ("src/bin/y/main.rs", at("../x/")),
        ("src/bin/y.rs", at("x/")),
        ("tests/it.rs", at("../src/bin/x/")),
    ] {
        let files = [
            ("Cargo.toml", TOML),
            ("src/lib.rs", ""),
            ("src/bin/x/main.rs", x),
            ("src/bin/x/shared.rs", GO),
            ("src/bin/x/p.rs", ""),
            ("src/bin/x/q.rs", ""),
            (other, text.as_str()),
        ];
        let (found, _) = kiem("rust-goc-sau", &files, law);
        let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
        got.sort_unstable();
        assert_eq!(got, ["P", "Q"], "{other}");
    }

    // `mod ev { … }`, chú thích hay chuỗi ở file kia không phải là chỗ khai `ev.rs`.
    let law = "component Ev at src/sys/ev.rs @human #accepted\n\
               component Unix at src/sys/unix.rs @human #accepted\n\
               component Win at src/sys/windows.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny Ev -> Unix, Win @human #accepted\n";
    let lib = "#[cfg(unix)] #[path = \"sys/unix.rs\"] pub mod sys;\n#[cfg(windows)] #[path = \"sys/windows.rs\"] pub mod sys;\n";
    let real = "pub struct Conn;\npub mod ev;\n";
    // `m!{ pub mod ev }`: dấu `;` do macro thêm.
    let given = "pub struct Conn;\nmacro_rules! m { ($v:vis mod $n:ident) => { $v mod $n; } }\nm!{ pub mod ev }\n";
    let files = [
        ("Cargo.toml", TOML),
        ("src/lib.rs", lib),
        ("src/sys/unix.rs", given),
        ("src/sys/windows.rs", "pub struct Conn;\n"),
        ("src/sys/ev.rs", "use crate::sys::Conn;\n"),
    ];
    let (found, _) = kiem("rust-mod-qua-macro", &files, law);
    let got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    assert_eq!(got, ["Unix"]);
    for other in [
        "pub struct Conn;\npub mod ev { use super::*; }\n",
        "pub struct Conn;\n// mod ev;\n",
        "pub struct Conn;\n/// has a mod ev for epoll\npub const X: &str = \"mod ev;\";\n",
    ] {
        for (unix, win, want) in [(real, other, "Unix"), (other, real, "Win")] {
            for using in ["use crate::sys::Conn;\n", "use super::Conn;\n"] {
                let files = [
                    ("Cargo.toml", TOML),
                    ("src/lib.rs", lib),
                    ("src/sys/unix.rs", unix),
                    ("src/sys/windows.rs", win),
                    ("src/sys/ev.rs", using),
                ];
                let (found, _) = kiem("rust-mod-viet-long", &files, law);
                let got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
                assert_eq!(got, [want], "{using}{unix}{win}");
            }
        }
    }

    // `extern crate self as app;`: `app` là chính crate này, nên có cả `cfg(test)`.
    let law = "component U at src/u.rs @human #accepted\n\
               component Real at src/real.rs @human #accepted\n\
               component Mock at src/mock.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny U -> Real, Mock @human #accepted\n";
    let lib = "extern crate self as app;\npub mod real; #[cfg(test)] pub mod mock;\n#[cfg(not(test))] pub use self::real as k;\n#[cfg(test)] pub use self::mock as k;\npub mod u;\n";
    let using = ("src/u.rs", "use app::k;\npub fn go() { k::f() }\n");
    let files = [("Cargo.toml", TOML), ("src/lib.rs", lib), using, ("src/real.rs", ""), ("src/mock.rs", "")];
    let (found, _) = kiem("rust-chinh-no", &files, law);
    let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    got.sort_unstable();
    got.dedup();
    assert_eq!(got, ["Mock", "Real"]);

    // Một thứ khác cũng tên `app` thì `app::` vẫn là thư viện, dịch không có `cfg(test)`.
    let law = "component Main at src/main.rs, src/cli.rs @human #accepted\n\
               component Real at src/real.rs @human #accepted\n\
               component Mock at src/mock.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny Main -> Real, Mock @human #accepted\n";
    let swap = "#[cfg_attr(test, path = \"mock.rs\")] pub mod real;\n";
    let named = format!("{swap}pub mod app;\n");
    for (lib, main, cli) in [
        (swap, "extern crate app;\nuse app::real;\nfn main() { real::f() }\n", ""),
        (swap, "use app::{self, real};\nfn main() { real::f() }\n", ""),
        (named.as_str(), "mod cli;\nfn main() { cli::run() }\n", "use app::real;\npub fn run() { real::f() }\n"),
    ] {
        let files = [
            ("Cargo.toml", TOML),
            ("src/lib.rs", lib),
            ("src/app.rs", "pub struct App;\n"),
            ("src/main.rs", main),
            ("src/cli.rs", cli),
            ("src/real.rs", ""),
            ("src/mock.rs", ""),
        ];
        let (found, _) = kiem("rust-trung-ten-thu-vien", &files, law);
        let got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
        assert_eq!(got, ["Real"], "{lib}{main}");
    }

    // `super` của file mà chỉ một binary đặt là gốc của binary đó, không phải `lib.rs`.
    let law = "component S at src/s.rs @human #accepted\n\
               component P at src/p.rs @human #accepted\n\
               component Q at src/q.rs @human #accepted\n\
               component W at src/w.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny S -> P, Q, W @human #accepted\n";
    let bin = "#[path = \"../p.rs\"] mod p;\n#[path = \"../q.rs\"] mod q;\n#[path = \"../s.rs\"] mod s;\n\
               #[cfg(test)] use p as k;\n#[cfg(not(test))] use q as k;\nfn main() {}\n";
    let files = [
        ("Cargo.toml", TOML),
        ("src/lib.rs", "mod w;\npub use w as k;\n"),
        ("src/bin/y.rs", bin),
        ("src/s.rs", "pub fn go() { super::k::f() }\n"),
        ("src/p.rs", ""),
        ("src/q.rs", ""),
        ("src/w.rs", ""),
    ];
    let (found, _) = kiem("rust-super-binary", &files, law);
    let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    got.sort_unstable();
    assert_eq!(got, ["P", "Q"]);

    // Chỉ `main.rs` đặt `s.rs`: `crate::` là `main.rs`, không phải `lib.rs`.
    let files = [
        ("Cargo.toml", TOML),
        ("src/lib.rs", "mod p; mod q;\n#[cfg(unix)] use p as k;\n#[cfg(windows)] use q as k;\n"),
        ("src/main.rs", "mod p; mod q;\n#[cfg(unix)] use q as k;\n#[cfg(unix)] #[path = \"s.rs\"] mod s;\nfn main() {}\n"),
        ("src/s.rs", "pub fn go() { crate::k::f() }\n"),
        ("src/p.rs", ""),
        ("src/q.rs", ""),
        ("src/w.rs", ""),
    ];
    let (found, _) = kiem("rust-crate-main", &files, law);
    let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    got.sort_unstable();
    assert_eq!(got, ["Q"]);

    // Đặt ở hai crate: mỗi crate một đích, theo điều kiện của chính nó.
    let bin = "#[path = \"../p.rs\"] mod p;\n#[path = \"../q.rs\"] mod q;\n#[path = \"../w.rs\"] mod w;\n#[path = \"../s.rs\"] mod s;\n\
               use w as k;\nfn main() {}\n";
    let lib = "mod p; mod q; mod w;\n#[cfg(unix)] mod s;\n#[cfg(unix)] use p as k;\n#[cfg(windows)] use q as k;\n";
    let files = [
        ("Cargo.toml", TOML),
        ("src/lib.rs", lib),
        ("src/bin/y.rs", bin),
        ("src/s.rs", "pub fn go() { super::k::f() }\n"),
        ("src/p.rs", ""),
        ("src/q.rs", ""),
        ("src/w.rs", ""),
    ];
    let (found, _) = kiem("rust-super-hai-crate", &files, law);
    let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    got.sort_unstable();
    assert_eq!(got, ["P", "W"]);

    // Binary có `cfg(test)` của riêng nó; thư viện mà nó gọi thì không.
    let law = "component Main at src/main.rs, src/t.rs @human #accepted\n\
               component Mock at src/n/mock.rs, src/fake.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny Main -> Mock @human #accepted\n";
    let n = "pub mod real; #[cfg(test)] pub mod mock;\n#[cfg(not(test))] pub use real as k; #[cfg(test)] pub use mock as k;\n";
    let main = "mod n;\nuse n::k;\nfn main() { k::f() }\n#[cfg(test)] mod t;\n";
    let lib = "#[cfg_attr(test, path = \"fake.rs\")] pub mod real;\n";
    let files = [
        ("Cargo.toml", TOML),
        ("src/lib.rs", lib),
        ("src/main.rs", main),
        ("src/n.rs", n),
        ("src/n/real.rs", ""),
        ("src/n/mock.rs", ""),
        ("src/fake.rs", ""),
        ("src/real.rs", ""),
        ("src/t.rs", "fn g() { app::real::f() }\n"),
    ];
    let (found, _) = kiem("rust-test-cua-bin", &files, law);
    let got: Vec<_> = found.iter().map(|(from, to, line)| (from.as_str(), to.as_str(), *line)).collect();
    assert_eq!(got, [("src/main.rs", "Mock", 2)]);

    let law = "component A at a/** @human #accepted\n\
               component M at b/src/mock.rs @human #accepted\n\
               component B at b/** @human #accepted\n\
               deny A -> M @human #accepted\n\
               deny B -> M @human #accepted\n";
    let files = [
        ("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n"),
        ("a/Cargo.toml", "[package]\nname = \"a\"\nedition = \"2021\"\n[dependencies]\nb = { path = \"../b\" }\n"),
        ("b/Cargo.toml", "[package]\nname = \"b\"\nedition = \"2021\"\n"),
        ("a/src/lib.rs", "pub fn g() { b::real::f() }\n"),
        ("b/src/lib.rs", "#[cfg_attr(test, path = \"mock.rs\")] pub mod real;\npub mod c;\n"),
        ("b/src/c.rs", "pub fn g() { crate::real::f() }\n"),
        ("b/src/real.rs", "pub fn f() {}\n"),
        ("b/src/mock.rs", "pub fn f() {}\n"),
        ("b/tests/it.rs", "fn g() { b::real::f() }\n"),
    ];
    let (found, _) = kiem("rust-mock-crate-khac", &files, law);
    let got: Vec<_> = found.iter().map(|(from, to, _)| (from.as_str(), to.as_str())).collect();
    assert_eq!(got, [("b/src/c.rs", "M")]);
}

/// Hình thoi nối nhau, mỗi tầng một cờ: 2^8 cách tới tên cuối, không mất nhánh nào.
#[test]
fn rust_nhieu_tang_cfg_noi_nhau() {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut lib = String::from("mod a; mod p; mod q;\n");
    for i in 0..12 {
        let next = i + 1;
        let arms = format!("#[cfg(feature = \"a{i}\")] pub use crate::n{next}::z as z;\n#[cfg(not(feature = \"a{i}\"))] pub use crate::m{next}::z as z;\n");
        files.push((format!("src/n{i}.rs"), arms));
    }
    files.push(("src/n12.rs".into(), "#[cfg(unix)] pub use crate::p as z;\n#[cfg(windows)] pub use crate::q as z;\n".into()));
    for i in 0..=12 {
        files.push((format!("src/m{i}.rs"), format!("pub use crate::n{i}::z;\n")));
        lib.push_str(&format!("mod n{i}; mod m{i};\n"));
    }
    files.push(("src/lib.rs".into(), lib));
    files.push(("src/a.rs".into(), "use crate::n0::z as k;\nfn g() { k::f() }\n".into()));
    files.push(("src/p.rs".into(), String::new()));
    files.push(("src/q.rs".into(), String::new()));
    files.push(("Cargo.toml".into(), "[package]\nname = \"app\"\nedition = \"2021\"\n".into()));
    let law = "component A at src/a.rs @human #accepted\n\
               component P at src/p.rs @human #accepted\n\
               component Q at src/q.rs @human #accepted\n\
               component R at src/** @human #accepted\n\
               deny A -> P, Q @human #accepted\n";
    let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
    let (found, _) = kiem("rust-hinh-thoi", &files, law);
    let mut got: Vec<_> = found.iter().map(|(_, to, _)| to.as_str()).collect();
    got.sort_unstable();
    got.dedup();
    assert_eq!(got, ["P", "Q"]);
}

/// Tên gói viết bằng chuỗi ba nháy.
#[test]
fn cargo_ten_goi_trong_chuoi_ba_nhay() {
    let cargo = |value: &str| {
        format!("[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nr = {{ version = \"1\", package = {value} }}\n")
    };
    let tomls = ["\"\"\"redis\"\"\"", "'''redis'''", "\"redis\"", "'redis'"].map(cargo);
    for toml in &tomls {
        bay_kieu("cargo-ba-nhay", &[("đổi tên", &[("Cargo.toml", toml), ("src/a.rs", "use r::X;\nfn g() { r::f(); }\n")], &[1, 2], 0)]);
    }
    let table = "[package]\nname = \"app\"\ndescription = \"\"\"\npackage = 'redis'\n[dependencies]\n\"\"\"\n[dependencies.r]\nversion = \"1\"\npackage = \"\"\"redis\"\"\"\n";
    bay_kieu("cargo-ba-nhay", &[("bảng", &[("Cargo.toml", table), ("src/a.rs", "use r::X;\n")], &[1], 0)]);
}

/// Nhánh `cfg` không bao giờ biên dịch, và hai nhánh không bao giờ cùng có.
#[test]
fn rust_nhanh_cfg_khong_bao_gio_co() {
    let pre = |a: &str, b: &str| format!("#[cfg({a})] pub use crate::ok as k;\n#[cfg({b})] pub use crate::net::x as k;\n");
    let a = |a: &str, b: &str| format!("#[cfg({a})] use crate::pre::k;\n#[cfg({b})] use crate::ok as k;\nuse k::Y;\nfn g() {{ k::f(); }}\n");
    let own = |a: &str, b: &str| format!("#[cfg({a})] use crate::ok as k;\n#[cfg({b})] use crate::net::x as k;\nuse k::Y;\nfn g() {{ k::f(); }}\n");
    let lib = "mod a; mod net; mod ok; mod pre;\n";
    let mut wrong = Vec::new();
    for (name, own, pre, want) in [
        // Câu `use` ở nhánh chết vẫn báo như trước; tên của nó thì không còn.
        ("any()", own("not(any())", "any()"), String::new(), vec![2]),
        ("all()", own("all()", "not(all())"), String::new(), vec![2]),
        ("lồng", own("not(any())", "all(unix, any())"), String::new(), vec![2]),
        ("nhánh thật", own("unix", "windows"), String::new(), vec![2, 3]),
        ("any có điều kiện", own("unix", "any(any(), windows)"), String::new(), vec![2, 3]),
        // Hai file: `k` ở đây chỉ có khi `x`, còn `net` ở kia chỉ có khi `not(x)`.
        ("x, not(x)", a("x", "not(x)"), pre("x", "not(x)"), vec![]),
        ("not(x), x", a("not(x)", "x"), pre("not(x)", "x"), vec![]),
        ("unix, windows", a("unix", "windows"), pre("unix", "windows"), vec![]),
        ("feature", a("feature = \"f\"", "not(feature = \"f\")"), pre("feature = \"f\"", "not(feature = \"f\")"), vec![]),
        ("target_os", a("target_os = \"linux\"", "target_os = \"macos\""), pre("target_os = \"linux\"", "target_os = \"macos\""), vec![]),
        // Cùng có được thì vẫn báo.
        ("hai feature", a("feature = \"f\"", "not(feature = \"f\")"), pre("not(feature = \"g\")", "feature = \"g\""), vec![3, 4]),
        ("đúng nhánh", a("x", "not(x)"), pre("not(x)", "x"), vec![3, 4]),
        ("any", a("any(x, y)", "not(any(x, y))"), pre("not(x)", "x"), vec![3, 4]),
    ] {
        let files = [
            ("Cargo.toml", SEVEN_CARGO),
            ("src/lib.rs", lib),
            ("src/net/mod.rs", "pub mod x;\n"),
            ("src/net/x.rs", "pub struct Y;\npub fn f() {}\n"),
            ("src/ok.rs", "pub struct Y;\npub fn f() {}\n"),
            ("src/pre.rs", pre.as_str()),
            ("src/a.rs", own.as_str()),
        ];
        let got: Vec<usize> = vi_pham("rust-cfg-chet", &files, SEVEN).into_iter().map(|(_, _, line)| line).collect();
        if got != want {
            wrong.push(format!("{name}: {got:?}, cần {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Macro của crate ngoài có thể đã sinh ra `mod redis`: nói là không chắc.
#[test]
fn rust_macro_ngoai_co_the_sinh_module_trung_ten_crate() {
    bay_kieu(
        "rust-macro-ngoai",
        &[
            ("thân", &[("src/a.rs", "ext::gen! { redis }\nfn g() { redis::f(); }\n")], &[], 1),
            ("pub", &[("src/a.rs", "ext::gen! { pub redis => 1 }\nfn g() { redis::f(); }\n")], &[], 1),
            // Câu `use` thì rustc không cho nhập nhằng: chắc chắn là crate.
            ("use", &[("src/a.rs", "ext::gen! { redis }\nuse redis::X;\n")], &[2], 0),
            ("viết rõ", &[("src/a.rs", "ext::gen! { redis }\nfn g() { ::redis::f(); }\n")], &[2], 0),
            ("tên khác", &[("src/a.rs", "ext::gen! { redis_pool }\nfn g() { redis::f(); }\n")], &[2], 0),
            ("chỉ ghép được", &[("src/a.rs", "ext::gen! { red, is }\nfn g() { redis::f(); }\n")], &[2], 0),
            ("module khác", &[("src/a.rs", "mod t { ext::gen! { redis } }\nfn g() { redis::f(); }\n")], &[2], 0),
        ],
    );
}
