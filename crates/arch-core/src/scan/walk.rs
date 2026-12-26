//! Duyệt cây file của repo: thư mục nào bỏ qua, file nào thuộc loại nào.

use super::{Lang, deploy, pipeline};
use crate::glob;
use std::path::Path;

/// Thư mục không bao giờ quét. Không cấu hình được, vì quét chúng chỉ tốn thời
/// gian chứ không bao giờ hữu ích.
pub const ALWAYS_IGNORE: &[&str] = &[
    ".git",
    ".arch",
    "node_modules",
    "target",
    ".next",
    ".nuxt",
    ".svelte-kit",
    "vendor",
    "__pycache__",
    ".venv",
];

/// Tên thường dành cho output, nhưng cũng là tên của mã thật: etcd có package
/// Go `tests/robustness/coverage/`, zstd có mã C trong `build/`. Bỏ theo tên
/// thì mã đó biến mất khỏi báo cáo, không một lời nào.
///
/// Nên hỏi `.gitignore`: output thì bị bỏ qua ở đó, mã thật thì được commit.
/// Không có `.gitignore` nào để hỏi thì vẫn bỏ theo tên — một bundle trong
/// `dist/` bị quét như mã kiến trúc còn tệ hơn.
pub const OUTPUT_DIRS: &[&str] = &["dist", "build", "out", "coverage"];

/// Mọi file thuộc ngôn ngữ đã hỗ trợ, tương đối so với gốc dự án.
pub fn source_files(root: &Path, extra_ignores: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, "", extra_ignores, &mut files);
    files.retain(|f| Lang::for_path(f).is_some());
    files
}

/// File `.proto` của repo.
pub fn proto_files(root: &Path, extra_ignores: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, "", extra_ignores, &mut files);
    files.retain(|f| f.ends_with(".proto"));
    files
}

/// `dvc.yaml` của repo.
pub fn pipeline_files(root: &Path, extra_ignores: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, "", extra_ignores, &mut files);
    files.retain(|f| pipeline::is_dvc_file(f));
    files
}

/// File cấu hình triển khai của sản phẩm trong repo.
pub fn deploy_files(root: &Path, extra_ignores: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, "", extra_ignores, &mut files);
    files.retain(|f| deploy::is_deploy_file(f));
    files
}

fn walk(root: &Path, prefix: &str, extra_ignores: &[String], out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(root.join(prefix)) else {
        return;
    };
    let mut names: Vec<_> = entries.flatten().collect();
    names.sort_by_key(|e| e.file_name());

    for entry in names {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };

        // Không đi theo symlink: tránh vòng lặp và tránh ra ngoài gốc dự án.
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        if meta.file_type().is_symlink() || glob::matches_any(extra_ignores, &rel) {
            continue;
        }
        if meta.is_dir() {
            if ALWAYS_IGNORE.contains(&name.as_str()) {
                continue;
            }
            if OUTPUT_DIRS.contains(&name.as_str()) && gitignored_dir(root, &rel) != Some(false) {
                continue;
            }
            walk(root, &rel, extra_ignores, out);
        } else if meta.is_file() {
            out.push(rel);
        }
    }
}

/// `.gitignore` có bỏ qua thư mục `rel` không. `None`: không có `.gitignore`
/// nào áp lên nó, tức là không biết.
///
/// Đủ cho một câu hỏi về một thư mục, không phải bộ đọc `.gitignore` đầy đủ:
/// đọc file ở mọi thư mục từ gốc repo git (có thể nằm trên gốc archctl, trong
/// monorepo) xuống tới cha của `rel`, và `.git/info/exclude`; mẫu sau thắng
/// mẫu trước, `!` đưa trở lại, có `/` ở giữa hay đầu thì neo vào thư mục chứa
/// file, không có thì khớp tên ở mọi độ sâu. Thư mục cha bị bỏ thì con cũng
/// bị. `dist/*` bỏ mọi thứ trong `dist`, nên tính như bỏ chính `dist`.
fn gitignored_dir(root: &Path, rel: &str) -> Option<bool> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let (top, prefix) = git_top(&root);
    let parts: Vec<&str> = prefix
        .iter()
        .map(String::as_str)
        .chain(rel.split('/'))
        .collect();
    let (sources, known) = ignore_sources(&top, &parts);
    if ignored_within(&sources, &parts, prefix.len() + 1) {
        return Some(true);
    }
    known.then_some(false)
}

