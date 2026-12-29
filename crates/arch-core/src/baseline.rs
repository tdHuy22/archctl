//! Bánh răng một chiều cho vi phạm có sẵn.
//!
//! Áp luật lên codebase đã có thì ngày đầu tiên sẽ có hàng trăm vi phạm. Bắt
//! sửa hết trước khi bật là không thực tế, mà bỏ qua hết thì công cụ vô dụng.
//!
//! Lối ra là ghi lại hiện trạng rồi chỉ chặn những gì **mới**: vi phạm cũ được
//! tha, vi phạm mới làm hỏng build. Đây là cách người ta áp `strict` của
//! TypeScript hay một luật lint mới lên dự án đang chạy.

use crate::check::Violation;
use std::collections::BTreeSet;

pub const BASELINE_FILE: &str = ".arch/baseline";

/// Danh tính của một vi phạm. Đổi tên file sẽ làm mục cũ hết hiệu lực, và đó
/// là hành vi đúng: file được viết lại thì vi phạm trong đó không còn được tha.
pub fn key(v: &Violation) -> String {
    format!("{}->{}|{}|{}", v.from, v.to, v.file, bare(&v.spec))
}

/// `self::db::Pool` và `db::Pool` trong Rust là một: bản 0.1.2 trở về trước ghi dạng đầu cho mã
/// viết dạng sau.
fn bare(spec: &str) -> &str {
    spec.strip_prefix("self::").or_else(|| spec.strip_prefix("::")).unwrap_or(spec)
}

pub fn parse(src: &str) -> BTreeSet<String> {
    let src = crate::strip_bom(src);
    src.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.rsplit_once('|') {
            Some((place, spec)) => format!("{place}|{}", bare(spec)),
            None => l.to_string(),
        })
        .collect()
}

pub fn render(keys: &BTreeSet<String>, date: &str) -> String {
    let mut out = format!(
        "# Vi phạm đã có sẵn khi bắt đầu áp luật, ghi ngày {date}.\n\
         # Chúng được tha; vi phạm MỚI thì không. Chạy `archctl baseline` sau khi\n\
         # sửa bớt để siết lại — một khi đã bỏ khỏi đây thì không quay lại được.\n\
         # {} mục.\n",
        keys.len()
    );
    for k in keys {
        out.push_str(k);
        out.push('\n');
    }
    out
}

/// Tách vi phạm thành phần mới và phần đã được tha.
pub struct Split<'a> {
    pub fresh: Vec<&'a Violation>,
    pub grandfathered: Vec<&'a Violation>,
}

pub fn split<'a>(violations: &'a [Violation], baseline: &BTreeSet<String>) -> Split<'a> {
    let (grandfathered, fresh) =
        violations.iter().partition(|v| known(baseline, v));
    Split { fresh, grandfathered }
}

/// Vi phạm đã được tha: có đúng mục đó, hay có mục cho module mà đường dẫn này đi qua.
/// `use crate::config;` đã được tha thì `crate::config::f()` cùng file, cùng hai component là
/// chính phụ thuộc ấy; bản trước chỉ ghi dòng đầu, nên không có luật này thì nâng bản là đỏ.
pub fn known(baseline: &BTreeSet<String>, v: &Violation) -> bool {
    let key = key(v);
    if baseline.contains(&key) {
        return true;
    }
    let spec = key.rfind('|').map_or(0, |at| at + 1);
    let path = &key[spec..];
    path.match_indices("::").any(|(at, _)| {
        // Module có tên, không phải `crate`, `super::super` hay một tên đứng một mình: những
        // cái đó rộng quá.
        let named = path[..at].split("::").filter(|s| !matches!(*s, "crate" | "self" | "super")).count();
        let deep = path[..at].contains("::") && named > 0;
        // Phần thêm là hàm, kiểu, hay hàm của kiểu trong chính module ấy; `config::admin::f`
        // đi vào một module con thì là phụ thuộc mới, và
        // `use crate::config::admin;` cũng vậy khi `admin` là một file.
        let more: Vec<&str> = path[at + 2..].split("::").collect();
        let inside = more[..more.len() - 1].iter().all(|s| s.starts_with(char::is_uppercase));
        deep && inside && !v.enters && baseline.contains(&key[..spec + at])
    })
}

/// Mục trong baseline không còn vi phạm nào tương ứng. Chạy `baseline` lại sẽ
/// dọn chúng, và bánh răng siết thêm một nấc.
pub fn stale(violations: &[Violation], baseline: &BTreeSet<String>) -> usize {
    let present: BTreeSet<String> = violations.iter().map(key).collect();
    baseline.difference(&present).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghi_ra_roi_doc_lai_duoc() {
        let keys: BTreeSet<String> =
            ["A->B|src/a.ts|../b", "C->D|src/c.ts|d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parse(&render(&keys, "2026-10-02")), keys);
    }

    #[test]
    fn dong_chu_thich_va_dong_rong_bi_bo_qua() {
        assert_eq!(parse("# ghi chú\n\nA->B|f|s\n").len(), 1);
    }

    /// Đường dẫn đi sâu hơn qua module đã được tha thì vẫn là phụ thuộc đó; module khác, file
    /// khác hay component khác thì không.
    #[test]
    fn di_sau_hon_qua_module_da_tha() {
        let of = |to: &str, file: &str, spec: &str| Violation {
            enters: false,
            from: "A".into(),
            to: to.into(),
            file: file.into(),
            line: 1,
            spec: spec.into(),
            via: crate::check::Via::Import,
            count: 1,
            reason: crate::check::Reason::Denied,
            rule: String::new(),
            status: crate::Status::Accepted,
            hint: String::new(),
        };
        let baseline = parse("A->B|f.rs|crate::config\nA->B|g.rs|crate\nA->B|h.rs|redis\nA->B|s.rs|super::super\n");
        assert!(known(&baseline, &of("B", "f.rs", "crate::config::load")));
        assert!(known(&baseline, &of("B", "f.rs", "crate::config::Pool::new")));
        assert!(known(&baseline, &of("B", "f.rs", "crate::config")));
        assert!(known(&baseline, &of("B", "h.rs", "::redis")));
        for (to, file, spec) in [
            ("C", "f.rs", "crate::config::load"),
            ("B", "e.rs", "crate::config::load"),
            ("B", "f.rs", "crate::configs"),
            ("B", "f.rs", "crate::other"),
            ("B", "g.rs", "crate::config"),
            ("B", "h.rs", "redis::open"),
            ("B", "s.rs", "super::super::secret::key"),
            ("B", "s.rs", "super::super::key"),
            ("B", "f.rs", "crate::config::admin::drop_all"),
        ] {
            assert!(!known(&baseline, &of(to, file, spec)), "{to} {file} {spec}");
        }
        assert!(!known(&baseline, &Violation { enters: true, ..of("B", "f.rs", "crate::config::admin") }));
    }
}
