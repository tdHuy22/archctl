# archctl

Sơ đồ kiến trúc là luật. AI viết mã. Bộ kiểm chứng đứng giữa.
Mô tả sản phẩm ở [README.md](README.md); file này chỉ ghi trạng thái công việc.

## §0 Đang ở đâu, việc tiếp theo

Cập nhật 2026-12-29. `origin/main` có phần Rust theo bản đồ crate (gộp 29/12/2026). Số bản 0.1.2.

### Việc mở

Mục tiêu đang làm (bạn đặt 28/12/2026): vá hết giới hạn của phần Rust, và nghĩ cách cắt 80% mã mà chính xác, nhanh hơn.

1. **CI của lần push cuối (29/12/2026):** xem trang Actions; lần trước (`1fb4d6d`) xanh cả 5 job.
2. **Nhánh:** chỉ `main` còn dùng. Bốn nhánh kia xóa được, bạn đã đồng ý; phiên cloud không được phép xóa nhánh trên GitHub nên phải xóa tay ở trang Branches. `feat/rust-crate-map` và `feat/rust-crate-map-9rf24s` đã gộp. `wip/rust-gate` (`ce829ad`): bốn script đáng giữ đã đưa vào `bench/rust_*.py`, còn lại bỏ. `proto/core-only` (`4b78b58`): số đo đã ở file phương án.
3. **Phương án cắt mã:** [.agent/plan/cut-codebase.md](.agent/plan/cut-codebase.md), đã có số đo; bản thử là commit `4b78b58`. Bỏ tính năng nào là bạn quyết.
4. **Cài bản mới:** `archctl` trong `PATH` còn là bản 21/12 (`290b58b`), nên hook để lọt `crate::b::g()`. Chờ bạn bảo.
5. **Phát hành:** v0.1.2 là Latest và chưa có bản vá nào từ 26/12. Chờ bạn bảo.
6. **Bảo vệ nhánh `main`:** repo công khai nên bật được, hiện chưa bật; CI đỏ không chặn được push. Bạn quyết.

Ý tưởng, chưa có kế hoạch: `describe` (mô tả bằng AI; thử tay ở `../archctl-describe-trial/RESULTS.md`), ghép lời gọi HTTP với endpoint, gợi ý gom component.

### Lưu ý khi làm

- **Lưu ý khi dùng worktree:** worktree trong `.claude/worktrees/` nằm trong repo nên test `dogfood` (`khong_file_nao_cua_archctl_nam_ngoai_so_do`) trên `main` trượt vì quét cả 357 file của chúng; gỡ worktree thì đạt.
- Test `grpc_java_addservice_doi_khang_khong_treo` (arch-core, đo dưới 5 giây) trượt một lần trong `archctl verify` khi máy vừa build release, chạy lại thì đạt: test đo giờ dễ chập chờn khi máy tải nặng.
- Hook agent-stack đọc nhầm `cargo test -p archctl --test serve` thành `archctl serve` (`pretool_guard.py` `check_arch_argv`); dùng `cargo test --workspace` thay.

- Trong container cloud, `verify_qua_han_thi_giet_ca_nhom_va_ghi_hong` trượt vì PID 1 dọn zombie chậm, `kill -0` vẫn thấy tiến trình đã chết. Chạy dưới một tiến trình cha biết dọn (`PR_SET_CHILD_SUBREAPER`) thì đạt.

### Đã làm, mới kiểm một phần

- **Biến thể enum đưa lại đích danh (29/12/2026):** `pub use e::Red;` mà `e` lấy `Red` từ `E::*` thì file viết `Red` sau `use crate::*` từng bị sót im lặng. Kiểu và giá trị nay tra ở hai không gian tên riêng (`Kind::meets`, `Kind::covered`), nên `use uuid::Uuid;` không che biến thể `Uuid(…)`. Một lượt soát tìm ra hai lỗi hồi quy (kiểu gói ngoài che biến thể, bộ nhớ tăng bình phương), đã sửa kèm test; phần sửa sau lượt soát mới qua test và bộ đo. Còn sót: hằng và biến thể viết chữ thường trùng tên nhau với `red { r }`.

