# Cut the codebase

Mục tiêu bạn đặt ngày 28/12/2026: "nghĩ cách cắt 80% codebase mà chính xác và nhanh hơn". File này là
phương án kèm số đo. `main` chưa bỏ tính năng nào.

## Answer

- Giữ đủ tính năng thì chỉ cắt được khoảng 10%: đó là phần mã trùng nhau.
- Bỏ mọi thứ ngoài lõi "đọc import, xét luật" thì cắt được **69%**, đã dựng và đo ở nhánh
  `proto/core-only` (commit cuối `4b78b58`; nhánh không giữ lại). Độ đúng của phần còn lại không đổi, chạy nhanh hơn.
- Tới 80% phải bỏ thêm một thứ của chính lõi: bớt ngôn ngữ, bớt độ đúng của Rust, hay nhận
  dependency. Cách nào cũng trái "chính xác hơn" hoặc luật `no_deps`.

Đề xuất: làm tới mức 69%, dừng ở đó, và thay bộ quét hạ tầng bằng một file dữ kiện (xem dưới).

## Measured size

Dòng mã, không tính dòng trống, chú thích, test.

| Bản | Dòng mã | So với `c6518b6` |
| --- | --- | --- |
| `c6518b6`, trước bản đồ module Rust | 43.926 | |
| Nhánh `feat/rust-crate-map` | 43.531 | −0,9% |
| `proto/core-only` | 13.493 | −69% |
| Mốc 80% | 8.785 | −80% |

Ở `c6518b6`:

| Phần | Dòng mã | Tỉ lệ |
| --- | --- | --- |
| Bộ quét hạ tầng (k8s, Helm, Kustomize, Compose, Dockerfile, Terraform, gRPC, hàng đợi, pipeline, FFI, YAML) | 19.687 | 45% |
| Lõi (parser, check, discover, verify, layout, diff…) | 9.363 | 21% |
| Phân giải import và đọc cấu hình build C/C++ | 4.249 | 10% |
| Ngôn ngữ ngoài Rust | 4.231 | 10% |
| CLI, `serve`, giao diện, cài đặt | 4.167 | 9% |
| Bộ quét Rust | 2.229 | 5% |

## Done: deployment part on its own

29/12/2026, bạn bảo tách phần triển khai thành phần riêng, chỉ chạy khi có liên quan. Đã làm: component
`Deploy` (`crates/arch-core/src/deploy/**`, khoảng 18.100 dòng kể cả chú thích và test) và phần xét
(`check/deployed.rs`). Phần đọc mã bị luật cấm gọi vào nó. Tổng số dòng không giảm; tốc độ không đổi đo
được, vì từ trước cấu hình đã chỉ được nạp khi luật có `service`. Được: muốn bỏ hay đưa ra ngoài sau này
thì chỉ còn một ranh giới để cắt.

## Prototype: core only

Nhánh `proto/core-only`, dựng từ `d9c44ff`. Clippy sạch, 501 test đạt (trước 1.049; phần chênh là test
của tính năng đã bỏ).

| Bỏ | Dòng mã |
| --- | --- |
| Bộ quét triển khai (Compose, k8s, Helm, Kustomize, Dockerfile, Terraform) | 15.260 |
| gRPC, hàng đợi, pipeline, FFI | 4.890 |
| `serve`, sửa sơ đồ trên trình duyệt | 2.503 |
| Phần của `check.rs` chỉ phục vụ các thứ trên | 2.194 |
| `init --from-code`, xếp chỗ sơ đồ | 1.632 |
| Phần của `main.rs` chỉ phục vụ các thứ trên | 1.115 |
| Notebook, tên hàm trong báo cáo | 808 |
| Mảnh nhỏ ở các file còn lại | 1.075 |

| Đo | Trước | Chỉ lõi |
| --- | --- | --- |
| Cỡ file chạy | 5,4 MB | 1,4 MB |
| Vi phạm trên 87 gói Rust | 54.696 | 54.689, thiếu 7 đều là cạnh FFI |
| Import đọc được ở cây lớn nhất trên máy | 262.938 | 262.938, không lệch |
| Giờ CPU cho 87 gói Rust | 11,2 giây (bản nhánh `feat/rust-crate-map`) | 8,7 giây |
| `check` cả repo archctl | 0,25 giây | 0,17 giây |

Số giờ đo khi máy còn việc khác, chỉ để so tương đối.