/// Thư mục gốc của repo git chứa `root`, và đường đi từ đó xuống `root`.
///
/// Gốc archctl là thư mục gần nhất có `.arch/`, có thể là `web/` trong một
/// repo git lớn hơn, và `.gitignore` ở trên vẫn áp lên `web/dist`. Nhưng nếu
/// `root` nằm trong thư mục mà repo đó bỏ qua — bộ đo chép netbox vào
/// `archctl/target/` — thì git không bao giờ nhìn vào đây, và `.gitignore` của
/// repo ngoài không phải luật của nó. Không thấy `.git` thì cũng không đọc gì
/// phía trên: `~/.gitignore` của ai đó không phải luật của repo này.
fn git_top(root: &Path) -> (std::path::PathBuf, Vec<String>) {
    let mut top = root.to_path_buf();
    let mut prefix: Vec<String> = Vec::new();
    while !top.join(".git").exists() {
        let name = top.file_name().and_then(|n| n.to_str()).map(str::to_string);
        match (name, top.parent()) {
            (Some(name), Some(parent)) => {
                prefix.insert(0, name);
                top = parent.to_path_buf();
            }
            _ => return (root.to_path_buf(), Vec::new()),
        }
    }
    if !prefix.is_empty() {
        let parts: Vec<&str> = prefix.iter().map(String::as_str).collect();
        let (sources, _) = ignore_sources(&top, &parts);
        if ignored_within(&sources, &parts, 1) {
            return (root.to_path_buf(), Vec::new());
        }
    }
    (top, prefix)
}

/// Mọi `.gitignore` từ `top` xuống tới cha của `parts`, kèm độ sâu của thư
/// mục chứa nó, và `.git/info/exclude` ở độ sâu 0. Phần tử thứ hai: có
/// `.gitignore` nào không.
fn ignore_sources(top: &Path, parts: &[&str]) -> (Vec<(usize, String)>, bool) {
    let mut sources: Vec<(usize, String)> = Vec::new();
    for depth in 0..parts.len() {
        let dir = parts[..depth].join("/");
        if let Some(text) = crate::read_config(&top.join(&dir).join(".gitignore")) {
            sources.push((depth, crate::strip_bom(&text).to_string()));
        }
    }
    // Chỉ `.gitignore` mới nói gì đó về repo: được commit, máy nào cũng như
    // nhau. `.git/info/exclude` là của riêng một máy, nên nó được bỏ thêm thư
    // mục nhưng không được biến "không biết" thành "quét".
    let known = !sources.is_empty();
    if let Some(text) = crate::read_config(&top.join(".git/info/exclude")) {
        sources.insert(0, (0, crate::strip_bom(&text).to_string()));
    }
    (sources, known)
}

/// Có thư mục nào trong `parts[..first]`, `parts[..first + 1]`, … tới hết bị
/// bỏ qua không. Từ ngoài vào: cha đã bị bỏ thì git không bao giờ nhìn vào
/// trong, nên `!` ở sâu hơn không cứu được.
fn ignored_within(sources: &[(usize, String)], parts: &[&str], first: usize) -> bool {
    for end in first..=parts.len() {
        let mut ignored = false;
        for (depth, text) in sources {
            if *depth >= end {
                continue;
            }
            let sub = parts[*depth..end].join("/");
            for line in text.lines() {
                let line = line.trim_end();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let (negate, pattern) = match line.strip_prefix('!') {
                    Some(rest) => (true, rest),
                    None => (false, line.strip_prefix('\\').unwrap_or(line)),
                };
                let pattern = pattern.trim_end_matches('/');
                if pattern.is_empty() {
                    continue;
                }
                let whole = pattern
                    .strip_suffix("/**")
                    .or_else(|| pattern.strip_suffix("/*"));
                let hit = |pattern: &str| {
                    if pattern.contains('/') || whole.is_some() {
                        glob::matches(pattern.trim_start_matches('/'), &sub)
                    } else {
                        glob::matches(pattern, parts[end - 1])
                    }
                };
                if hit(pattern) || whole.is_some_and(|w| !w.is_empty() && hit(w)) {
                    ignored = !negate;
                }
            }
        }
        if ignored {
            return true;
        }
    }
    false
}
