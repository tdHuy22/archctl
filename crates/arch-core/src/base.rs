//! Tiện ích nền: đọc file cấu hình của repo có trần, bỏ BOM, băm SHA-256.
//!
//! Không biết gì về luật hay bộ quét, nên mọi phần đều được dùng. `lib.rs` nêu
//! lại các hàm này ở gốc crate (`arch_core::strip_bom`…).

use std::path::Path;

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
