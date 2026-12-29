//! Đối chiếu cấu hình triển khai với `service`, `link` và `runs` của file luật.
//!
//! Tầng này đứng riêng và chỉ chạy khi có liên quan: `check.rs` gọi vào đây sau
//! khi đã nạp cấu hình, và nó chỉ nạp khi luật có `service`, hay khi mã lấy tên
//! topic từ biến môi trường. Tên máy viết trong mã cũng chỉ được dò ở component
//! mà một `service` chạy ([`hosts_in_code`]).

use super::*;
use crate::deploy::{Deploy, Key, Svc};

/// Giá trị của biến môi trường `var` ở các service chạy component `from`;
/// file luật chưa khai service nào chạy nó thì xét mọi service trong cấu
/// hình, và chỉ nhận khi chúng cùng một giá trị. Chỉ giá trị dạng tên, ở khoá
/// không mang dấu hiệu bí mật (TM-43).
pub(super) fn env_words(doc: &Document, dep: Option<&Deploy>, from: &str, var: &str) -> Vec<String> {
    let Some(dep) = dep else { return Vec::new() };
    let runners: Vec<&Service> = doc
        .services
        .iter()
        .filter(|s| s.meta.status.is_enforced() && s.runs.iter().any(|r| r == from))
        .collect();
    let pick = |v: &deploy::Svc| v.words.iter().filter(|(k, _)| k == var).map(|(_, w)| w.clone()).collect::<Vec<_>>();
    let mut out: Vec<String> = if runners.is_empty() {
        let all: BTreeSet<String> = dep.services.iter().flat_map(pick).collect();
        if all.len() == 1 { all.into_iter().collect() } else { Vec::new() }
    } else {
        dep.services
            .iter()
            .filter(|v| runners.iter().any(|s| own_sources(s).any(|src| matches_source(src, &v.key))))
            .flat_map(pick)
            .collect()
    };
    out.sort();
    out.dedup();
    out
}

/// Cấu hình nào ứng với `service`: service compose hay workload Kubernetes
/// cùng tên (cùng thư mục nếu có ghi), hay Dockerfile đã nạp.
fn matches_source(source: &Source, key: &Key) -> bool {
    match (source, key) {
        (Source::Compose { dir, name }, Key::Compose { dir: d, name: n })
        | (Source::K8s { dir, name }, Key::K8s { dir: d, name: n }) => {
            n == name && dir.as_ref().is_none_or(|x| x == d)
        }
        (Source::Tf { dir, addr }, Key::Tf { dir: d, addr: a }) => {
            a == addr && dir.as_ref().is_none_or(|x| x == d)
        }
        (Source::Dockerfile(p), Key::Dockerfile(q)) => p == q,
        _ => false,
    }
}

/// Nguồn mà một `service` được đối chiếu: `dockerfile:` đi cùng `k8s:` là
/// image của workload, không phải một cấu hình riêng.
fn own_sources(s: &Service) -> impl Iterator<Item = &Source> {
    let pinned = s.on_k8s() || s.on_tf();
    s.sources.iter().filter(move |x| {
        !(pinned && matches!(x, Source::Dockerfile(_))) && !matches!(x, Source::Values(_))
    })
}

/// Cách nạp cấu hình mà file luật cần: manifest Kubernetes chỉ được đọc khi
/// luật có nguồn `k8s:` (TM-18); `dockerfile:` đi cùng `k8s:` là image của
/// container chính.
pub fn deploy_options(doc: &Document) -> deploy::Options {
    let mut opts = deploy::Options {
        k8s: doc.services.iter().any(Service::on_k8s),
        tf: doc.services.iter().any(Service::on_tf),
        // Lệnh kiểm do người viết trong luật mà ghi plan Terraform (TM-57).
        plan_verifies: doc
            .verifies
            .iter()
            .filter(|v| v.meta.status.is_enforced() && v.command.contains(".arch/tf-plan"))
            .map(|v| v.name.clone())
            .collect(),
        ..Default::default()
    };
    // `values:` của Helm: gộp vào chart ở thư mục các nguồn `k8s:` cùng service.
    for s in &doc.services {
        for v in s.sources.iter().filter_map(|x| {
            if let Source::Values(p) = x {
                Some(p)
            } else {
                None
            }
        }) {
            for x in &s.sources {
                if let Source::K8s { dir, .. } = x {
                    opts.helm_values
                        .push((dir.clone().unwrap_or_else(|| "*".into()), v.clone()));
                }
            }
        }
    }
    for s in doc.services.iter().filter(|s| s.on_k8s() || s.on_tf()) {
        let Some(dockerfile) = s.sources.iter().find_map(|x| match x {
            Source::Dockerfile(p) => Some(p),
            _ => None,
        }) else {
            continue;
        };
        for x in &s.sources {
            let (dir, name) = match x {
                Source::K8s { dir, name } => (dir, name),
                Source::Tf { dir, addr } => (dir, addr),
                _ => continue,
            };
            opts.pins.push(deploy::Pin {
                dir: dir.clone(),
                name: name.clone(),
                dockerfile: dockerfile.clone(),
            });
        }
    }
    opts
}