- **Vá nốt chỗ sót và tách phần triển khai (29/12/2026, bạn bảo "sửa hết các chổ sót, lỗi, treo" và "tách thành phần riêng chỉ chạy khi có liên quan"):**
  - Component `Deploy` (`crates/arch-core/src/deploy/`) và `check/deployed.rs`. `.arch/system.arch` thêm component này và luật cấm phần đọc mã gọi vào nó; không nới luật nào. Dò tên máy chỉ chạy ở component có `service`. Không giảm số dòng, không đổi tốc độ đo được.
  - Rust: chạm trần thì in `⚠`; module đưa cho macro quá dài; tên trần sau `use crate::*` (`T::new()` với `pub use net::T;` ở `lib.rs`); `pub use a::f` che hàm cùng tên từ glob; ca treo 42 giây còn 1,3 giây. `.arch/baseline` tha cả tên bên trong đường dẫn đã tha, nên nâng bản ít phải ghi lại hơn.
  - Tên trần sau glob đọc ở `resolve/rustbare.rs`: kiểu, hằng, hàm (cả `map(open)`), macro, `derive`, `"{LIMIT}"`.
  - Soát ngữ cảnh mới hai mươi hai lượt; mọi lỗi xác nhận được đều đã sửa kèm test. Chỗ sót đáng kể nhất mà chúng ra: `mod tests { use super::*; }` không thấy tên mà file có từ `use crate::*`. File sinh bằng máy có hàng nghìn `mod` cùng glob không còn chậm (8.000 `mod`: 7,4 xuống 0,3 giây).
  - `bench/oracle.py`: đường dẫn `crate::*::T` chỉ được đối chiếu là câu glob có thật, vì `syn` không phân giải tên; đích của nó kiểm bằng `rustc` trên mã sinh ngẫu nhiên.
  - Đo: 1.109 test; `syn` 51.094 import, 0 lệch; `check <file>` khớp cả repo ở 742 file; tên trần sau glob so với `rustc`: 617 gói, 1.046 đích, sót 0, thừa 0. Giờ CPU 87 gói: `main` 7,8 giây, bản này 9,7 (`libc` 2,7 lên 4,5); `check <file>` nhanh hơn `main` khoảng 10–15%.

- **Phần Rust đọc theo bản đồ module của từng crate (28/12/2026, bạn đặt mục tiêu "vá hết").** Bỏ cách tra từng file; mỗi crate một cây module sau khi khai triển macro, mỗi tên một tập đích kèm điều kiện `cfg`. `resolve/rustmap.rs`, `scan/rustitems.rs`, `scan/rustcfg.rs`. Test: `crates/arch-core/tests/rustmap.rs` (44 test; trong 19 test chạy lại được trên bản `c6518b6` thì 13 trượt). Đã vá: file dùng chung nhiều crate, đường dẫn về chính file rồi qua glob, trần 20.000 file, `'x'` và lifetime trong macro, `mod` và `super::` do macro ở file khác sinh ra, `#[macro_use]` trong `cfg_attr`, ghép nhầm nhánh `cfg`, quét chậm. Không quyết định được: macro của gói ngoài (`⚠`), và hai cờ tự đặt có loại trừ nhau hay không.

  Đo ở `fc2f448`, chuẩn là `rustc` trên mã sinh ngẫu nhiên: 316 crate, 23.306 chỗ dùng: bản cũ sót 8, nhầm 4, bản này sót 1, nhầm 0; 400 gói có file dùng chung, 7.022 chỗ dùng: bản cũ sót 2.532, nhầm 423, bản này 0 và 0. 45.000 file bị làm hỏng: không sập, không treo. Giờ CPU cho 87 gói thật: 12,5 giây còn 11,2 giây. **Chậm hơn:** `check <file>` ở gói lớn (`syn/src/expr.rs` 0,07 lên 0,46 giây, `libc/build.rs` 0,22 lên 1,28 giây) và vài ca cố tình (nặng nhất 11 giây, bản cũ 4 giây).

- **Soát ngữ cảnh mới cho phần trên (28/12/2026):** hai lượt, một cho bộ giải tên, một cho phần đọc item, `cfg`, macro. Đã sửa kèm 12 test ở `crates/arch-core/tests/rustmap.rs`:
  - Lỗi do bản đồ module gây ra: lời gọi macro lồng trong một macro dài hơn 1.024 token bị bỏ im lặng; `use` một hàm hay macro che module cùng tên tới từ glob, rồi báo nhầm là crate; edition 2015 báo thừa crate; `cfg_attr` lồng nhau.
  - Có từ trước: `pub use crate::x` đưa lại tên từ glob; `#[cfg]` trên glob trong thân hàm; `$t:ty $(…)?`; hàm trong `extern "C" { }`; module tên `diagnostic`, `miri`…; `::$x::f`; phẩy cuối trong `cfg(…,)`; `;` trong `[T; 1]`.
  - Dòng mới cho cạnh đã nằm trong `.arch/baseline` (vd. `crate::config::f` bên cạnh `crate::config`): sửa ngày 29/12/2026, xem mục trên. Chỗ sót hiếm còn lại ghi ở `docs/check.md`.
  - Tốc độ `check <file>` ở gói lớn: chậm vì phải dựng bản đồ cả gói mới biết file thuộc crate nào. Thử giữ token giữa hai lượt đọc: nhanh hơn khoảng 10%, tốn thêm 25% bộ nhớ, đã bỏ.
  - Trên mã thật (86 gói ở `crates.txt` và archctl, 29/12/2026): `syn` khớp hết 51.041 import, 0 lệch. So với trước khi sửa (`b1ac934`), chỉ `libc` đổi: 89 đường dẫn tới hàm khai trong khối `extern` trước ghi về `lib.rs`, nay về đúng file khai. `check <file>` khớp `check` cả repo ở 742 file. 24.000 file bị làm hỏng: không sập, không treo. Giờ CPU cả 87 gói trên máy cloud: hai lần đo, bản `c6518b6` 7,6 và 7,3 giây, bản này 8,2 và 8,9 giây, tức chậm hơn khoảng 10–20% (số đo 28/12 ở trên là máy khác).
  - Kiểm: `cargo test --workspace`, clippy, `cargo +1.88 check`, `verify` 3/3, `check --strict` 0. So với `rustc` trên mã sinh ngẫu nhiên (`gen.py`, `gen2.py`, và bộ sinh của người soát): sót 0; còn 1 đích thừa có từ bản cũ, ở hai crate glob lẫn nhau.

