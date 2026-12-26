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
    assert_eq!(found, [("B", 2), ("Kit", 3), ("Stripe", 4)], "{:#?}", r.violations);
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
