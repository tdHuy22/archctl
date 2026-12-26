//! `archctl serve` — sơ đồ để người thao tác và quan sát.
//!
//! Đây là phần đặc tả gọi là **chiều 3**: người nhìn sơ đồ biến đổi theo lúc
//! agent làm việc, không cần đọc dòng mã nào. Và là chỗ duy nhất người **thao
//! tác** được: vẽ sơ đồ (thêm, sửa, xoá, đổi tên khai báo; nối, gỡ mũi tên —
//! phần tính bản mới ở `edit.rs`), kéo thả, khoá luật bằng một cú bấm, duyệt
//! đề xuất tại chỗ.
//!
//! Máy chủ HTTP viết tay trên `TcpListener`, chỉ gắn vào `127.0.0.1`. Không
//! khung web, không gói ngoài, không gọi mạng — mở được khi không có Internet,
//! và không có bề mặt tấn công nào ngoài máy.

use crate::exit;
use crate::proto::parse_args;
use arch_core::check::{Reason, Report, Via};
use arch_core::layout::{self, Point};
use arch_core::model::{Owner, Status};
use arch_core::protocol::{self, DECISIONS_FILE, PROPOSALS_FILE};
use arch_core::{ARCH_FILE, Document, json, jsonc};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

const UI: &str = include_str!("ui.html");
// ELK (Eclipse Layout Kernel) cho bố cục thứ hai, nhúng sẵn để `serve` chạy
// được khi không có mạng. Nguồn, bản ghim, sha256: `vendor/elk/README.md`.
const ELK_API: &str = include_str!("../vendor/elk/elk-api.js");
const ELK_WORKER: &str = include_str!("../vendor/elk/elk-worker.min.js");
const LAYOUT_FILE: &str = ".arch/layout.json";
/// Khoảng dò ngay sau một thay đổi: đủ nhanh để thấy agent làm việc gần như
/// tức thì.
const POLL_MS: u64 = 400;
/// Khoảng dò khi đã lâu không có gì đổi.
///
/// Dò ở nhịp nhanh suốt thì tốn thật: trên một cây 5078 file, luồng theo dõi
/// ngốn gần một phần năm lõi trong lúc không ai đụng vào gì. Giãn dần ra khi
/// im lặng, rồi về lại nhịp nhanh ngay khi thấy thay đổi đầu tiên.
const IDLE_POLL_MS: u64 = 2_000;
/// Thân yêu cầu lớn nhất. Thân thật chỉ là vài chục byte JSON; mức này rộng
/// rãi gấp nhiều lần mà vẫn chặn được `Content-Length` bịa.
const MAX_BODY: usize = 1 << 20;
/// Số dòng tiêu đề tối đa, để một client gửi tiêu đề vô tận không ngốn hết
/// bộ nhớ.
const MAX_HEADERS: usize = 64;
/// Hết hạn đọc và ghi. Không có nó thì một kết nối mở rồi im lặng giữ một
/// luồng mãi mãi.
const IO_TIMEOUT_S: u64 = 15;

type Clients = Arc<Mutex<Vec<TcpStream>>>;

/// Khoá phiên, sinh mới mỗi lần `serve` khởi động.
///
/// Chỉ gắn vào `127.0.0.1` thì chưa đủ: agent chạy ngay trên máy này, và một
/// lệnh `curl` vào `/api/decide` là nó **tự duyệt được đề xuất của chính nó**
/// — đúng thứ mà cả giao thức dựng lên để ngăn.
///
/// Khoá chỉ đi ra màn hình của người dùng. Nó không vào file, không vào
/// `argv` (nên `ps` không thấy), và không sống qua lần chạy sau.
fn session_key() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut bytes);
    }
    // Nếu không đọc được nguồn ngẫu nhiên thì trộn thêm thứ khó đoán từ xa,
    // còn hơn trả về một khoá cố định.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let salt = u64::from(nanos) ^ u64::from(std::process::id()) << 32;
    for (i, b) in bytes.iter_mut().enumerate() {
        *b ^= (salt >> ((i % 8) * 8)) as u8;
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn cmd_serve(args: &[String]) -> ExitCode {
    let parsed = match parse_args(args, &["root", "port"], &["no-open"]) {
        Ok(a) => a,
        Err(e) => {
            crate::say_err!("archctl: {e}");
            return ExitCode::from(exit::USAGE);
        }
    };
    let start = parsed.flags.get("root").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let Some(root) = arch_core::find_root(&start) else {
        crate::say_err!("archctl: không tìm thấy `{ARCH_FILE}`");
        return ExitCode::from(exit::USAGE);
    };
    let port: u16 = parsed.flags.get("port").and_then(|p| p.parse().ok()).unwrap_or(4000);

    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            crate::say_err!("archctl: không mở được cổng {port}: {e}");
            return ExitCode::from(exit::USAGE);
        }
    };

    let clients: Clients = Arc::new(Mutex::new(Vec::new()));
    spawn_watcher(root.clone(), Arc::clone(&clients));

    let key = Arc::new(session_key());
    crate::say!("archctl serve · http://127.0.0.1:{port}/?k={key}");
    crate::say!("Mở đúng địa chỉ trên: khoá trong đó là thứ phân biệt bạn với");
    crate::say!("agent đang chạy cùng máy. Ctrl-C để dừng.");

    for stream in listener.incoming().flatten() {
        let root = root.clone();
        let clients = Arc::clone(&clients);
        let key = Arc::clone(&key);
        std::thread::spawn(move || handle(stream, &root, &clients, port, &key));
    }
    ExitCode::from(exit::OK)
}