### Đã xong, có bằng chứng

- **Vá bảy kiểu Rust còn bỏ sót hay báo nhầm (28/12/2026):** glob ở gốc crate, `#[path]`, `mod k { pub use …; }`, macro trong repo ghép tên crate, `"""` trong `Cargo.toml`, nhánh `cfg` không bao giờ có hay loại trừ nhau, module do macro gói ngoài sinh ra. Test: `crates/arch-core/tests/check.rs`; giới hạn còn lại: [docs/check.md](docs/check.md). So với `rustc` trên 190 crate sinh ngẫu nhiên (13.980 chỗ dùng): bản `867bdf2` sót 71, bản này sót 7, báo nhầm 3 (bản cũ 5); 5 trong 7 chỗ sót đó bản cũ có báo, nhờ tra nhầm file mẹ: đường dẫn trỏ về chính file đang viết rồi qua glob. 300 gói sinh có nhiều crate dùng chung file: sót mới 1, ở file ba crate cùng đặt. Bốn lượt soát ngữ cảnh mới tìm ra 13 lỗi chặn trong chính bản vá, đã sửa kèm test. Quét chậm hơn ở gói nhiều `cfg` (`libc` khoảng 1,6 lần, repo 2.000 file khoảng 1,2 lần). Đổi hành vi: `ext::gen! { redis }` rồi `redis::f()` giờ là `⚠` (thoát 0 khi không có `--strict`), không còn là vi phạm.

- **Rust: tên trỏ nhiều nơi theo `cfg` (27/12/2026, bạn bảo "Sửa nốt cfg").** `#[cfg(unix)] use crate::api as k; #[cfg(windows)] use ::winapi as k; k::x::f();` trước chỉ tính câu viết sau; nay mọi nhánh đều là phụ thuộc, kể cả qua file khác. `scan/rustlang.rs` (`Target.others`, `Chain::arms`), `resolve.rs` (`arm_targets`, `fork`, `root_arms`), `check.rs` (`Pass`: báo hết đích chính của file rồi mới tới nhánh khác). Chỉ thêm đích, không đổi đích cũ; nhánh khác có ngân sách riêng (`on_arm`). Soát hai lượt ra 5 lỗi chặn (treo, mất vi phạm ở file khác, báo trùng, nuốt vi phạm), đã sửa kèm test. Test `rust_mot_ten_hai_nhanh_cfg` (trượt trên `aa8cf2b`), `rust_nhanh_cfg_khac_khong_dung_toi_dich_chinh`. Giới hạn ở `docs/check.md`.

- **Rust: đường dẫn viết thẳng cũng là phụ thuộc (26/12/2026, bạn bảo "sửa lỗ hổng rust đi").** Trước đây `crate::b::g()` lách được `deny`. Sửa `scan/rustlang.rs` (`walk`), `resolve.rs` (`names_crate` đối chiếu `Cargo.toml`); luật đọc ở `docs/check.md`. `check` bản mới lộ 23 vi phạm thật của chính archctl: dời hàm dùng chung ra khỏi `lib.rs`, `check.rs`, `verify.rs` vào `base.rs`, `scan/walk.rs`, `scan/receipt.rs`; `system.arch` chỉ thêm `base.rs` vào `Util`, không nới luật nào. Review ngữ cảnh mới tìm 4 lỗi hại cao, 5 vừa, đã sửa kèm test (tên theo phạm vi, `use` module rồi gọi sâu hơn, crate trùng tên module, `r#type`, trần cho mã đối kháng); giới hạn còn lại ghi trong `docs/check.md`. `bench/oracle.py --require syn` đối chiếu thêm đường dẫn viết thẳng.

- **Vá nốt chỗ sót của Rust và thêm tên hàm vào báo cáo (26/12/2026, bạn bảo "xử lý hết việc sót rồi cập nhật rust rồi xử lý ripgrep + ctags hoặc giải pháp tối ưu tương tự").** (1) Rust: tên tới từ glob, `md-5`/`md5`, đường dẫn viết rời, `::b` của edition 2015, `use b::{*}`, `use` qua tên đã nhập. (2) `init` với thư mục có dấu phẩy ghi `a?b`; `sh -c` lồng đủ 4 tầng. (3) Lexer JS: regex, template lồng, chú thích trong `${…}` nuốt mất `import` phía sau. (4) Máy lên Rust 1.101.0, có thêm 1.88 để kiểm bản tối thiểu. (5) `scan/enclosing.rs`: vi phạm kèm "(trong `hàm`)", `--json` có `function`; không dùng ctags lúc chạy, chỉ làm thước đo (`bench/enclosing.py`).

