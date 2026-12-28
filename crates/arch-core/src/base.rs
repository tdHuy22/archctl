//! Tiện ích nền: tìm gốc dự án, đọc file cấu hình có trần, ghi file nguyên tử, bỏ BOM,
//! băm SHA-256.
//!
//! Không biết gì về luật hay bộ quét, nên mọi phần đều được dùng. `lib.rs` nêu
//! lại các hàm này ở gốc crate (`arch_core::strip_bom`…).

use std::path::{Path, PathBuf};

pub const IGNORE_FILE: &str = ".arch/.archignore";

/// Trên mức này thì không dò nữa.
///
/// Bộ dò giữ cả dãy token trong bộ nhớ, nên một bundle đã minify 32 MB ngốn
/// hơn một gigabyte. Công cụ này chạy trong vòng lặp của agent và trong CI có
/// hạn mức bộ nhớ, nên con số đó là một lần bị giết chứ không phải một lần
/// chạy chậm.
///
/// Một file nguồn do người viết gần như không bao giờ tới mức này, còn file
/// sinh ra ở cỡ đó thì không chứa thông tin kiến trúc nào.
pub const MAX_FILE_BYTES: u64 = 4 << 20;

/// Bỏ dấu BOM đầu file.
///
/// Trình soạn thảo trên Windows hay ghi UTF-8 kèm BOM. Ba byte đó dính vào
/// token đầu tiên và làm mọi bộ đọc hỏng ngay dòng 1 — tệ nhất là thông báo
/// lỗi khi đó tự mâu thuẫn: "từ khoá không nhận ra: `component`".
///
/// Áp ở từng bộ đọc chứ không ở từng chỗ gọi `read_to_string`: như vậy nó
/// đúng cả khi chuỗi tới từ nơi khác, không chỉ từ đĩa.
pub fn strip_bom(src: &str) -> &str {
    src.strip_prefix('\u{feff}').unwrap_or(src)
}

/// Một file cấu hình do repo kiểm soát (`Cargo.toml`, `go.mod`, `tsconfig.json`,
/// `.archignore`…): chỉ file thường, không qua symlink, tối đa trần cỡ file
/// của bộ quét. Git commit được symlink, nên `Cargo.toml -> /dev/zero` từng làm
/// mọi lần `check` đọc mãi không dừng (claude-security F14).
pub fn read_config(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(MAX_FILE_BYTES + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_FILE_BYTES).then_some(text)
}

/// Mẫu glob trong `.arch/.archignore`. Thiếu file thì danh sách rỗng.
pub fn read_ignores(root: &Path) -> Vec<String> {
    let text = read_config(&root.join(IGNORE_FILE)).unwrap_or_default();
    strip_bom(&text)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Đường dẫn file luật, tính từ gốc dự án.
pub const ARCH_FILE: &str = ".arch/system.arch";

/// Ghi file một cách nguyên tử: ra file tạm cùng thư mục, rồi đổi tên.
///
/// `fs::write` cắt file về rỗng trước khi ghi nội dung mới. Ai đọc đúng khoảng
/// giữa đó sẽ thấy một file luật rỗng hoặc dở dang — và "ai đó" ở đây là agent
/// đang chạy `archctl check`, hay `archctl serve` đang theo dõi file, hay một
/// lệnh `archctl` khác chạy song song. Đổi tên trong cùng một hệ thống file là
/// thao tác nguyên tử, nên người đọc chỉ thấy bản cũ hoặc bản mới.
///
/// File tạm mang số hiệu tiến trình và thời điểm, để hai tiến trình ghi cùng
/// lúc không giẫm lên file tạm của nhau.
pub fn write_atomic(path: &Path, body: &str) -> std::io::Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let stem = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = dir.join(format!(".{stem}.{}.{nanos}.tmp", std::process::id()));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Tìm gốc dự án: thư mục gần nhất đi lên có chứa `.arch/system.arch`.
///
/// Dừng ở ranh giới tin cậy, vì `verify` chạy lệnh trong file luật tìm được:
/// không đi lên quá gốc repo git (thư mục có `.git`), và chỉ nhận file luật ở
/// thư mục tổ tiên khi nó là của chính người chạy (hay root) và không phải
/// chỗ ai cũng ghi được. Người dùng khác trên máy đặt `/tmp/.arch/system.arch`
/// thì `archctl verify` chạy trong `/tmp/work` từng chạy lệnh của họ
/// (claude-security F15). Thư mục người dùng tự chỉ (`--root`, thư mục hiện
/// tại) là lựa chọn của họ, nên không kiểm: checkout trên ổ mà mọi thứ hiện
/// quyền 0777 (WSL `/mnt/c`) vẫn chạy được với `--root`.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().ok()?;
    let mut dir = start.clone();
    loop {
        if dir.join(ARCH_FILE).is_file() {
            return (dir == start || trusted_root(&dir)).then_some(dir);
        }
        if dir.join(".git").exists() || !dir.pop() {
            return None;
        }
    }
}

/// Gốc, `.arch/` và file luật đều là của người chạy hay root, và không phải
/// thứ mọi người ghi được: như `safe.directory` của git.
#[cfg(unix)]
fn trusted_root(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: `geteuid` không nhận đối số, không bao giờ lỗi.
    let me = unsafe { geteuid() };
    [dir.to_path_buf(), dir.join(".arch"), dir.join(ARCH_FILE)]
        .iter()
        .all(|p| std::fs::metadata(p).is_ok_and(|m| m.mode() & 0o002 == 0 && (m.uid() == me || m.uid() == 0)))
}

#[cfg(not(unix))]
fn trusted_root(_dir: &Path) -> bool {
    true
}

/// Đọc một file sắp được ghi lại. Chưa có thì rỗng; có mà [`read_config`]
/// không nhận (symlink, không phải file thường, quá cỡ) thì lỗi, để nơi gọi
/// không ghi đè nội dung nó chưa đọc được (review opus: `system.arch` là
/// symlink từng bị thay bằng file chỉ còn luật vừa duyệt).
pub fn read_for_update(path: &Path) -> Result<String, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("không đọc được `{}`: {e}", path.display())),
        Ok(_) => read_config(path).ok_or_else(|| {
            format!("`{}` là symlink, không phải file thường hay quá 4 MB: không ghi đè", path.display())
        }),
    }
}

/// SHA-256 (FIPS 180-4), viết bằng std vì crate không có dependency nào. Id
/// đề xuất do agent ghi phải gắn chặt với nội dung của nó: FNV 24 bit thì agent
/// dò được câu khác cùng id trong vài giây (review opus 2026-10-25). Dấu vân tay
/// của luật (`arch_hash` trong `model.rs`) cũng dùng nó.
pub mod sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    /// Digest 32 byte của `data`.
    fn digest(data: &[u8]) -> [u8; 32] {
        let mut h: [u32; 8] =
            [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
        let mut msg = data.to_vec();
        let bits = (data.len() as u64).wrapping_mul(8);
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bits.to_be_bytes());
        for block in msg.as_chunks::<64>().0 {
            let mut w = [0u32; 64];
            for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
                w[i] = u32::from_be_bytes(*word);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(v);
            }
        }
        let mut out = [0u8; 32];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }

    /// Chữ hex thường của digest.
    pub fn hex(data: &[u8]) -> String {
        digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn vector_chuan() {
            assert_eq!(super::hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
            assert_eq!(super::hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
            assert_eq!(
                super::hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
            );
            assert_eq!(
                super::hex(&[b'a'; 1_000_000]),
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
            );
        }
    }
}