// ---------- HTTP ----------

struct Request {
    method: String,
    path: String,
    /// Trang web nào gửi yêu cầu này, nếu là trình duyệt gửi.
    origin: String,
    /// Khoá phiên, từ header `X-Archctl-Key`.
    key: String,
    /// Header `Host`.
    host: String,
    body: String,
}

/// `Host` phải gọi đúng máy này. Một trang web DNS-rebind tên máy của nó về
/// `127.0.0.1` thì trình duyệt coi là cùng nguồn, nhưng `Host` vẫn là tên của
/// trang đó (claude-security F11).
fn local_host(host: &str, port: u16) -> bool {
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|name| host.eq_ignore_ascii_case(name) || host.eq_ignore_ascii_case(&format!("{name}:{port}")))
}

/// Khoá phiên của yêu cầu: header `X-Archctl-Key`, hay `k=` trong địa chỉ cho
/// `EventSource`, vốn không đặt được header.
fn request_key(req: &Request) -> &str {
    if !req.key.is_empty() {
        return &req.key;
    }
    req.path
        .split_once('?')
        .and_then(|(_, query)| query.split('&').find_map(|pair| pair.strip_prefix("k=")))
        .unwrap_or("")
}

/// Yêu cầu có đổi trạng thái không được đến từ một trang web khác.
///
/// Máy chủ chỉ gắn vào `127.0.0.1`, nhưng trang web bất kỳ mà người dùng đang
/// mở vẫn `fetch` tới đây được: `POST` dạng đơn giản không cần hỏi trước, và
/// kẻ gửi không đọc được trả lời — nhưng **thao tác ghi vẫn xảy ra**. Nghĩa là
/// một trang web lạ có thể duyệt một đề xuất đang chờ, đúng thứ mà cả hệ thống
/// này dựng lên để bắt buộc phải có người xem.
///
/// Trình duyệt luôn gửi `Origin` cho yêu cầu khác nguồn. Client không phải
/// trình duyệt không gửi gì, và vẫn dùng được như cũ.
fn same_origin(origin: &str, port: u16) -> bool {
    origin.is_empty()
        || [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
            format!("http://[::1]:{port}"),
        ]
        .iter()
        .any(|allowed| origin == allowed)
}

/// Một dòng của yêu cầu HTTP, tối đa `MAX_LINE` byte. `read_line` trần nối
/// mãi tới khi gặp `\n`, nên một client bơm byte không xuống dòng làm cạn bộ
/// nhớ trước cả bước kiểm khoá (claude-security F7). Dòng quá dài thì bỏ yêu cầu.
const MAX_LINE: u64 = 8 << 10;