- **Vá hết chỗ sót của bộ quét (27/12/2026, bạn bảo "phải vá hết chổ sót").** Nguyên tắc: ra đích đúng, hoặc in `⚠`; không im lặng. Spec: `.agent/spec/scan-uncertain.md`. (1) `scan/lexer/js.rs`: lexer JS hiểu JSX và template bằng ngăn xếp, đọc thử rồi quay lại. (2) `scan/rustmacro.rs`: khai triển `macro_rules!` trong repo, có trần bước. (3) `Resolved::Uncertain`, chỉ cảnh báo khi có luật cấm tên đó. (4) Mock sau `#[cfg(test)]` hay trong nhánh `cfg` không che crate đã khai. (5) `use redis::X` sau `mod redis` không còn bị tính là crate; thấy khi thử biến thể của (2), là lỗi báo nhầm có từ trước. (6) Test tốc độ của `scan.rs` đo giờ CPU. (7) Review ngữ cảnh mới tìm 3 lỗi nặng (sập, treo, bỏ sót) và 6 lỗi vừa do bản vá gây ra; đã sửa kèm test: trần bước chung mỗi file, `literal` thật, mock theo từ, macro theo phạm vi, `.ts` không có JSX. Lượt soát thứ hai tìm 2 lỗi nặng (khai triển macro còn cách treo; macro riêng tư ở file khác che crate) và 4 lỗi vừa, 6 lỗi nhẹ; đã sửa kèm test: `Cfg`/`When` thay cờ đúng-sai, tìm macro như rustc, trần bước cả lần quét. Lượt thứ ba tìm bộ nhớ phình theo chữ `cfg` dài, macro gói ngoài bị nhầm với macro cùng tên, và hai lỗi có từ trước: `use redis::X` ra `src/redis.rs`, dependency đổi tên bằng `package = "…"`; đã sửa kèm test. Lượt thứ tư cho gộp, nêu vài ca hẹp (`use ::r::X` với `extern crate … as r`, `use super::redis; use redis::X`, crate anh em đổi tên, TOML nhiều dòng); đã sửa kèm test. Bốn lượt sau soát riêng phần sửa: tên trung gian (`Resolver::through`, `module_at`), dependency gần tên và glob, chậm bậc hai, tên đứt giữa đường (mock hai nhánh `cfg`, `#[path]`, macro) bị bỏ qua; đã sửa kèm test. Lượt cuối: module trong repo trùng tên với crate đã khai (`mod redis` và crate `redis`) bị tính là crate; và tên đi qua nhiều câu `use` nối nhau bị mất phụ thuộc; đã sửa kèm test. Kiểm bằng crate sinh ngẫu nhiên, `rustc` nói `Y` là của ai. Để lại, đều nhỏ và có từ trước: `k::api::x::y()` qua `mod k { pub use crate::api; }`, `package = """redis"""` trong `Cargo.toml`. (8) `use r::X` với `extern crate redis as r` ở gốc: sót từ trước, đã sửa. Đo lại: 136 repo và gói (khoảng 557.600 import) JS/TS không đổi; 8.531 file TSX sinh ngẫu nhiên khớp hết parser TypeScript.

- **Bốn chỗ sót còn lại của bộ quét (27/12/2026, bạn bảo "fix hết đi").** (1) Dấu nháy trong chữ JSX (`it's`, `'tis`) không mở chuỗi trong `${…}`. (2) Glob của gói ngoài: `Cargo.toml` khai gói tên gần giống (`md-5` cho `md5`) thì tính là crate. (3) `gen! { redis }` không còn bị báo là crate `redis` khi gói không khai nó. (4) `mod x { }` trong thân hàm không che crate `x` ở ngoài. (5) `use` nằm trong macro bọc item (`cfg_net! { use crate::net; }`) thì cả module thấy; thấy khi soát chênh lệch ở `mio`. So bản cũ với bản mới trên 134 repo và gói (khoảng 519.000 import): chỉ `mio`, `libc`, `ratatui-crossterm` đổi, đều là tên trước đây bị coi là crate không có thật hay bị bỏ qua; JS/TS không đổi gì. Review ngữ cảnh mới tìm 4 lỗi vừa trở lên do bản vá gây ra (khối biểu thức trong macro, `Don't … /*`, `{ }` trong khai báo hàm, mock trong nhánh `cfg` che crate thật), đã sửa kèm test. Giới hạn còn lại ở `docs/check.md`.

- **Trang hướng dẫn viết lại (21/12/2026):** `docs/huong-dan.html` theo bản 0.1.2, sơ đồ động bấm được, lệnh và kết quả chạy thật 21/12; Artifact riêng tư https://claude.ai/artifact/3msV4ERk2M6cAyN6hgJ7kR (slug `16761d69-e9eb-4540-a4f4-dad3e5d7c586`; sửa file thì đăng lại cùng slug). Chưa bấm thử từng nút của `serve`. Lỗi thấy khi viết, đã sửa cùng ngày: `check <file>` (cả hook) báo nhầm tên ở file khác là "lạc hậu"; nay kiểm một phần bỏ qua kỳ vọng tồn tại (`check.rs`, test `kiem_mot_file_khong_bao_buoc_o_file_khac_la_lac_hau`).

