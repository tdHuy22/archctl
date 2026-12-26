//! Biên nhận cho các cách kiểm đã chạy.
//!
//! `contract`, `boundary` và `invariant` đều có trường `verify`. Trước đây nó
//! trỏ tới một cái tên không dẫn tới đâu cả, và hệ thống cảnh báo "thiếu
//! `verify` thì đây chỉ là lời hứa" — ngụ ý rằng **có** `verify` thì không
//! phải. Nhưng chưa có gì chạy, nên có cũng vẫn là lời hứa, chỉ khác là không
//! còn ai nhắc.
//!
//! Biên nhận gắn kết quả với **trạng thái mã lúc chạy**. Một lần chạy đạt từ
//! trước khi sửa mã không chứng minh được gì cho mã hiện tại, nên nó phải tự
//! hết hạn.

pub use crate::scan::receipt::{RECEIPTS_FILE, Receipt, parse, render};
use std::path::Path;

/// Vì sao một biên nhận không còn chứng minh được gì.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stale {
    /// Chưa chạy lần nào.
    Never,
    /// Lần chạy cuối không đạt.
    Failed,
    /// Luật đã đổi sau lần chạy cuối.
    ArchChanged,
    /// Mã nguồn đã đổi sau lần chạy cuối.
    CodeChanged,
}

impl Stale {
    pub fn describe(self) -> &'static str {
        match self {
            Stale::Never => "chưa chạy lần nào",
            Stale::Failed => "lần chạy gần nhất không đạt",
            Stale::ArchChanged => "luật đã đổi sau lần chạy gần nhất",
            Stale::CodeChanged => "mã đã đổi sau lần chạy gần nhất",
        }
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Lần sửa gần nhất trong mã nguồn, tính bằng mili giây unix.
///
/// Một biên nhận đạt từ trước lần sửa đó không nói gì về mã hiện tại.
pub fn last_source_change(root: &Path, files: &[String]) -> u64 {
    files
        .iter()
        .filter_map(|f| std::fs::metadata(root.join(f)).ok())
        .filter_map(|m| m.modified().ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .max()
        .unwrap_or(0)
}

/// Cách kiểm nào không còn chứng minh được gì, và vì sao.
pub fn stale(
    names: &[String],
    receipts: &[Receipt],
    arch_hash: &str,
    last_change: u64,
) -> Vec<(String, Stale)> {
    let mut out: Vec<(String, Stale)> = names
        .iter()
        .filter_map(|name| {
            let reason = match receipts.iter().find(|r| &r.name == name) {
                None => Stale::Never,
                Some(r) if !r.passed => Stale::Failed,
                Some(r) if r.arch_hash != arch_hash => Stale::ArchChanged,
                Some(r) if r.at < last_change => Stale::CodeChanged,
                Some(_) => return None,
            };
            Some((name.clone(), reason))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(name: &str, passed: bool, at: u64, hash: &str) -> Receipt {
        Receipt { name: name.into(), passed, at, arch_hash: hash.into(), tf: None, plans: Vec::new(), mods: None }
    }

    #[test]
    fn ghi_roi_doc_lai_duoc_nguyen_ven() {
        let rs = vec![receipt("b", true, 42, "aaaa"), receipt("a", false, 7, "bbbb")];
        let back = parse(&render(&rs));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0], receipt("a", false, 7, "bbbb"));
        // Băm Terraform đi kèm khi có; biên nhận cũ không có cột đó vẫn đọc được.
        let with_tf = Receipt { tf: Some("0123abcd".into()), plans: vec![(".arch/tf-plan.json".into(), "ffee".into())], mods: Some("aa".into()), ..receipt("p", true, 9, "cccc") };
        assert_eq!(parse(&render(std::slice::from_ref(&with_tf))), vec![with_tf]);
        assert_eq!(parse("x đạt 1 aaaa\n")[0].tf, None);
    }

    #[test]
    fn dong_hong_bi_bo_qua_chu_khong_lam_sap() {
        assert!(parse("rác\nthiếu cột\n").is_empty());
    }

    #[test]
    fn moi_ly_do_het_han() {
        let names = vec!["a".to_string()];
        let fresh = vec![receipt("a", true, 100, "h1")];
        assert_eq!(stale(&names, &[], "h1", 0), [("a".into(), Stale::Never)]);
        assert_eq!(
            stale(&names, &[receipt("a", false, 100, "h1")], "h1", 0),
            [("a".into(), Stale::Failed)]
        );
        assert_eq!(stale(&names, &fresh, "h2", 0), [("a".into(), Stale::ArchChanged)]);
        assert_eq!(stale(&names, &fresh, "h1", 150), [("a".into(), Stale::CodeChanged)]);
        assert!(stale(&names, &fresh, "h1", 50).is_empty());
    }
}