fn read_line_capped(reader: &mut BufReader<TcpStream>, line: &mut String) -> Option<usize> {
    use std::io::Read as _;
    let n = reader.by_ref().take(MAX_LINE).read_line(line).ok()?;
    (n as u64 != MAX_LINE || line.ends_with('\n')).then_some(n)
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    read_line_capped(&mut reader, &mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut length = 0usize;
    let mut origin = String::new();
    let mut key = String::new();
    let mut host = String::new();
    for _ in 0..MAX_HEADERS {
        let mut header = String::new();
        if read_line_capped(&mut reader, &mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else { continue };
        if name.eq_ignore_ascii_case("content-length") {
            // `Content-Length: 18446744073709551615` từng cấp phát `usize::MAX`
            // byte, và cấp phát hỏng thì Rust kết thúc **cả tiến trình**: một
            // yêu cầu dị dạng giết máy chủ.
            length = value.trim().parse().ok().filter(|n| *n <= MAX_BODY)?;
        } else if name.eq_ignore_ascii_case("origin") {
            origin = value.trim().to_string();
        } else if name.eq_ignore_ascii_case("x-archctl-key") {
            key = value.trim().to_string();
        } else if name.eq_ignore_ascii_case("host") {
            host = value.trim().to_string();
        }
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request {
        method,
        path,
        origin,
        key,
        host,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn handle(mut stream: TcpStream, root: &Path, clients: &Clients, port: u16, key: &str) {
    let timeout = Some(std::time::Duration::from_secs(IO_TIMEOUT_S));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let Some(req) = read_request(&stream) else { return };
    let path = req.path.split('?').next().unwrap_or("/");

    if !local_host(&req.host, port) {
        respond(&mut stream, "421 Misdirected Request", "text/plain; charset=utf-8", "Host không phải máy này");
        return;
    }
    // Trang chủ không có dữ liệu gì; mọi `/api/` đều cần khoá, kể cả để đọc:
    // mô hình có glob đường dẫn, chỗ vi phạm và đề xuất đang chờ.
    if path.starts_with("/api/") && request_key(&req) != key {
        respond(
            &mut stream,
            "403 Forbidden",
            "application/json",
            r#"{"ok":false,"error":"thiếu khoá phiên — mở lại địa chỉ mà `archctl serve` in ra"}"#,
        );
        return;
    }

    match (req.method.as_str(), path) {
        ("GET", "/") => respond(&mut stream, "200 OK", "text/html; charset=utf-8", UI),
        // Thư viện công khai, không chứa dữ liệu gì của repo: không cần khoá.
        ("GET", "/vendor/elk-api.js") => respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", ELK_API),
        ("GET", "/vendor/elk-worker.min.js") => {
            respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", ELK_WORKER);
        }
        ("GET", "/api/model") => {
            respond(&mut stream, "200 OK", "application/json", &model_json(root));
        }
        ("GET", "/api/events") => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                        Cache-Control: no-store\r\nConnection: keep-alive\r\n\r\n";
            // Luồng sự kiện mở lâu dài, nên bỏ hạn ghi đã đặt ở trên.
            let _ = stream.set_write_timeout(None);
            if stream.write_all(head.as_bytes()).is_ok()
                && let Ok(mut open) = clients.lock()
            {
                open.push(stream);
            }
        }
        // Khoá đã kiểm ở trên, vì `curl` không gửi `Origin` nên bước này
        // không chặn được nó.
        ("POST", _) if !same_origin(&req.origin, port) => {
            respond(
                &mut stream,
                "403 Forbidden",
                "application/json",
                r#"{"ok":false,"error":"yêu cầu từ trang khác"}"#,
            );
        }
        ("POST", _) => {
            // Mỗi kết nối một luồng, nên hai tab mở cùng lúc có thể cùng
            // đọc-sửa-ghi file luật. Mọi thao tác ghi đi qua một cửa: chúng
            // hiếm, nên xếp hàng không tốn gì, còn mất một lần sửa thì tốn.
            let _writing = WRITES.lock();
            let simple = |r: Result<(), String>| r.map_err(|e| ("400 Bad Request", failure(&e, "", &[])));
            let result = match path {
                "/api/layout" => simple(save_position(root, &req.body)),
                "/api/status" => simple(set_status(root, &req.body)),
                "/api/decide" => simple(decide(root, &req.body)),
                "/api/edit" => edit(root, &req.body),
                // Chưa có file thì coi như đã xoá xong.
                "/api/relayout" => simple(match std::fs::remove_file(root.join(LAYOUT_FILE)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                    _ => Ok(()),
                }),
                _ => simple(Err("không có đường dẫn này".into())),
            };
            match result {
                Ok(()) => respond(&mut stream, "200 OK", "application/json", r#"{"ok":true}"#),
                Err((status, body)) => respond(&mut stream, status, "application/json", &body),
            }
        }
        _ => respond(&mut stream, "404 Not Found", "text/plain; charset=utf-8", "không có"),
    }
}

/// Một cửa duy nhất cho mọi thao tác ghi của máy chủ.
static WRITES: Mutex<()> = Mutex::new(());

// ---------- theo dõi thay đổi ----------

/// Dò dấu vân tay của cây file. Dùng cách dò thay vì gọi API theo dõi của hệ
/// điều hành để khỏi thêm dependency; với chu kỳ 400ms thì chi phí không đáng
/// kể, kể cả trên repo vài nghìn file.
fn spawn_watcher(root: PathBuf, clients: Clients) {
    std::thread::spawn(move || {
        let mut previous = fingerprint(&root);
        let mut wait = POLL_MS;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(wait));

            // Không ai mở sơ đồ thì không có gì để báo, nên cũng không cần dò.
            // Đây là trường hợp hay gặp nhất: người dùng đóng tab mà quên tắt
            // máy chủ.
            if clients.lock().is_ok_and(|open| open.is_empty()) {
                wait = IDLE_POLL_MS;
                continue;
            }

            let current = fingerprint(&root);
            if current == previous {
                // Giãn dần ra, nhưng không quá nhịp chậm nhất.
                wait = (wait * 3 / 2).min(IDLE_POLL_MS);
                continue;
            }
            previous = current;
            wait = POLL_MS;
            let Ok(mut open) = clients.lock() else { continue };
            // Client đã đóng thì ghi hỏng; bỏ nó ra khỏi danh sách.
            open.retain_mut(|c| c.write_all(b"data: changed\n\n").and_then(|()| c.flush()).is_ok());
        }
    });
}

fn fingerprint(root: &Path) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |n: u64| {
        h ^= n;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let mut files = arch_core::check::source_files(root, &arch_core::read_ignores(root));
    files.extend([ARCH_FILE.into(), PROPOSALS_FILE.into(), LAYOUT_FILE.into()]);
    for file in &files {
        let Ok(meta) = std::fs::metadata(root.join(file)) else { continue };
        for b in file.bytes() {
            mix(u64::from(b));
        }
        mix(meta.len());
        if let Ok(time) = meta.modified()
            && let Ok(since) = time.duration_since(std::time::UNIX_EPOCH)
        {
            mix(since.as_millis() as u64);
        }
    }
    h
}

// ---------- mô hình gửi cho giao diện ----------

fn load(root: &Path) -> Option<(Document, Report, String)> {
    let src = arch_core::read_config(&root.join(ARCH_FILE))?;
    let (doc, diags) = arch_core::load(&src);
    if arch_core::diag::has_errors(&diags) {
        return None;
    }
    let hash = arch_core::arch_hash(&doc);
    let ignores = arch_core::read_ignores(root);
    let report = arch_core::check::check(root, &doc, &ignores);
    Some((doc, report, hash))
}

fn model_json(root: &Path) -> String {
    let Some((doc, report, hash)) = load(root) else {
        let src = arch_core::read_config(&root.join(ARCH_FILE)).unwrap_or_default();
        let messages: Vec<String> = arch_core::load(&src)
            .1
            .iter()
            .filter(|d| d.severity == arch_core::Severity::Error)
            .map(|d| format!("dòng {}: {}", d.line, d.msg))
            .collect();
        return format!(
            r#"{{"error":{},"errors":{}}}"#,
            json::string("file luật đang có lỗi cú pháp"),
            json::strings(messages.iter().map(String::as_str)),
        );
    };

    let saved = layout::parse_saved(
        &arch_core::read_config(&root.join(LAYOUT_FILE)).unwrap_or_default(),
    );
    // Hộp kéo tay (có trong `saved`) được đánh dấu, để bố cục ELK giữ chỗ cho nó.
    let places = (layout::place(&doc, &saved), saved);
    let baseline = arch_core::baseline::parse(
        &arch_core::read_config(&root.join(arch_core::baseline::BASELINE_FILE)).unwrap_or_default(),
    );

    let mut nodes = Vec::new();
    for c in &doc.components {
        let kind = if c.external { "external" } else { "component" };
        nodes.push(node_json(&c.name, kind, &c.paths.join(", "), &c.meta, &places));
    }
    for s in &doc.stores {
        nodes.push(node_json(&s.name, "store", &s.tables.join(", "), &s.meta, &places));
    }
    for a in &doc.apis {
        nodes.push(node_json(&a.name, "api", &a.symbols.join(", "), &a.meta, &places));
    }
    let svc = |name: &str| format!("{}{name}", layout::SERVICE_PREFIX);
    for s in &doc.services {
        let from = if s.sources.is_empty() { String::new() } else { s.sources_text() };
        let sub = match (from.is_empty(), s.runs.is_empty()) {
            (_, false) if from.is_empty() => s.runs.join(", "),
            (_, false) => format!("{from} · {}", s.runs.join(", ")),
            _ => from,
        };
        nodes.push(node_json(&svc(&s.name), "service", &sub, &s.meta, &places));
    }
    // Lối vào từ ngoài: một nút riêng khi có `link Internet -> …`.
    // Cả khi chưa có link nào mà đã có vi phạm từ Internet: cạnh đỏ cần nút.
    let internet = arch_core::model::INTERNET;
    if let Some(meta) = doc
        .links
        .iter()
        .find(|l| l.from == internet)
        .map(|l| l.meta.clone())
        .or_else(|| report.violations.iter().any(|v| v.from == internet).then(Default::default))
    {
        nodes.push(node_json(&svc(internet), "service", "lối vào từ ngoài", &meta, &places));
    }

    let edges: Vec<String> = doc
        .rules
        .iter()
        .flat_map(|r| {
            let kind = if r.kind == arch_core::model::RuleKind::Allow { "allow" } else { "deny" };
            let from = r.from.as_str().to_string();
            let status = r.meta.status.as_str();
            let line = r.meta.line;
            r.to.iter().map(move |t| {
                format!(
                    r#"{{"from":{},"to":{},"kind":{},"status":{},"line":{line}}}"#,
                    json::string(&from),
                    json::string(t.as_str()),
                    json::string(kind),
                    json::string(status),
                )
            })
        })
        .chain(doc.links.iter().flat_map(|l| {
            let status = l.meta.status.as_str();
            let line = l.meta.line;
            let from = svc(&l.from);
            l.to.iter().map(move |t| {
                format!(
                    r#"{{"from":{},"to":{},"kind":"link","status":{},"line":{line}}}"#,
                    json::string(&from),
                    json::string(&svc(t)),
                    json::string(status),
                )
            })
        }))
        .chain(doc.services.iter().flat_map(|s| {
            let status = s.meta.status.as_str();
            let line = s.meta.line;
            let from = svc(&s.name);
            s.runs.iter().map(move |c| {
                format!(
                    r#"{{"from":{},"to":{},"kind":"runs","status":{},"line":{line}}}"#,
                    json::string(&from),
                    json::string(c),
                    json::string(status),
                )
            })
        }))
        .collect();

    // Cùng các cặp ấy, để định tuyến đường nối.
    let edge_pairs: Vec<(String, String)> = doc
        .rules
        .iter()
        .flat_map(|r| {
            let from = r.from.as_str().to_string();
            r.to.iter().map(move |t| (from.clone(), t.as_str().to_string()))
        })
        .chain(doc.links.iter().flat_map(|l| l.to.iter().map(move |t| (svc(&l.from), svc(t)))))
        .chain(doc.services.iter().flat_map(|s| s.runs.iter().map(move |c| (svc(&s.name), c.clone()))))
        .collect();

    let boundaries: Vec<String> = doc
        .boundaries
        .iter()
        .map(|b| {
            format!(
                r#"{{"name":{},"contains":{}}}"#,
                json::string(&b.name),
                json::strings(b.contains.iter().map(String::as_str)),
            )
        })
        .collect();

    // Vi phạm của tầng hạ tầng xuất phát từ node service.
    let violation_ends = |v: &arch_core::check::Violation| match v.reason {
        Reason::NotLinked => (svc(&v.from), svc(&v.to)),
        Reason::NotRun => (svc(&v.from), v.to.clone()),
        _ => (v.from.clone(), v.to.clone()),
    };
    let finder = arch_core::scan::enclosing::Finder::new(root);
    let violations: Vec<String> = report
        .violations
        .iter()
        .map(|v| {
            format!(
                r#"{{"from":{},"to":{},"file":{},"line":{},"spec":{},"via":{},"count":{},"rule":{},"hint":{},"baselined":{},"function":{}}}"#,
                json::string(&violation_ends(v).0),
                json::string(&violation_ends(v).1),
                json::string(&v.file),
                v.line,
                json::string(&v.spec),
                json::string(match v.via {
                    Via::Import => "import",
                    Via::Symbol => "symbol",
                    Via::Table => "table",
                    Via::Ffi => "ffi",
                    Via::Network => "network",
                    Via::Entry => "entry",
                    Via::Rpc => "rpc",
                    Via::Queue => "queue",
                    Via::Pipeline => "pipeline",
                }),
                v.count,
                json::string(&v.rule),
                json::string(&v.hint),
                baseline.contains(&arch_core::baseline::key(v)),
                finder.at(&v.file, v.line).map_or("null".to_string(), |f| json::string(&f)),
            )
        })
        .collect();

    // Cảnh báo của tầng hạ tầng, viết sẵn thành câu: giao diện chỉ việc hiện.
    let card = |title: String, detail: String| {
        format!(r#"{{"title":{},"detail":{}}}"#, json::string(&title), json::string(&detail))
    };
    let deploy: Vec<String> = report
        .deploy_unread
        .iter()
        .map(|u| card(format!("chưa đọc được {}", u.file), u.why.clone()))
        .chain(report.entry_unknown.iter().map(|(s, why)| {
            card(format!("không rõ điểm vào của service {s}"), format!("{why} — `runs` chỉ được kiểm theo cạnh import"))
        }))
        .chain(report.links_unseen.iter().map(|(from, to, line)| {
            card(format!("link {from} -> {to}"), format!("system.arch:{line} — không cấu hình nào cho thấy cạnh này"))
        }))
        .chain(report.links_blocked.iter().map(|(from, to, line)| {
            card(format!("link {from} -> {to} bị chặn"), format!("system.arch:{line} — NetworkPolicy chặn mọi đường giữa hai service"))
        }))
        .chain(report.services_undeclared.iter().map(|(file, line, name)| {
            card(format!("service {name} chưa khai"), format!("{file}:{line} — thêm `service ... from compose:{name}`, `from k8s:{name}` hay `from tf:{name}`"))
        }))
        .collect();

    let missing: Vec<String> = report
        .missing
        .iter()
        .map(|m| {
            format!(
                r#"{{"name":{},"source":{},"line":{},"hint":{}}}"#,
                json::string(&m.name),
                json::string(&m.source),
                m.line,
                json::string(&m.hint),
            )
        })
        .collect();

    let vacuous: Vec<String> = report
        .vacuous
        .iter()
        .map(|v| {
            format!(
                r#"{{"name":{},"source":{},"line":{},"files":{},"of":{},"byDeclaration":{}}}"#,
                json::string(&v.name),
                json::string(&v.source),
                v.line,
                v.files,
                v.of,
                v.by_declaration,
            )
        })
        .collect();

    let unproven: Vec<String> = report
        .unproven
        .iter()
        .map(|(name, why)| {
            format!(
                r#"{{"name":{},"why":{}}}"#,
                json::string(name),
                json::string(why.describe())
            )
        })
        .collect();

    let (proposals, _) = protocol::parse_proposals(
        &arch_core::read_config(&root.join(PROPOSALS_FILE)).unwrap_or_default(),
    );
    let pending: Vec<String> = proposals
        .iter()
        .map(|p| {
            format!(
                r#"{{"id":{},"intent":{},"statement":{},"reason":{},"origin":{},"date":{}}}"#,
                json::string(&p.id),
                json::string(p.intent.keyword()),
                json::string(&p.statement),
                json::string(&p.reason),
                json::string(p.origin.as_deref().unwrap_or("")),
                json::string(&p.date),
            )
        })
        .collect();

    // Mọi khai báo kèm nguyên văn, để giao diện sửa được cả những thứ không
    // vẽ thành hộp (flow, contract, invariant, verify…) và gửi kèm `expect`.
    let decls: Vec<String> = crate::edit::declarations(&arch_core::read_config(&root.join(ARCH_FILE)).unwrap_or_default())
        .iter()
        .map(|d| {
            format!(
                r#"{{"line":{},"keyword":{},"text":{},"locked":{}}}"#,
                d.line,
                json::string(&d.keyword),
                json::string(&d.text),
                d.locked
            )
        })
        .collect();

    // Đường nối vuông góc cho mọi cặp được vẽ, tính trên toạ độ cuối (kể cả
    // hộp kéo tay) nên không xuyên qua hộp nào.
    let mut pairs: Vec<(String, String)> = edge_pairs;
    pairs.extend(report.violations.iter().map(violation_ends));
    let routes: Vec<String> = layout::route(&places.0, &pairs)
        .iter()
        .map(|((from, to), points)| {
            let points: Vec<String> = points.iter().map(|p| format!("[{:.1},{:.1}]", p.x, p.y)).collect();
            format!(r#"{{"from":{},"to":{},"points":[{}]}}"#, json::string(from), json::string(to), points.join(","))
        })
        .collect();

    format!(
        r#"{{"archHash":{},"decls":[{}],"nodes":[{}],"edges":[{}],"routes":[{}],"boundaries":[{}],"violations":[{}],"missing":[{}],"vacuous":[{}],"unproven":[{}],"deploy":[{}],"proposals":[{}],"stats":{{"files":{},"checked":{},"unchecked":{}}}}}"#,
        json::string(&hash),
        decls.join(","),
        nodes.join(","),
        edges.join(","),
        routes.join(","),
        boundaries.join(","),
        violations.join(","),
        missing.join(","),
        vacuous.join(","),
        unproven.join(","),
        deploy.join(","),
        pending.join(","),
        report.files_scanned,
        json::strings(report.checked.iter().map(String::as_str)),
        json::strings(report.unchecked.iter().map(String::as_str)),
    )
}

fn node_json(
    name: &str,
    kind: &str,
    sub: &str,
    meta: &arch_core::model::Meta,
    places: &(std::collections::BTreeMap<String, Point>, layout::Saved),
) -> String {
    let point = places.0.get(name).copied().unwrap_or(Point { x: 48.0, y: 48.0 });
    format!(
        r#"{{"name":{},"kind":{},"sub":{},"status":{},"owner":{},"line":{},"x":{:.0},"y":{:.0},"pinned":{}}}"#,
        json::string(name),
        json::string(kind),
        json::string(sub),
        json::string(meta.status.as_str()),
        json::string(if meta.owner == Owner::Ai { "ai" } else { "human" }),
        meta.line,
        point.x,
        point.y,
        places.1.contains_key(name),
    )
}

// ---------- thao tác ----------

fn field(body: &str, key: &str) -> Option<String> {
    jsonc::parse(body)?.get(key)?.as_str().map(str::to_string)
}

fn save_position(root: &Path, body: &str) -> Result<(), String> {
    let name = field(body, "name").ok_or("thiếu `name`")?;
    let x = layout::coordinate(&field(body, "x").ok_or("thiếu `x`")?).ok_or("x không phải số hữu hạn")?;
    let y = layout::coordinate(&field(body, "y").ok_or("thiếu `y`")?).ok_or("y không phải số hữu hạn")?;

    let path = root.join(LAYOUT_FILE);
    let mut saved = layout::parse_saved(&arch_core::read_for_update(&path)?);
    saved.insert(name, Point { x, y });
    arch_core::write_atomic(&path, &layout::render_saved(&saved)).map_err(|e| e.to_string())
}

/// Đổi trạng thái một phần tử ngay trên sơ đồ — đây là nút khoá.
///
/// Sửa đúng dòng của phần tử đó trong `system.arch`, giữ nguyên mọi dòng khác.
/// Như mọi thay đổi luật khác: bắt buộc lý do, để lại mục `SỬA` trong
/// `decisions.md` — khoá hay mở khoá là quyết định kiến trúc, agent cần biết vì sao.
fn set_status(root: &Path, body: &str) -> Result<(), String> {
    let name = field(body, "name").ok_or("thiếu `name`")?;
    let wanted = field(body, "status").ok_or("thiếu `status`")?;
    let reason = one_line(&field(body, "reason").unwrap_or_default());
    if reason.is_empty() {
        return Err("phải ghi lý do cho mọi thay đổi luật".into());
    }
    let status = match wanted.as_str() {
        "#draft" => Status::Draft,
        "#proposed" => Status::Proposed,
        "#accepted" => Status::Accepted,
        "#locked" => Status::Locked,
        other => return Err(format!("trạng thái không hợp lệ: {other}")),
    };

    let path = root.join(ARCH_FILE);
    let src = arch_core::read_config(&path).ok_or("không đọc được file luật")?;
    let (doc, _) = arch_core::load(&src);
    // `svc:Api` là service Api; tên trần không bao giờ là service, kể cả khi
    // có `component Api` trùng tên.
    let (service, key) = match name.strip_prefix(layout::SERVICE_PREFIX) {
        Some(k) => (true, k),
        None => (false, name.as_str()),
    };
    let element = doc
        .elements()
        .into_iter()
        .find(|e| e.key == key && (e.kind == "service") == service)
        .ok_or_else(|| format!("không có phần tử nào tên `{name}`"))?;

    let index = element.line.checked_sub(1).ok_or("phần tử không có số dòng")?;
    // Đã ở đúng trạng thái đó: không có gì để ghi, cũng không có gì để kể.
    // (So trạng thái chứ không so dòng: viết lại dòng có thể đổi khoảng trắng.)
    if element.status == status {
        return Ok(());
    }
    // Chỉ thay đúng đoạn byte của dòng đó: mọi byte khác — `\r\n`, BOM, dòng
    // cuối không xuống dòng — giữ nguyên, như `/api/edit`. Đếm dòng giống
    // `str::lines`, là cách bộ đọc luật đánh số dòng.
    let mut start = 0;
    let mut rows = src.split_inclusive('\n');
    for _ in 0..index {
        start += rows.next().ok_or("số dòng vượt ngoài file")?.len();
    }
    let raw = rows.next().ok_or("số dòng vượt ngoài file")?;
    let raw = raw.strip_suffix('\n').unwrap_or(raw);
    let old = raw.strip_suffix('\r').unwrap_or(raw).to_string();
    let new = arch_core::parser::rewrite_annotations(&old, element.owner, status);
    let updated = format!("{}{new}{}", &src[..start], &src[start + old.len()..]);
    // Không ghi nếu kết quả hỏng: thà không làm gì còn hơn làm hỏng file luật.
    if let Some(d) = arch_core::load(&updated)
        .1
        .iter()
        .find(|d| d.severity == arch_core::Severity::Error)
    {
        return Err(format!("sửa xong thì file luật hỏng: {}", d.msg));
    }
    // Đọc nhật ký trước khi ghi luật: nhật ký không ghi được (symlink…) thì
    // luật cũng chưa đổi, không để lại thay đổi không dấu vết.
    let log = arch_core::read_for_update(&root.join(DECISIONS_FILE))?;
    arch_core::write_atomic(&path, &updated).map_err(|e| e.to_string())?;
    let summary = format!("đổi trạng thái `{name}` thành {wanted}");
    record(root, log, summary, &[old], &[new], reason)
}

/// Lý do gộp thành một dòng: xuống dòng trong lý do sẽ chèn được một mục giả
/// vào nhật ký.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Thêm một mục `SỬA` vào `decisions.md` (nội dung cũ là `log`).
///
/// Dòng đầu là mô tả (agent và `parse_decisions` đọc dòng này), sau đó là các
/// dòng trước và sau, lùi vào để không dòng nào mở đầu bằng `##` hay `**` mà
/// làm lệch mục.
fn record(
    root: &Path,
    mut log: String,
    summary: String,
    before: &[String],
    after: &[String],
    reason: String,
) -> Result<(), String> {
    let mut statement = summary;
    if !before.is_empty() || !after.is_empty() {
        statement.push('\n');
        for line in before {
            statement.push_str(&format!("\n    - {line}"));
        }
        for line in after {
            statement.push_str(&format!("\n    + {line}"));
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let decision = protocol::Decision {
        date: protocol::today(),
        verdict: protocol::Verdict::Edited,
        id: protocol::edit_id(&statement, nanos),
        statement,
        by: crate::proto::whoami(root),
        reason,
    };
    if log.is_empty() {
        log.push_str(protocol::DECISIONS_HEADER);
    }
    log.push_str(&protocol::render_decision(&decision));
    arch_core::write_atomic(&root.join(DECISIONS_FILE), &log).map_err(|e| e.to_string())
}

/// Thân trả lời khi thao tác bị từ chối. `why` để giao diện biết nên hỏi gì
/// tiếp (xác nhận luật khoá, xoá kèm, tải lại); `refs` là các dòng liên quan.
fn failure(error: &str, why: &str, refs: &[String]) -> String {
    format!(
        r#"{{"ok":false,"error":{},"why":{},"refs":{}}}"#,
        json::string(error),
        json::string(why),
        json::strings(refs.iter().map(String::as_str)),
    )
}

/// Sửa sơ đồ: thêm, sửa, xoá, đổi tên khai báo; nối, gỡ mũi tên.
///
/// Phần tính bản mới ở `edit.rs`. Ở đây chỉ còn ba việc: bắt buộc lý do,
/// ghi nguyên tử, và để lại dấu vết trong `decisions.md` như `accept` —
/// agent đọc file đó để biết vì sao luật đổi.
fn edit(root: &Path, body: &str) -> Result<(), (&'static str, String)> {
    let bad = |e: &str| ("400 Bad Request", failure(e, "bad", &[]));
    let req = jsonc::parse(body).ok_or_else(|| bad("thân yêu cầu không phải JSON"))?;
    let reason = one_line(req.get("reason").and_then(jsonc::Value::as_str).unwrap_or(""));
    if reason.is_empty() {
        return Err(bad("phải ghi lý do cho mọi thay đổi luật"));
    }

    let path = root.join(ARCH_FILE);
    // File rỗng là hợp lệ: vẽ sơ đồ từ đầu bắt đầu từ đó.
    let src = arch_core::read_for_update(&path).map_err(|e| bad(&e))?;
    let done = crate::edit::apply(&src, &req).map_err(|r| {
        let (status, why) = match r.why {
            crate::edit::Why::Bad => ("400 Bad Request", "bad"),
            crate::edit::Why::Stale => ("409 Conflict", "stale"),
            crate::edit::Why::Locked => ("409 Conflict", "locked"),
            crate::edit::Why::Referenced => ("409 Conflict", "referenced"),
        };
        (status, failure(&r.msg, why, &r.refs))
    })?;

    let log = arch_core::read_for_update(&root.join(DECISIONS_FILE)).map_err(|e| bad(&e))?;
    arch_core::write_atomic(&path, &done.text).map_err(|e| bad(&e.to_string()))?;
    record(root, log, done.summary, &done.before, &done.after, reason).map_err(|e| bad(&e))?;

    // Đổi tên thì hộp giữ chỗ cũ trên sơ đồ. Hỏng ở đây chỉ làm hộp xếp lại,
    // luật đã ghi xong, nên không báo lỗi.
    if let Some((old, new)) = done.moved {
        let layout_path = root.join(LAYOUT_FILE);
        if let Ok(text) = arch_core::read_for_update(&layout_path) {
            let mut saved = layout::parse_saved(&text);
            if let Some(point) = saved.remove(&old) {
                saved.insert(new, point);
                let _ = arch_core::write_atomic(&layout_path, &layout::render_saved(&saved));
            }
        }
    }
    Ok(())
}

/// Duyệt hoặc từ chối một đề xuất, dùng lại đúng lệnh của `archctl`.
fn decide(root: &Path, body: &str) -> Result<(), String> {
    let id = field(body, "id").ok_or("thiếu `id`")?;
    let verdict = field(body, "verdict").ok_or("thiếu `verdict`")?;
    let reason = field(body, "reason").unwrap_or_default();
    if reason.trim().is_empty() {
        return Err("phải ghi lý do, kể cả khi duyệt".into());
    }
    let command = match verdict.as_str() {
        "accept" => "accept",
        "reject" => "reject",
        other => return Err(format!("phán quyết không hợp lệ: {other}")),
    };

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = std::process::Command::new(exe)
        .args([command, &id, "--reason", &reason, "--root"])
        .arg(root)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}