- **Skill cho agent: thử rồi bỏ (21/12/2026, bạn quyết).** `init` ghi `.claude/skills/archctl/SKILL.md` (`fa30214`, `4492e4e`) rồi revert (`f7ba19e`): ba lần `claude -p --model sonnet` không lần nào gọi skill, làm đúng nhờ `ARCHITECTURE.md`. Phần riêng của skill (đọc dòng `→`, `⚠`, `--json`, mã thoát, đủ năm lệnh của người) dời vào `templates/ARCHITECTURE.md`; test `huong_dan_neu_du_lenh_cua_nguoi` giữ danh sách lệnh của người khớp luật deny. Đã push 21/12; số bản vẫn 0.1.2; `archctl` trong PATH đã cài lại từ `main` (`290b58b`) ngày 21/12.

- **Ba việc bạn giao (18/11/2026): xong, đã push.** Nhánh sơ đồ `claude/so-do-ro-rang-f31718` đã gộp nhanh vào `main` (hai bố cục: archctl mặc định, ELK 0.12.1 nhúng sẵn chọn ở ô Bố cục; chi tiết ở mục "Sơ đồ rõ ràng hơn" trong phần Đã xong). Trang hướng dẫn chuyển sang `docs/huong-dan.html` (script kiểm trang đạt, 10/10 ví dụ cú pháp `parse` sạch). Bản 0.1.2 đã phát hành cùng ngày (mục dưới).
  Trên `main` sau gộp: test, clippy, `+1.88 check`, release đạt; `dogfood`, `verify`, `check --strict` trượt chỉ vì worktree `.claude/worktrees/so-do-ro-rang-f31718` bị quét thêm 179 file (trong worktree: 96 file, 0 ngoài sơ đồ). Đã gỡ worktree (sạch, nhánh giữ lại); chạy lại trong repo có biên nhận: `cargo test --workspace`, `verify` 3/3, `check --strict` 0 đều đạt. Trên bản clone sạch của `main` (`ec4497d`, thư mục tạm): `cargo test --workspace` mã 0, `verify` 3/3, `check --strict` 0 (không qua receipt). Review: bạn chọn dừng ở review sonnet·high của phiên sơ đồ, không thêm reviewer (18/11/2026, hạn mức tuần 93%).

- Thử lại bằng Aside trên bản sao `shop` với bản cài từ `main` (18/11/2026, bạn chạy `serve`, agent bấm): thêm component thiếu lý do bị chặn, có lý do thì ghi; kéo mũi tên `Web → Review` ghi `allow`; xoá `Review` bị chặn vì còn chỗ nhắc, **Xoá kèm** đưa `system.arch` về y bản gốc; ba mục `SỬA` đủ; `parse`, `check` sạch (3 vi phạm sẵn có của ví dụ).

- Bạn đã thử trong trình duyệt (17/11/2026): khoá `Scan`, gỡ một đích của `deny` (bạn bấm); **+ Thêm**, **Nối mũi tên**, gỡ mũi tên, ô chữ (`boundary`: tham chiếu sai bị chặn, sửa đúng thì ghi), đổi tên, xoá kèm (agent bấm trên bản sao `shop`): đều ghi đúng `system.arch` và mục `SỬA`; `parse` và `check` trên bản sao sạch.

- **Phát hành v0.1.2** (18/11/2026, bạn bảo "Bỏ audit, phát hành"): tag `v0.1.2` (`93bb09d`), workflow run `44287778327` đạt cả 6 job, 8 file; bản aarch64-apple-darwin khớp sha256, chạy ra `archctl 0.1.2`; đã công khai, là Latest: https://github.com/tdHuy22/archctl/releases/tag/v0.1.2. Không audit cả repo trước phát hành (bạn chọn bỏ; lần gần nhất trước 0.1.0).

- **Sơ đồ rõ ràng hơn, hai bố cục** (18/11/2026, phiên `so-do-ro-rang`, đã gộp nhanh vào `main`; tiêu chí (a)–(d) bạn duyệt). cách A (`layout.rs`: khe 150/84, `route` A* vuông góc tránh mọi hộp, cổng riêng, đắt hơn khi men mép hộp, kẹp toạ độ `±1e6`), cách B (ELK 0.12.1 nhúng, chạy trong Worker, hạn 10 giây rồi quay về archctl), ô chọn **Bố cục**. Test (a)(b)(c)(d) trên shop, archctl, hugo; TM-96..98. Biên nhận trên mã cuối: `cargo test --workspace`, clippy, `+1.88 check`, release, `verify` 3/3, `check --strict` 0, `checks.py` 0. Review sonnet·high: 1 vừa (toạ độ `1e300`/`inf` làm treo, đã sửa kèm test), 4 thấp (2 đã sửa, 2 nêu cho bạn: ELK không tránh hộp kéo tay, định tuyến chậm từ 100 hộp). Ảnh trước/sau (shop, archctl; cả hai bố cục) ở thư mục ghi chú chung `anh-so-do/`. Bạn chọn **giữ cả hai** (18/11/2026): mặc định archctl, ELK chọn được ở ô **Bố cục**. Việc còn: gộp nhánh vào `main` (phiên gọi làm, trước khi nâng 0.1.2). Nợ nhỏ: định tuyến chậm từ khoảng 100 hộp (1,5 giây mỗi lần tải sơ đồ); ELK không tránh hộp kéo tay. File chạy 3 315 504 → 5 032 896 byte.

