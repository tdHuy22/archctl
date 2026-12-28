# Cut the codebase

Mục tiêu bạn đặt ngày 28/12/2026: "nghĩ cách cắt 80% codebase mà chính xác và nhanh hơn". File này chỉ là
phương án kèm số đo; chưa xóa tính năng nào.

## Measured size

Đo ở `c6518b6`: 74.654 dòng, trong đó 43.926 dòng mã (không tính dòng trống, chú thích, test).

| Phần | Dòng mã | Tỉ lệ |
| --- | --- | --- |
| Bộ quét hạ tầng (k8s, Helm, Kustomize, Compose, Dockerfile, Terraform, gRPC, hàng đợi, pipeline, FFI, YAML) | 19.687 | 45% |
| Lõi (parser, check, discover, verify, layout, diff…) | 9.363 | 21% |
| Phân giải import và đọc cấu hình build C/C++ | 4.249 | 10% |
| Ngôn ngữ ngoài Rust | 4.231 | 10% |
| CLI, `serve`, giao diện, cài đặt | 4.167 | 9% |
| Bộ quét Rust | 2.229 | 5% |

80% của 43.926 là khoảng 35.100 dòng: phải còn dưới 8.800 dòng.

## Findings

Ba agent đọc riêng từng phần, số là ước lượng của họ:

| Cách | Cắt được | Mất gì |
| --- | --- | --- |
| Giữ nguyên tính năng, gộp mã trùng và bảng | khoảng 10% (9–16% tùy phần) | không |
| Thay phần Rust bằng bản đồ module theo crate | đang đo ở nhánh `feat/rust-crate-map` | không |
| Đọc YAML do `helm template`, `kustomize build` sinh ra thay vì tự dựng | khoảng 5.000 | hook và `check` không chạy ngay sau khi cài; phải có lệnh sinh trước |
| Đọc `terraform show -json` thay vì tính HCL | khoảng 575 | không kiểm được khi chưa `terraform plan` |
| Bỏ sửa sơ đồ trong `serve` | khoảng 3.700 | **+ Thêm**, **Nối mũi tên**, ô chữ |
| Bỏ đồ thị pipeline ML | khoảng 1.660 | cạnh giữa các bước pipeline |
| Bỏ gRPC | khoảng 1.000 | cạnh client và server gRPC |
| Bỏ `init --from-code` | khoảng 1.480 | dựng nháp từ mã có sẵn |
| Bỏ luật k8s viết trong Terraform, notebook, tên hàm trong báo cáo | khoảng 1.400 | ba tính năng đó |

Cắt 80% mà giữ đủ tính năng là không làm được: phần trùng nhau chỉ khoảng 10%.
