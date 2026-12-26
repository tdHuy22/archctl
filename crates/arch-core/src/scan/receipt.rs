//! Định dạng `.arch/.verified`: biên nhận của `archctl verify`.
//!
//! Nằm ở bộ quét vì bộ đọc Terraform cần nó để biết plan JSON nào còn dùng
//! được. Còn biên nhận nào đã hết hạn là việc của `verify.rs`.

pub const RECEIPTS_FILE: &str = ".arch/.verified";

/// Một lần chạy đã xong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub name: String,
    pub passed: bool,
    /// Mili giây kể từ mốc Unix.
    ///
    /// Giây thì không đủ: sửa mã rồi chạy verify ngay là chuyện thường, và
    /// khi cả hai rơi vào cùng một giây thì không phân biệt được cái nào
    /// trước — biên nhận vừa ghi xong đã bị coi là cũ.
    pub at: u64,
    /// Dấu vân tay của luật lúc chạy.
    pub arch_hash: String,
    /// Băm nội dung mọi file Terraform lúc bắt đầu chạy (`None` khi repo không
    /// có). Plan JSON do lệnh này ghi chỉ được dùng khi băm còn khớp.
    pub tf: Option<String>,
    /// File plan Terraform mà chính lệnh này ghi (tạo mới hay ghi lại trong
    /// lúc chạy, đường dẫn nêu trong lệnh), kèm băm nội dung lấy sau khi chạy
    /// xong. File có sẵn mà lệnh không đụng tới thì không có ở đây (TM-57).
    pub plans: Vec<(String, String)>,
    /// Băm mã module tải về (`.terraform/modules`) lấy sau khi lệnh ghi plan
    /// chạy xong.
    pub mods: Option<String>,
}

pub fn parse(src: &str) -> Vec<Receipt> {
    crate::strip_bom(src)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            Some(Receipt {
                name: parts.next()?.to_string(),
                passed: parts.next()? == "đạt",
                at: parts.next()?.parse().ok()?,
                arch_hash: parts.next()?.to_string(),
                tf: None,
                plans: Vec::new(),
                mods: None,
            })
            .map(|mut r: Receipt| {
                for p in line.split_whitespace().skip(4) {
                    if let Some(v) = p.strip_prefix("tf=") {
                        r.tf = Some(v.to_string());
                    } else if let Some(v) = p.strip_prefix("plan=") {
                        if let Some((path, hash)) = v.rsplit_once('#') {
                            r.plans.push((path.to_string(), hash.to_string()));
                        }
                    } else if let Some(v) = p.strip_prefix("mods=") {
                        r.mods = Some(v.to_string());
                    }
                }
                r
            })
        })
        .collect()
}

pub fn render(receipts: &[Receipt]) -> String {
    let mut out = String::from(
        "# archctl sinh tự động. Không cần đưa vào git.\n\
         # <tên> <đạt|hỏng> <mili giây unix> <dấu vân tay luật> [tf=<băm .tf>] [plan=<file>#<băm>]… [mods=<băm>]\n",
    );
    let mut sorted: Vec<&Receipt> = receipts.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    for r in sorted {
        let verdict = if r.passed { "đạt" } else { "hỏng" };
        out.push_str(&format!("{} {verdict} {} {}", r.name, r.at, r.arch_hash));
        if let Some(tf) = &r.tf {
            out.push_str(&format!(" tf={tf}"));
        }
        for (path, hash) in &r.plans {
            out.push_str(&format!(" plan={path}#{hash}"));
        }
        if let Some(mods) = &r.mods {
            out.push_str(&format!(" mods={mods}"));
        }
        out.push('\n');
    }
    out
}