- **Trả "không" ở hộp `#locked` thì báo đã huỷ** (18/11/2026, bạn bảo "sửa ở đây"; tiêu chí ghi trước khi code, đạt 4/4). Tái hiện trong Aside trên bản 0.1.1-main: trả "không" thì form im lặng. Sửa `ui.html` (`send`): hiện "Đã huỷ: chưa ghi gì vào system.arch…" kèm dòng khoá, không gửi gì. Test `ui_html.rs` `tra_khong_o_hop_xac_nhan_thi_bao_da_huy` (`fails-before` có biên nhận: trượt trên code cũ, đạt sau sửa; lần đầu chạy với `--link target` cho kết quả sai vì `target` chung giữ bản build cũ của `ui.html`, đã xoá biên nhận đó). Thử lại trong Aside bằng bản release mới (bạn chạy `serve`, agent bấm, `window.confirm` bị thay để trả lời): "không" hiện thông báo, file không đổi; "có" đổi tên `Frontend`→`WebApp`, `parse` sạch. Biên nhận trên mã cuối: `cargo test --workspace`, clippy, release, `verify` 3/3, `check --strict` 0, `checks.py` 0 lỗi chặn. Review: mức thấp, bỏ reviewer vì hạn mức tuần 90%, tự rà diff.

- **Khoá lạ trong thân `contract`/`boundary` là lỗi** (17/11/2026, bạn bảo "sửa ở đây", bạn xác nhận tiêu chí; đạt 3/3; commit `74cbd2e`, đã gộp vào `main` cùng việc sửa sơ đồ; trên `main` sau gộp: `cargo test --workspace`, clippy, `verify` 3/3, `check --strict` 0 đều có biên nhận). Tái hiện trong trình duyệt: dòng `chaosmonkey bat len moi dem` thêm vào `boundary Checkout` qua ô chữ được ghi, `archctl parse` (cả 0.1.1) im lặng. Sửa `parse_fields` (`parser.rs`): danh sách khoá đóng cho từng khối, khoá lạ là lỗi có số dòng và gợi ý khoá gần nhất (`requiers` → `requires`). Test `parse.rs` (3 test, 2 test trượt trên code cũ ở assert số lỗi) và `edit.rs` `o_chu_tu_choi_khoa_la_trong_than_khoi`; `docs/declarations.md` có bảng khoá. Biên nhận trên mã cuối: `cargo test --workspace`, clippy, `+1.88 check`, `archctl verify` 3/3, `check --strict` 0, `checks.py` 0 lỗi chặn; mọi file `.arch` theo dõi trong repo đọc sạch. Review: mức thấp, bỏ reviewer vì hạn mức tuần 88%, tự rà diff.

- **Nút trạng thái giữ nguyên `\r\n`, BOM, dòng cuối không xuống dòng** (17/11/2026, bạn bảo "sửa ở đây"). `set_status` trước viết lại cả file bằng `\n`; giờ chỉ thay đúng đoạn byte của dòng đó. Tái hiện bằng test `khoa_mot_luat_giu_nguyen_crlf_va_bom` (`fails-before` có biên nhận: trượt trên code cũ, đạt sau sửa). Biên nhận trên mã cuối: `cargo test --workspace` (serve 39/39), clippy, `+1.88 check`, release, `verify` 3/3, `check --strict` 0, `checks.py` 0.

- **Lý do cho nút trạng thái + test tự động TM-92** (17/11/2026). Bạn chọn "làm cả 1 và 2"; tiêu chí ghi trước khi code, đạt 4/4: (a) `/api/status` thiếu lý do → 400, không ghi; có lý do → mục `SỬA` (lý do gộp một dòng, dòng `-`/`+`), cùng hàm `record` với `/api/edit`; đổi sang đúng trạng thái hiện có thì không ghi gì; (b) `ui.html` hỏi lý do bằng `prompt`, Huỷ thì thôi; (c) `tests/ui_html.rs` quét `<script>` của `ui.html` (73 chỗ chèn trong HTML), 14 lỗi gài đều bị bắt; bọc thêm `esc()` cho 3 chỗ tra bảng hằng; (d) biên nhận trên mã cuối: `cargo test --workspace` (serve 38/38, ui_html 2/2), clippy, `+1.88 check`, release, `verify` 3/3, `check --strict` 0, `checks.py` 0. Docs `serve.md`, TM-92/95. Review: mức thấp, hạn mức tuần 83% nên done-gate bỏ reviewer, tự rà diff.