Mất hẳn: luật `service`, `link` (thành lỗi cú pháp), cạnh gRPC, hàng đợi, pipeline, FFI, notebook, tên hàm
trong báo cáo, giao diện `serve`, `init --from-code`.

## Usage on this machine

10 repo của bạn quét ngày 28/12/2026:

| Tính năng | Có dùng |
| --- | --- |
| Cấu hình triển khai mà archctl đọc được | không repo nào |
| Hàng đợi | 7 chỗ, 2 repo |
| Pipeline | 15 cạnh, 2 repo |
| `.proto` | 2 repo |
| FFI | 4 repo |
| `.arch/system.arch` | chỉ archctl và ba ví dụ của nó |

## Facts file: replacement for the deployment scanners

archctl không tự hiểu Compose, Helm, Terraform nữa. Mỗi repo có một script nhỏ ghi các mối nối ra
`.arch/facts/*.json`; archctl xét luật trên đó như trên import.

```json
{
  "inputs": { "docker-compose.yml": "<băm nội dung>" },
  "edges": [{ "from": "svc:web", "to": "svc:db", "file": "docker-compose.yml", "line": "9", "why": "depends_on" }]
}
```

Đã thử với một file Compose có 2 vi phạm: bắt đúng cả 2 như bộ quét hiện tại. Cần 65 dòng trong archctl,
khoảng 20 dòng nối vào `check`, script 25 dòng. Mã thử: `.agent/plan/facts-demo/` ở commit `4b78b58`.

- `inputs` đổi mà chưa chạy lại script: `⚠`, và `--strict` trượt.
- archctl không chạy script nào, đúng luật "không chạy build của repo trong `check`".
- **Rủi ro:** script sót thì không ai biết. Bản script đầu tiên sót một vi phạm, chỉ lộ ra nhờ so với bộ quét
  cũ. Mỗi script phải có ca thử riêng; mất bộ quét thì mất cả thứ để so.
- **Mất:** luật `runs` (service nào được chạy phần mã nào).
- Chưa thử với Helm, Kubernetes, Terraform.

## What each lever costs

| Cách | Còn lại (ước lượng) | Trái với |
| --- | --- | --- |
| Chỉ gộp mã trùng, giữ đủ tính năng | khoảng 39.000 | không |
| Chỉ lõi (đã đo) | 13.493 | bỏ các tính năng ở trên |
| Chỉ lõi, gộp mã trùng | khoảng 12.000 | như trên |
| Thêm: Rust chỉ đọc `use`, bỏ macro, `cfg`, bản đồ module | khoảng 9.000 | "chính xác hơn": `crate::b::g()` lại lọt luật |
| Thêm: bỏ C/C++ và Java | khoảng 11.400 | bỏ ba ngôn ngữ |
| Thêm: dùng `syn`, `oxc` thay bộ tách token | chưa đo | luật `no_deps`, binary lớn hơn |

Muốn dưới 8.785 dòng thì phải làm cả hai dòng "Thêm" đầu cùng lúc, hoặc nhận dependency.

## Milestones, if approved

Mỗi mốc một nhánh, gộp riêng, dừng ở mốc nào cũng dùng được.

| Mốc | Việc | Xong khi |
| --- | --- | --- |
| 1 | Đọc `.arch/facts/*.json`, script mẫu cho Compose | ca Compose ra cùng vi phạm với bộ quét cũ; `inputs` đổi thì `check --strict` trượt |
| 2 | Bỏ bộ quét triển khai, luật `service`, `link` | `cargo test --workspace`; 87 gói Rust và ba ví dụ không mất vi phạm nào ngoài các cạnh đã nêu |
| 3 | Bỏ gRPC, hàng đợi, pipeline, FFI | như trên |
| 4 | Bỏ `serve` phần sửa sơ đồ, `init --from-code`, notebook | như trên |
| 5 | Gộp mã trùng | số vi phạm không đổi, còn khoảng 12.000 dòng |

## Decisions for you

1. Có bỏ hẳn bộ quét hạ tầng không (mốc 2, 3)? Đây là 45% mã, và máy này chưa repo nào dùng phần triển khai.
2. Có giữ `serve` không? Bỏ thì mất sơ đồ trên trình duyệt; `export` vẫn còn.
3. Repo đang công khai, đã có bản phát hành: bỏ luật `service`, `link` là đổi không tương thích, nên phải lên `0.2.0`.
