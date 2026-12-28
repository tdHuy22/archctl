# Uncertain imports are reported, not dropped

## Goal

Bộ quét không được im lặng khi nó không biết. Mỗi chỗ từng ghi là "còn sót" ở
`docs/check.md` phải ra đích đúng, hoặc ra dòng `⚠ CHƯA PHÂN GIẢI`.

## Behavior

| Trường hợp | Trước | Nay |
| --- | --- | --- |
| `redis::f()`, `redis` có thể tới từ `use serde::*` hay macro của gói ngoài, `Cargo.toml` không khai gói nào giống | im lặng | cảnh báo, chỉ khi có luật cấm `external` trùng tên |
| `gen! { redis }`, định nghĩa `gen!` có trong repo | coi là crate nếu `Cargo.toml` khai | khai triển macro rồi kết luận |
| `#[cfg(test)] use crate::mock::redis;` | che crate | cả hai là phụ thuộc |
| `use redis::X;` sau `mod redis;` | báo là crate `redis` | module |
| `pub use self::net::x::*;` ở file gốc, nơi khác viết `crate::Y` | file gốc | file khai `Y`; nhiều glob theo `cfg` thì mọi file khai nó |
| `crate::k::net::x`, `mod k { pub use crate::net; }` viết ở file gốc | file gốc | `net/x.rs` |
| `#[path = "net/x.rs"] mod zed;` (cả `cfg_attr`, cả hai nhánh `cfg`) | im lặng | file thật; `super`, `self` viết trong file đó tính từ module chứa nó |
| Macro trong repo nhận `redis` rồi viết `redis::open()` | im lặng | phụ thuộc ở dòng gọi macro; quá trần thì cảnh báo |
| Macro của gói ngoài nhận `redis`, `Cargo.toml` khai `redis`, rồi `redis::f()` | báo là crate | cảnh báo: có thể là `mod redis` do macro sinh |
| `#[cfg(any())] use a as k;`, hai nhánh `x` và `not(x)` nối nhau | tính cả | bỏ nhánh không bao giờ có |
| `use crate::sys::Conn` viết trong `sys/unix.rs`, `sys` đặt ở hai file theo `cfg` | một file, có thể sai nhánh | chỉ nhánh có mặt cùng file đó |
| File đặt ở nhiều crate viết `crate::api` | một crate | mọi crate chứa nó |
| `mod` hay `super::x::f()` do macro khai ở file khác sinh ra | `⚠`, hay tính cho file khai macro | file thật, tính cho file gọi macro |
| Đích chỉ có khi `cfg(test)`, gọi từ crate khác trong gói | tính cả | bỏ: thư viện mà crate khác dùng không có `cfg(test)` |
| `package = """redis"""` | im lặng | tên gói |
| Template, chú thích JS không có chỗ đóng | im lặng | cảnh báo, kèm dòng |
| Tên trùng crate chỉ có ở một cấu hình (`#[cfg]`, macro tự thêm `#[cfg(test)]`), crate không khai | im lặng, hay báo là crate | cảnh báo, chỉ khi có luật cấm tên đó |
| Chữ JSX có nháy, backtick, `/*` | nuốt mã phía sau | là chữ |

`check --strict` tính cảnh báo là trượt, nên repo đang xanh có thể đỏ khi gặp hai
dòng cảnh báo mới. Cách tắt đúng: viết rõ `use ::tên;` hay `use gói::tên;`.

## Constraints

- Không đọc `~/.cargo/registry`: kết quả không được khác nhau giữa các máy.
- Không thêm dependency; mã đối kháng chạy theo độ dài file. Khai triển macro có
  trần bước theo cỡ file (`file_fuel`) và cho cả repo (`REPO_FUEL`), hết thì coi là không
  đọc được.
- `check` cả repo, `check <file>` và hook phải ra cùng kết quả cho một file.
- `#[path]` chỉ trỏ tới file trong repo: chuẩn hóa bằng chữ, vượt gốc repo hay đường
  dẫn tuyệt đối thì bỏ. Không đọc nội dung nào khác ngoài mã Rust ở đó.
- Bỏ một cặp nhánh `cfg` chỉ khi chắc chắn chúng không cùng có, và chỉ trong một
  crate: `feature`, `test` khác nhau theo crate.
- JS/TS: không mất import nào so với bản trước trên bộ repo ở máy.

## Check

`cargo test -p arch-core --test rustmap --test check --test scan --test resolve`, và so bản cũ
với bản mới bằng `scan --json` trên các repo ở máy.