- **Sửa sơ đồ đầy đủ trong `archctl serve`** (17/11/2026). Tiêu chí ghi từ đầu việc (nguồn: phiên gọi giao; bạn chốt (a)–(d) qua câu hỏi). Đạt 3/4, tiêu chí 1 đạt một phần: (1) trọn vòng thêm component, nối mũi tên, đổi đường dẫn, xoá luật chạy qua API thật (`tests/serve.rs` `ve_so_do_tron_vong_qua_giao_dien`, `check` phản ánh ngay); trong trình duyệt mới kiểm form và chặn thiếu lý do; (2) có test cho từng ca từ chối; (3) lý do bắt buộc, mục `SỬA` trong `decisions.md`, `#locked` hỏi xác nhận, xoá kèm liệt kê chỗ nhắc; (4) biên nhận trên mã cuối: `cargo test --workspace` (serve 35/35), clippy, `+1.88 check`, `verify` 3/3, `check --strict` 0, `checks.py` 0. Mã: `crates/archctl/src/edit.rs` (mới), `serve.rs` (`POST /api/edit`, `decls`), `ui.html` (**+ Thêm**, **Nối mũi tên**, bấm mũi tên để gỡ, tab **Khai báo**), `protocol.rs` (`Verdict::Edited`). Review sonnet · high tìm 5 lỗi (4 vừa, 1 thấp), đã sửa cả 5 kèm 4 test. TM-91..95. Docs: `serve.md`, `protocol.md`, README.

- **Sửa sáu chỗ GĐ3 của agent-stack** (14–15/11/2026; kế hoạch phiên bạn duyệt; đạt 4/4 tiêu chí). (1) `archctl check --hook`: đọc payload PostToolUse trên stdin, đưa vi phạm vào `hookSpecificOutput.additionalContext`, luôn mã 0; Haiku qua `claude -p`: bản 0.1.1 "NONE", bản mới trích `✗ VI PHẠM  Web -> Db` (`.tmp/e2e/`). (2) `init` sinh matcher `Edit|Write|MultiEdit|Bash`, `"timeout": 30`; sau Bash chỉ kiểm file đổi dấu (`seen` trong `.state`), không đếm khống. (3) `sys.path.insert/append` tính tĩnh từ `__file__`; trên bản chép agent-stack thấy 8/9 chỗ `ARCH_BASELINE` (bản cũ 0; chỗ thứ 9 là hook→hook). (4) kiểm một file giữ bộ đếm file khác; hoàn tác bằng git thì về 0. (5) JSON thêm `baselined`, `attempts`, `fresh`, `baselineStale`, `pending`, `previousHash`. (6) `verify --timeout` mặc định 1800 giây, giết cả cây con. Test mới trượt trên code cũ (`fails-before` có biên nhận; `hook.rs`, `verify.rs` khóa mức vừa). Review sonnet·high 7 lỗi, sửa cả 7; review lại phần sửa 1 lỗi (symlink tới thư mục làm hook sau Bash im lặng), đã sửa kèm test. Biên nhận trên mã cuối: `cargo test`, clippy, `+1.88 check`, release, bench 36 repo 0 bất nhất 1344/1344 luồng, oracle khớp hết, sabotage 96/96 bắt, `verify` 3/3, `check --strict` 0, `checks.py` 0 lỗi chặn. TM-86..90. Định dạng chữ của `check` và mã thoát không đổi; agent-stack không cần sửa.

- **Sửa phát hiện audit trước phát hành** (2026-10-26; bạn chốt "sửa 6 MEDIUM và LOW rẻ
  rồi phát hành"). Audit claude-security cả repo mức medium (báo cáo ngoài git trong
  `CLAUDE-SECURITY-20261025-043313/`): sửa 6 MEDIUM và LOW rẻ — lọc tên nháp `init`
  (F1), trần placeholder và số tên máy (F2), trần tên và ngân sách glob (F3), độ sâu
  `use` Rust (F4), trần CMake mở rộng và đọc có trần (F5), độ sâu giá trị (F6), dòng
  header `serve` 8 KiB (F7), id đề xuất SHA-256 tính lại khi `accept` (F12), danh sách
  cấm đúng đường dẫn và lệnh (F13/F16), không ghi đè file luật là symlink (F14), tên
  gốc Terraform của oracle (F17). Reviewer opus kiểm lại: 7/7 hết, mục mới đã sửa.
  Biên nhận logs-r3 trên mã cuối, ALL-OK: `cargo test`, clippy, `cargo +1.88 check`,
  build release, bộ đo (287 s), oracle `--require …,java` (594 s), sabotage 74 kiểu 0
  trượt, `verify`, `check --strict`. Còn lại: LOW ở việc 17.1.