/// Bước xét đường NetworkPolicy cho phép (service × workload được cho phép).
const MAX_GRANT_STEPS: usize = 2_000_000;

/// Đầu câu `rule` của vi phạm cạnh mạng tới service compose chưa khai.
const UNDECLARED: &str = "service compose ";
/// Như [`UNDECLARED`], cho workload Kubernetes.
const UNDECLARED_K8S: &str = "workload Kubernetes ";
/// Như [`UNDECLARED`], cho tài nguyên Terraform.
const UNDECLARED_TF: &str = "tài nguyên Terraform ";

/// Cạnh mạng tới một service compose hay workload chưa khai trong file luật:
/// `to` là tên trong cấu hình, và phải khai `service` cho nó trước khi có
/// `link` được.
pub fn to_undeclared(v: &Violation) -> bool {
    v.reason == Reason::NotLinked
        && (v.rule.starts_with(UNDECLARED) || v.rule.starts_with(UNDECLARED_K8S) || v.rule.starts_with(UNDECLARED_TF))
}

/// Đổi file này thì phần hạ tầng phải đọc lại cấu hình: chính file cấu hình
/// (compose, Dockerfile, `.env`, script); file không phải mã mà cấu hình có
/// thể trỏ tới (`env_file: config/api.env`, script không đuôi,
/// `dockerfile: Dockerfile-api`); file mã không thuộc component nào, vì đó là
/// chỗ của điểm vào (`main.py` ở gốc); và file khai gói Python, vì nó đổi chỗ
/// tìm module. Tài liệu và ảnh thì không.
pub fn may_touch_deploy(doc: &Document, path: &str) -> bool {
    const INERT: &[&str] = &[
        "md", "rst", "adoc", "png", "jpg", "jpeg", "gif", "svg", "ico", "webp", "pdf",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    if deploy::touches_deploy(path) || matches!(name, "pyproject.toml" | "setup.cfg" | "setup.py") {
        return true;
    }
    if !scan::is_supported(path) {
        return !ext.is_some_and(|e| INERT.contains(&e.as_str()));
    }
    owners_of(doc, path).is_empty()
}

/// Tên máy viết trong chuỗi của một file mã. `None` khi không liên quan: file
/// test hay ví dụ, hay component mà không `service` nào chạy, vì khi đó không
/// cạnh mạng nào đi từ nó.
pub(super) fn hosts_in_code(
    doc: &Document,
    from: &str,
    path: &str,
    lang: Lang,
    toks: &[scan::lexer::Token],
) -> Option<deploy::hosts::CodeHosts> {
    let run = doc
        .services
        .iter()
        .any(|s| s.meta.status.is_enforced() && s.runs.iter().any(|r| r == from));
    (run && !deploy::hosts::skipped_path(path)).then(|| deploy::hosts::scan(toks, lang))
}

/// Tên máy viết thẳng trong mã của một component là cạnh mạng từ mọi service
/// chạy component đó, như tên máy trong biến môi trường: cần `link`, và đích
/// chưa khai thì không `link` nào cho được (TM-32). Trả các cặp đã có `link`,
/// để chúng không bị báo là "không thấy trong cấu hình".
pub(super) fn judge_code_hosts(
    doc: &Document,
    dep: &Deploy,
    sites: &[(String, String, deploy::hosts::CodeHost)],
    report: &mut Report,
) -> BTreeSet<(String, String)> {
    let mut used = BTreeSet::new();
    let declared = |key: &Key| {
        doc.services
            .iter()
            .find(|s| own_sources(s).any(|src| matches_source(src, key)))
    };
    let mut running: HashMap<&str, Vec<&Service>> = HashMap::new();
    // Cấu hình của từng service, để biết tên máy trong mã của nó trỏ tới đâu.
    let mut placed: HashMap<&str, Vec<&Key>> = HashMap::new();
    for v in &dep.services {
        if let Some(s) = doc
            .services
            .iter()
            .find(|s| own_sources(s).any(|src| matches_source(src, &v.key)))
        {
            placed.entry(s.name.as_str()).or_default().push(&v.key);
        }
    }
    // Một vi phạm cho mỗi cặp service trong một file, đếm số chỗ: 1 000 chuỗi
    // `"db:5432"` không thành 1 000 vi phạm trong context của agent (TM-34).
    let mut reported: HashMap<(String, String, String), usize> = HashMap::new();
    for (from, file, h) in sites {
        let Some(keys) = dep.hosts.get(&h.host.name) else {
            continue;
        };
        let runners = running.entry(from.as_str()).or_insert_with(|| {
            doc.services
                .iter()
                .filter(|s| s.meta.status.is_enforced() && s.runs.iter().any(|r| r == from))
                .collect()
        });
        for s in runners.iter() {
            let here = placed.get(s.name.as_str()).map_or(&[][..], Vec::as_slice);
            for key in deploy::reachable(here, keys) {
                let t = declared(key);
                let to = match t {
                    Some(t) if t.name == s.name => continue,
                    Some(t) => t.name.clone(),
                    None => key.text(),
                };
                if t.is_some()
                    && doc.links.iter().any(|l| {
                        l.meta.status.is_enforced() && l.from == s.name && l.to.contains(&to)
                    })
                {
                    used.insert((s.name.clone(), to));
                    continue;
                }
                if let Some(&at) = reported.get(&(s.name.clone(), to.clone(), file.clone())) {
                    report.violations[at].count += 1;
                    continue;
                }
                reported.insert(
                    (s.name.clone(), to.clone(), file.clone()),
                    report.violations.len(),
                );
                let (rule, hint) = match (t, key) {
                    (Some(_), _) => (
                        format!(
                            "không có link nào cho {} -> {to} (tên máy viết trong mã)",
                            s.name
                        ),
                        format!(
                            "thêm `link {} -> {to}`, hoặc bỏ địa chỉ này khỏi mã",
                            s.name
                        ),
                    ),
                    (None, Key::K8s { name, .. }) => (
                        format!(
                            "{UNDECLARED_K8S}`{name}` chưa khai, nên không có link nào cho {} tới nó",
                            s.name
                        ),
                        format!(
                            "khai `service ... from k8s:{name}` rồi thêm `link {} -> ...`",
                            s.name
                        ),
                    ),
                    (None, Key::Tf { addr, .. }) => (
                        format!(
                            "{UNDECLARED_TF}`{addr}` chưa khai, nên không có link nào cho {} tới nó",
                            s.name
                        ),
                        format!(
                            "khai `service ... from tf:{addr}` rồi thêm `link {} -> ...`",
                            s.name
                        ),
                    ),
                    (None, Key::Compose { name, .. } | Key::Dockerfile(name)) => (
                        format!(
                            "{UNDECLARED}`{name}` chưa khai, nên không có link nào cho {} tới nó",
                            s.name
                        ),
                        format!(
                            "khai `service ... from compose:{name}` rồi thêm `link {} -> ...`",
                            s.name
                        ),
                    ),
                };
                report.violations.push(Violation {
                    enters: false,
                    from: s.name.clone(),
                    to,
                    file: file.clone(),
                    line: h.line,
                    spec: h.shown(),
                    via: Via::Network,
                    count: 1,
                    reason: Reason::NotLinked,
                    rule,
                    status: Status::Accepted,
                    hint,
                });
            }
        }
    }
    used
}

/// Đối chiếu cấu hình triển khai với `service` và `link`.
pub(super) fn judge_deploy(
    root: &Path,
    doc: &Document,
    resolver: &Resolver,
    dep: &Deploy,
    rpc_links: &std::collections::BTreeSet<(String, String)>,
    report: &mut Report,
) {
    let mut svcs: Vec<Svc> = dep.services.clone();
    report.deploy_unread.extend(dep.unread.iter().cloned());
    for s in doc.services.iter().filter(|s| !s.on_k8s() && !s.on_tf()) {
        for source in &s.sources {
            if let Source::Dockerfile(path) = source
                && !svcs.iter().any(|v| v.key == Key::Dockerfile(path.clone()))
            {
                match deploy::load_dockerfile(root, path) {
                    Ok(v) => svcs.push(v),
                    Err(u) if u.why == "không có" => {}
                    Err(u) => report.deploy_unread.push(u),
                }
            }
        }
    }

    // `service` của file luật → các cấu hình ứng với nó.
    let mut matched: Vec<(&Service, Vec<&Svc>)> = Vec::new();
    for s in doc.services.iter().filter(|s| !s.sources.is_empty()) {
        let mut all: Vec<&Svc> = Vec::new();
        for source in own_sources(s) {
            let found: Vec<&Svc> = svcs
                .iter()
                .filter(|v| matches_source(source, &v.key))
                .collect();
            let dirs: std::collections::BTreeSet<&str> = found
                .iter()
                .filter_map(|v| match &v.key {
                    Key::Compose { dir, .. } | Key::K8s { dir, .. } | Key::Tf { dir, .. } => Some(dir.as_str()),
                    Key::Dockerfile(_) => None,
                })
                .collect();
            if s.meta.status.is_enforced() {
                if found.is_empty() {
                    report.missing.push(Missing {
                        name: source.text(),
                        source: format!("service {}", s.name),
                        line: s.meta.line,
                        hint: match source {
                            Source::Compose { name, .. } => {
                                format!("không có service `{name}` trong file compose nào")
                            }
                            Source::K8s { name, .. } => format!(
                                "không có workload `{name}` trong manifest Kubernetes nào đọc được"
                            ),
                            Source::Tf { addr, .. } => format!(
                                "không có tài nguyên `{addr}` mà archctl đọc được trong file Terraform nào (service chạy mã, hay đích của một cạnh)"
                            ),
                            Source::Dockerfile(p) => format!("không có Dockerfile `{p}`"),
                            Source::Values(p) => format!("không có file values `{p}`"),
                        },
                    });
                } else if dirs.len() > 1 && matches!(source, Source::Compose { .. }) {
                    // Workload cùng tên ở nhiều thư mục là bản sao của cùng một
                    // ứng dụng (`release/`, base của kustomize): `k8s:<tên>`
                    // kiểm hết chúng, không chọn hộ một bản.
                    let (what, form) = ("service compose", "compose");
                    report.missing.push(Missing {
                        name: source.text(),
                        source: format!("service {}", s.name),
                        line: s.meta.line,
                        hint: format!(
                            "khớp {what} ở nhiều thư mục ({}) — viết `{form}:<thư mục>/<tên>`",
                            dirs.iter()
                                .map(|d| if d.is_empty() { "." } else { d })
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    });
                }
            }
            all.extend(found);
        }
        matched.push((s, all));
    }

    // Cấu hình → `service` của file luật, để gọi tên đích của cạnh mạng.
    let declared = |key: &Key| {
        doc.services
            .iter()
            .find(|s| own_sources(s).any(|src| matches_source(src, key)))
    };

    // Cặp service có lời gọi gRPC cũng là `link` được thấy.
    let mut seen: std::collections::BTreeSet<(String, String)> = rpc_links.clone();
    // Đường NetworkPolicy cho phép mà thiếu `link`: báo một lần cho mỗi cặp
    // service, ở chỗ đầu tiên thấy.
    let mut granted: HashSet<(String, String)> = HashSet::new();
    let mut exposed_reported: HashSet<String> = HashSet::new();
    let mut walked: HashSet<(String, bool, usize)> = HashSet::new();
    let mut grant_steps = 0usize;
    let linked_pairs: HashSet<(&str, &str)> = doc
        .links
        .iter()
        .filter(|l| l.meta.status.is_enforced())
        .flat_map(|l| l.to.iter().map(move |t| (l.from.as_str(), t.as_str())))
        .collect();
    // Import của từng file điểm vào, đọc một lần dù hàng nghìn service cùng
    // chạy nó (TM-8).
    let mut targets: HashMap<String, Targets> = HashMap::new();
    for (s, found) in &matched {
        if !s.meta.status.is_enforced() {
            continue;
        }
        for v in found {
            // Patch Kustomize đè lên workload này mà archctl không áp (TM-21).
            report.deploy_unread.extend(v.patched.iter().cloned());
            // Lộ ra ngoài: cạnh từ `Internet`, cần `link Internet -> …` (TM-29).
            if let Some(e) = v.exposed.first() {
                let internet = crate::model::INTERNET;
                seen.insert((internet.to_string(), s.name.clone()));
                if !linked_pairs.contains(&(internet, s.name.as_str()))
                    && exposed_reported.insert(s.name.clone())
                {
                    report.violations.push(Violation {
                        enters: false,
                        from: internet.to_string(),
                        to: s.name.clone(),
                        file: e.file.clone(),
                        line: e.line,
                        spec: e.shown.clone(),
                        via: Via::Network,
                        count: v.exposed.len(),
                        reason: Reason::NotLinked,
                        rule: format!(
                            "service {} lộ ra Internet mà không có `link {internet} -> {}`",
                            s.name, s.name
                        ),
                        status: Status::Accepted,
                        hint: format!("thêm `link {internet} -> {}`, hoặc bỏ lối vào này", s.name),
                    });
                }
            }
            // NetworkPolicy cho phép rõ một đường tới service khác: cũng là cạnh
            // mạng, cần `link` (TM-24). Mỗi bộ luật của một policy duyệt một lần
            // cho mỗi service, mỗi cặp service một vi phạm, có ngân sách: một
            // policy 5 000 peer chọn hàng chục service là bậc hai (TM-23).
            for (guard, inbound) in [(&v.ingress, true), (&v.egress, false)] {
                for rules in &guard.grants {
                    if !walked.insert((
                        s.name.clone(),
                        inbound,
                        std::rc::Rc::as_ptr(rules) as usize,
                    )) {
                        continue;
                    }
                    for g in rules.iter() {
                        let deploy::Grant::Pods {
                            keys,
                            policy,
                            file,
                            line,
                        } = g
                        else {
                            continue;
                        };
                        for k in keys.iter() {
                            grant_steps += 1;
                            if grant_steps > MAX_GRANT_STEPS {
                                break;
                            }
                            let Some(o) = declared(k) else { continue };
                            if o.name == s.name {
                                continue;
                            }
                            let (from, to) = if inbound {
                                (&o.name, &s.name)
                            } else {
                                (&s.name, &o.name)
                            };
                            seen.insert((from.clone(), to.clone()));
                            if !linked_pairs.contains(&(from.as_str(), to.as_str()))
                                && granted.insert((from.clone(), to.clone()))
                            {
                                report.violations.push(Violation {
                                    enters: false,
                                    from: from.clone(),
                                    to: to.clone(),
                                    file: file.clone(),
                                    line: *line,
                                    spec: format!("NetworkPolicy `{policy}` cho phép"),
                                    via: Via::Network,
                                    count: 1,
                                    reason: Reason::NotLinked,
                                    rule: format!(
                                        "NetworkPolicy cho phép {from} -> {to} mà không có link nào"
                                    ),
                                    status: Status::Accepted,
                                    hint: hint_for(doc, from, to, Reason::NotLinked, Via::Network),
                                });
                            }
                        }
                    }
                }
            }
            // Cạnh mạng.
            for e in &v.edges {
                // Cạnh tới service compose hay workload chưa khai: không có
                // `link` nào cho nó được, nên đó là cạnh mạng không ai cho phép
                // — không bỏ qua.
                let Some(t) = declared(&e.target) else {
                    let (what, form) = match &e.target {
                        Key::K8s { .. } => (UNDECLARED_K8S, "k8s"),
                        Key::Tf { .. } => (UNDECLARED_TF, "tf"),
                        _ => (UNDECLARED, "compose"),
                    };
                    report.violations.push(Violation {
                        enters: false,
                        from: s.name.clone(),
                        to: e.to.clone(),
                        file: e.file.clone(),
                        line: e.line,
                        spec: e.shown.clone(),
                        via: Via::Network,
                        count: 1,
                        reason: Reason::NotLinked,
                        rule: format!(
                            "{what}`{}` chưa khai, nên không có link nào cho {} tới nó",
                            e.to, s.name
                        ),
                        status: Status::Accepted,
                        hint: format!(
                            "khai `service ... from {form}:{}` rồi thêm `link {} -> ...`",
                            e.to, s.name
                        ),
                    });
                    continue;
                };
                if t.name == s.name {
                    continue;
                }
                seen.insert((s.name.clone(), t.name.clone()));
                let linked = doc.links.iter().any(|l| {
                    l.meta.status.is_enforced() && l.from == s.name && l.to.contains(&t.name)
                });
                if !linked {
                    report.violations.push(Violation {
                        enters: false,
                        from: s.name.clone(),
                        to: t.name.clone(),
                        file: e.file.clone(),
                        line: e.line,
                        spec: e.shown.clone(),
                        via: Via::Network,
                        count: 1,
                        reason: Reason::NotLinked,
                        rule: format!("không có link nào cho {} -> {}", s.name, t.name),
                        status: Status::Accepted,
                        hint: hint_for(doc, &s.name, &t.name, Reason::NotLinked, Via::Network),
                    });
                }
            }
            // Điểm vào.
            if s.runs.is_empty() {
                // `runs` rỗng là "không chạy mã của dự án". Cấu hình cho thấy
                // rõ nó chạy mã của một component thì đó là vi phạm `runs`,
                // không phải cách lách (TM-21). Chỗ không lần ra hết thì để
                // yên, như image dựng sẵn: `init` cũng sinh `runs` rỗng ở đó.
                let clear = v.code
                    && v.unknown.is_none()
                    && v.starts.iter().all(|st| {
                        st.unresolved.is_empty()
                            && st.cut.is_empty()
                            && st.entries.iter().all(|e| {
                                let files = entry_files(root, resolver, std::slice::from_ref(e));
                                !files.is_empty()
                                    && files.iter().all(|f| Lang::for_path(f).is_some())
                            })
                    });
                if clear {
                    let mut quiet = Report::default();
                    let mut found: HashSet<(String, String, usize)> = HashSet::new();
                    for st in &v.starts {
                        for file in entry_files(root, resolver, &st.entries) {
                            entry_runs(
                                root,
                                doc,
                                resolver,
                                s,
                                st,
                                &file,
                                &mut targets,
                                &mut found,
                                &mut quiet,
                            );
                        }
                    }
                    report.violations.extend(quiet.violations);
                }
                continue;
            }
            if v.starts.is_empty() {
                let why = v
                    .unknown
                    .clone()
                    .unwrap_or_else(|| "không xác định được lệnh khởi chạy".into());
                report.entry_unknown.push((s.name.clone(), why));
                continue;
            }
            // Workload có container lần được (sidecar) mà container chính thì
            // không: vẫn là chỗ không biết mã nào chạy.
            if let (Key::K8s { .. } | Key::Tf { .. }, Some(why)) = (&v.key, &v.unknown) {
                report.entry_unknown.push((s.name.clone(), why.clone()));
            }
            // Từng thứ lệnh chạy phải lần ra được mã: một cái không ra thì có
            // thể nó đang chạy mã ngoài `runs` mà không ai thấy (TM-12).
            let mut found: HashSet<(String, String, usize)> = HashSet::new();
            for st in &v.starts {
                let mut lost: Vec<String> = st.unresolved.clone();
                let mut unread: Vec<String> = Vec::new();
                for e in &st.entries {
                    let files = entry_files(root, resolver, std::slice::from_ref(e));
                    if files.is_empty() {
                        lost.push(match e {
                            deploy::Entry::Module { name, .. } => name.clone(),
                            deploy::Entry::File(f) | deploy::Entry::Dir(f) => f.clone(),
                        });
                    }
                    for file in files {
                        // Không biết ngôn ngữ (`./entrypoint` viết bằng Python,
                        // không đuôi): import của nó không được quét, kể cả khi
                        // nó thuộc một component, nên không biết nó nạp gì.
                        if Lang::for_path(&file).is_none() {
                            unread.push(file.clone());
                        }
                        entry_runs(
                            root,
                            doc,
                            resolver,
                            s,
                            st,
                            &file,
                            &mut targets,
                            &mut found,
                            report,
                        );
                    }
                }
                if !lost.is_empty() {
                    lost.dedup();
                    report.entry_unknown.push((
                        s.name.clone(),
                        format!(
                            "{}:{} không tìm thấy trong repo mã mà `{}` nạp",
                            st.file,
                            st.line,
                            lost.join("`, `")
                        ),
                    ));
                }
                if !unread.is_empty() {
                    report.entry_unknown.push((
                        s.name.clone(),
                        format!(
                            "{}:{} không biết ngôn ngữ của `{}`, nên không biết nó nạp mã nào",
                            st.file,
                            st.line,
                            unread.join("`, `")
                        ),
                    ));
                }
                if !st.cut.is_empty() {
                    report.entry_unknown.push((
                        s.name.clone(),
                        format!(
                            "{}:{} không đọc hết lệnh khởi chạy: {}",
                            st.file,
                            st.line,
                            st.cut.join("; ")
                        ),
                    ));
                }
            }
        }
    }

    for l in doc.links.iter().filter(|l| l.meta.status.is_enforced()) {
        // `Internet` không có cấu hình riêng: lối vào nằm ở cấu hình của đích.
        let has_config = |name: &str| {
            name == crate::model::INTERNET
                || matched.iter().any(|(s, f)| s.name == name && !f.is_empty())
        };
        if !has_config(&l.from) {
            continue;
        }
        for t in &l.to {
            if has_config(t)
                && !seen.contains(&(l.from.clone(), t.clone()))
                && !(report.partial && may_call(doc, &l.from, t))
            {
                report
                    .links_unseen
                    .push((l.from.clone(), t.clone(), l.meta.line));
            }
        }
    }

    if grant_steps > MAX_GRANT_STEPS {
        report.deploy_unread.push(deploy::Unread {
            file: "NetworkPolicy".into(),
            why: format!(
                "quá {MAX_GRANT_STEPS} bước xét đường policy cho phép; phần còn lại không xét"
            ),
        });
    }

    // `link` mà NetworkPolicy chặn mọi đường giữa các workload của hai bên:
    // luật nói một đằng, cụm làm một nẻo. Chỉ xét workload Kubernetes.
    let workloads = |name: &str| -> Vec<&Svc> {
        matched
            .iter()
            .filter(|(s, _)| s.name == name)
            .flat_map(|(_, f)| f.iter().copied())
            .filter(|v| matches!(v.key, Key::K8s { .. }))
            .collect()
    };
    for l in doc.links.iter().filter(|l| l.meta.status.is_enforced()) {
        let from = workloads(&l.from);
        if from.is_empty() {
            continue;
        }
        for t in &l.to {
            let to = workloads(t);
            if to.is_empty() {
                continue;
            }
            let open = from.iter().any(|a| {
                to.iter()
                    .any(|b| b.ingress.allows(&a.key) && a.egress.allows(&b.key))
            });
            if !open {
                report
                    .links_blocked
                    .push((l.from.clone(), t.clone(), l.meta.line));
            }
        }
    }

    // Đã mô tả triển khai thì mọi service trong compose, mọi workload trong
    // manifest phải có mặt.
    let uses = |f: fn(&Source) -> bool| doc.services.iter().any(|s| s.sources.iter().any(f));
    let compose = uses(|x| matches!(x, Source::Compose { .. }));
    let k8s = uses(|x| matches!(x, Source::K8s { .. }));
    let tf = uses(|x| matches!(x, Source::Tf { .. }));
    for v in &svcs {
        match &v.key {
            Key::Compose { name, .. } if compose && declared(&v.key).is_none() => {
                report
                    .services_undeclared
                    .push((v.file.clone(), v.line, name.clone()));
            }
            Key::K8s { name, .. } if k8s && declared(&v.key).is_none() => {
                report
                    .services_undeclared
                    .push((v.file.clone(), v.line, name.clone()));
            }
            // Chỉ tài nguyên chạy mã (có image, hay biết là không đọc được
            // image): đích của cạnh như cơ sở dữ liệu đã được đòi qua cạnh.
            Key::Tf { addr, .. }
                if tf && (v.image.is_some() || v.unknown.is_some()) && declared(&v.key).is_none() =>
            {
                report
                    .services_undeclared
                    .push((v.file.clone(), v.line, addr.clone()));
            }
            _ => {}
        }
    }
    report.services_undeclared.sort();
    report.services_undeclared.dedup();
    report.entry_unknown.sort();
    report.entry_unknown.dedup();
    // Cùng một patch đè lên workload mà hai `service` cùng trỏ tới: báo một lần.
    let mut seen_unread: HashSet<(String, String)> = HashSet::new();
    report
        .deploy_unread
        .retain(|u| seen_unread.insert((u.file.clone(), u.why.clone())));
}

/// File mà các điểm vào nạp. Module không có ở thư mục làm việc trong
/// container thì tra theo các gói của dự án, như một gói đã `pip install`.
pub fn entry_files(root: &Path, resolver: &Resolver, entries: &[deploy::Entry]) -> Vec<String> {
    let mut out = Vec::new();
    for e in entries {
        match deploy::entry_files(root, e) {
            Ok(files) => out.extend(files),
            Err(module) => {
                let import = scan::Import {
                    spec: module,
                    line: 0,
                    ..scan::Import::default()
                };
                if let Resolved::Path(p) = resolver.resolve(Lang::Python, "", &import) {
                    let main = matches!(e, deploy::Entry::Module { main: true, .. });
                    if main && let Some(dir) = p.strip_suffix("/__init__.py") {
                        let m = format!("{dir}/__main__.py");
                        if root.join(&m).is_file() {
                            out.push(m);
                        }
                    }
                    if root.join(&p).is_file() {
                        out.push(p);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Component mà một điểm vào chạy phải nằm trong `runs`. File điểm vào không
/// thuộc component nào (`manage.py` ở gốc repo) thì xét các component mà nó
/// import trực tiếp.
#[allow(clippy::too_many_arguments)]
fn entry_runs(
    root: &Path,
    doc: &Document,
    resolver: &Resolver,
    s: &Service,
    st: &deploy::Start,
    file: &str,
    targets: &mut HashMap<String, Targets>,
    found: &mut HashSet<(String, String, usize)>,
    report: &mut Report,
) {
    let outside =
        |c: &str| doc.component(c).is_some_and(|c| !c.external) && !s.runs.iter().any(|r| r == c);
    let violation = |to: &str, file: &str, line: usize, spec: String, via: Via| Violation {
        enters: false,
        from: s.name.clone(),
        to: to.to_string(),
        file: file.to_string(),
        line,
        spec,
        via,
        count: 1,
        reason: Reason::NotRun,
        rule: format!("service {} runs {}", s.name, s.runs.join(", ")),
        status: s.meta.status,
        hint: hint_for(doc, &s.name, to, Reason::NotRun, via),
    };
    // Một vi phạm cho mỗi (component, chỗ): `from pkg import x` phân giải ra
    // cả `pkg/__init__.py` lẫn `pkg/x.py`, cùng một component.
    if let Some(owner) = owners_of(doc, file).first() {
        if outside(owner) && found.insert((owner.clone(), st.file.clone(), st.line)) {
            report.violations.push(violation(
                owner,
                &st.file,
                st.line,
                format!("khởi chạy {}", st.shown),
                Via::Entry,
            ));
        }
        return;
    }
    let direct = targets
        .entry(file.to_string())
        .or_insert_with(|| direct_targets(root, resolver, file));
    let direct = match direct {
        Ok(d) => d,
        // Đọc không được thì không biết nó nạp gì (TM-12).
        Err(why) => {
            report.entry_unknown.push((
                s.name.clone(),
                format!("{}:{} điểm vào `{file}`: {why}", st.file, st.line),
            ));
            return;
        }
    };
    for (target, line, spec) in direct.iter() {
        if let Some(owner) = owners_of(doc, target).first()
            && outside(owner)
            && found.insert((owner.clone(), file.to_string(), *line))
        {
            report
                .violations
                .push(violation(owner, file, *line, spec.clone(), Via::Import));
        }
    }
}

/// Đích trực tiếp của các import trong một file: `(đích, dòng, import)`, hay
/// lý do không đọc được.
pub(crate) type Targets = Result<Vec<(String, usize, String)>, String>;

/// Đích trực tiếp của các import trong một file.
///
/// File do cấu hình triển khai chỉ tới, nên đọc như [`crate::base::read_in`]:
/// không qua symlink, chỉ file thường, có trần ([`MAX_FILE_BYTES`]). Không
/// biết ngôn ngữ thì không có import nào; đọc không được thì trả lý do.
pub(crate) fn direct_targets(root: &Path, resolver: &Resolver, file: &str) -> Targets {
    let Some(lang) = Lang::for_path(file) else {
        return Ok(Vec::new());
    };
    let src = crate::base::read_in(root, file, MAX_FILE_BYTES)?;
    let src = scan::source_view(file, &src);
    let scanned = lang.scan_file(file, &src, &Default::default(), &[]);
    let mut out = Vec::new();
    for dep in resolver.dependencies(lang, file, scanned.imports).iter().filter(|d| !d.told) {
        out.extend(dep.files().map(|p| (p.to_string(), dep.import.line, dep.import.spec.clone())));
    }
    for r in &scanned.refs {
        if let Some(spec) = resolver.java_ref(file, r)
            && let Resolved::Path(p) = resolver.resolve(lang, file, &r.import(&spec))
        {
            out.push((p, r.line, spec));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(số lần nạp cấu hình, số file dò tên máy)` của một lần kiểm.
    fn cost(rules: &str, code: &str, only: Option<&str>) -> (usize, usize) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("archctl-deployed-{}-{n}", std::process::id()));
        for (file, body) in [
            ("docker-compose.yml", "services:\n  api:\n    build: api\n  db:\n    image: postgres:16\n"),
            ("k8s/api.yaml", "apiVersion: v1\nkind: Service\nmetadata: {name: db}\n"),
            ("api/main.py", code),
            ("lib/util.py", code),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let (doc, diags) = crate::load(rules);
        assert!(!crate::diag::has_errors(&diags), "{diags:#?}");
        deploy::LOADS.set(0);
        deploy::HOST_SCANS.set(0);
        match only {
            None => check(&root, &doc, &[]),
            Some(f) => check_files(&root, &doc, &[f.to_string()], true),
        };
        let _ = std::fs::remove_dir_all(&root);
        (deploy::LOADS.get(), deploy::HOST_SCANS.get())
    }

    #[test]
    fn phan_trien_khai_chi_chay_khi_lien_quan() {
        const HOST: &str = "URL = 'http://db:5432'\n";
        const PLAIN: &str = "x = 1\n";
        let code_only = "component Api at api/**\ncomponent Lib at lib/**\ndeny Api -> Lib\n";
        // Luật không có `service`: không nạp, không dò, dù repo có compose,
        // manifest, và mã có tên máy.
        assert_eq!(cost(code_only, HOST, None), (0, 0));
        assert_eq!(cost(code_only, HOST, Some("docker-compose.yml")), (0, 0));
        // Có `service`: nạp đúng một lần, chỉ dò component mà nó chạy.
        let svc = format!("{code_only}service Api from compose:api runs Api\n");
        assert_eq!(cost(&svc, HOST, None), (1, 1));
        // Hook: file mã không có tên máy, hay thuộc component không service
        // nào chạy, thì không nạp.
        assert_eq!(cost(&svc, PLAIN, Some("api/main.py")), (0, 1));
        assert_eq!(cost(&svc, HOST, Some("lib/util.py")), (0, 0));
        assert_eq!(cost(&svc, HOST, Some("api/main.py")), (1, 1));
        assert_eq!(cost(&svc, PLAIN, Some("docker-compose.yml")), (1, 0));
        // Mã lấy tên topic từ biến môi trường: liên quan, dù chưa có `service`.
        let env = "import os\nfrom kafka import KafkaProducer\nKafkaProducer().send(os.getenv('TOPIC'), b'')\n";
        assert_eq!(cost(code_only, env, None).0, 1);
    }
}