- **Cạnh mạng viết trong mã, đợt 4 việc 8.1** (2026-10-15, commit `d2ecab8`; bạn chốt "làm
  theo đề xuất, miễn hiệu quả", trang https://claude.ai/artifact/EjLmvkEkkAFPDkyNyTnTwW).
  `deploy/hosts.rs` đọc tên máy trong chuỗi của mã Python, JS/TS, Go, Rust, C/C++ theo
  luật tên máy của biến môi trường, với khoá là chỗ chuỗi đứng; tên khớp service của
  repo là cạnh từ mọi service chạy component đó, thiếu `link` là vi phạm (`check`,
  hook), `init` sinh `link`, `scan` in (lọc theo tên service, `--all-hosts`). Lexer:
  template JS, ký tự thoát, chuỗi thô Python, f-string `{…}`→`\0`, chuỗi ba nháy,
  `#define`, trần độ sâu f-string (lỗi tràn stack có từ trước); file không phải UTF-8
  được đọc ở mọi luật (trước bị bỏ cả file). Review: opus vòng 1 (10 mục), agent đối
  kháng (khoảng 150 biến thể), opus vòng 2 (4 mục) — sửa hết; oracle mới
  `bench/code_hosts.py` (ast, tokenize, go/ast) bắt thêm khoảng 15 lỗi. Threat model
  TM-32..35 đã có. Biên nhận trên mã cuối: `cargo test` (629), clippy, `cargo +1.88
  check`, bộ đo 30 repo 0 bất nhất 1050/1050, oracle khớp hết (7 903 tên máy),
  sabotage 62 ca 0 trượt (3 kiểu mới, 47), `verify` 3/3, `check --strict` 0; `init` trên
  4 repo có service sinh `link` y như trước, bộ đo chỉ ra 2 cạnh từ mã đều đúng.


- **Xong trước đó:** ở `.agent/NHAT-KY.md` (mục "Từ §0 của PLAN.md: lịch sử cũ").

- (26/10/2026) Đã phát hành **v0.1.0** (`f64db05`) và **v0.1.1**
   (`187bcaa`), cả hai công khai, lúc đó v0.1.1 là Latest:
   https://github.com/tdHuy22/archctl/releases/tag/v0.1.1. Mỗi bản: CI main xanh
   5/5, workflow phát hành đạt, 8 file, bản aarch64-apple-darwin khớp sha256.
   Audit claude-security: 18 phát hiện đều đã sửa (MEDIUM và LOW rẻ ở 0.1.0,
   LOW còn lại ở 0.1.1, TM-71..85), reviewer opus kiểm từng bản sửa. Biên nhận
   cuối (logs-r6, mã 0.1.1): test, clippy, MSRV, release, bộ đo, oracle,
   sabotage 0 trượt, `verify`, `check --strict` đạt. Lưu ý cho người dùng 0.1.0: hash luật đổi dạng
   (32 hex), lần đầu chạy 0.1.1 báo "kiến trúc đã thay đổi", cần `verify` lại.
   (15/11/2026) Phiên chính của agent-stack cập nhật commit ghim của archctl trong `install.sh`/`vetted.lock`, duyệt lại rồi mới cài; phiên này không cài.

### Quyết định

- **Repo công khai** (kiểm 28/12/2026). Quyết định cũ "giữ private" (03/10/2026) hết hiệu lực. Nhánh `main` chưa có bảo vệ nên CI vẫn chỉ là lời nhắc; lý do ở [docs/ci.md](docs/ci.md).

Hai việc từng nằm trong danh sách đã cân
nhắc rồi **loại**, ghi lại để khỏi nghĩ lại:

1. **Component theo `[workspace] members`.** Đã dùng manifest để *không chia
   nhỏ hơn* ranh giới package, và đó là phần có giá trị. Lấy thẳng members
   làm component thì `rusqlite` tụt từ 6 component xuống 2, vì mã của nó nằm
   gọn trong một crate duy nhất.
2. **curl 65% file ngoài sơ đồ.** Gốc `lib/` thắng `src/` (tool curl) rất
   sát. Cách duy nhất nghĩ ra là gộp thêm "anh em của gốc", nhưng điều đó kéo
   `tests/` vào sơ đồ ở mọi repo khác — đánh đổi sai.

### Mốc kiểm tra

Chép từ `.agent/NHAT-KY.md` (đợt 7 Terraform; bản gốc vẫn ở đó). Chạy lần lượt, mỗi lệnh qua `receipt.py run --`, dừng ở lệnh trượt:
`cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo +1.88 check --workspace --tests`; `cargo build --release`; `python3 bench/bench.py --rounds 1`; `python3 bench/oracle.py --require clang,node,go,syn,ipython,deploy,proto,helm,kustomize,terraform,java`; `python3 bench/sabotage.py --archctl target/release/archctl --rust-repo ripgrep --notebook-repo matplotlib --deploy-repo example-voting-app --k8s-repo microservices-demo --proto-repo vllm --tf-repo terraform-docs-samples`; `target/release/archctl verify`; `target/release/archctl check --strict`.
MỐC KIỂM TRA: `python3 bench/oracle.py --require clang,node,go,syn,ipython,deploy,proto,helm,kustomize,terraform,java` khớp hết; sabotage 0 trượt (69 kiểu ở biên nhận 23/10).

### Cố ý không làm bằng phân tích tĩnh

Thứ tự bước trong `flow`, `requires`/`ensures` của `contract`, `invariant
data`/`money`/`access`, `retry`/`timeout` của `boundary`. Tất cả cần trace
runtime, contract test, property test hoặc tiêm lỗi — lý do và bằng chứng từ
bài báo ở [docs/khao-sat.md](docs/khao-sat.md).

Chúng **không bị bỏ ngỏ**: `verify <tên> runs "<lệnh>"` trỏ ra công cụ làm
được việc đó, `archctl verify` chạy thật, và biên nhận hết hạn khi mã hoặc
luật đổi. Xem [docs/verify.md](docs/verify.md).

Cạnh liên ngôn ngữ: `extern "C"` và `C.x` đã ghép được; `dlopen`, con trỏ
hàm, `ctypes` của Python và IPC thì không — xem [docs/check.md](docs/check.md).

## §1 Các mốc
