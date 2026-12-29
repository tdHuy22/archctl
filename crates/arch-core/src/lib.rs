//! Lõi của archctl: đọc file luật kiến trúc và đối chiếu mã nguồn với nó.
//!
//! Sơ đồ kiến trúc là luật. Crate này biến luật dạng text thành mô hình mà bộ
//! kiểm chứng và app sơ đồ cùng dùng. Không có dependency ngoài std — công cụ
//! này chạy trong repo của người dùng và trong vòng lặp của agent, nên mỗi
//! dependency thêm vào là một bề mặt tấn công thêm.

pub mod base;
pub mod baseline;
pub mod cbuild;
pub mod check;
pub mod deploy;
pub mod discover;
pub mod export;
pub mod diff;
pub mod diag;
pub mod glob;
pub mod json;
pub mod jsonc;
pub mod layout;
pub mod model;
pub mod parser;
pub mod protocol;
pub mod resolve;
pub mod scan;
pub mod validate;
pub mod verify;
#[cfg(test)]
pub(crate) mod testclock;

pub use base::{ARCH_FILE, IGNORE_FILE, find_root, read_config, read_for_update, read_ignores, strip_bom, write_atomic};
pub use diag::{Diag, Severity};
pub use model::{Document, Owner, Status, arch_hash};
pub use validate::load;

#[cfg(test)]
mod tests {
    use super::{arch_hash, load};

    fn hash(src: &str) -> String {
        arch_hash(&load(src).0)
    }

    #[test]
    fn hash_doi_khi_luat_doi() {
        assert_ne!(hash("component A at a/**"), hash("component B at b/**"));
        assert_eq!(hash("component A at a/**").len(), 32);
    }

    #[test]
    fn hash_khong_doi_vi_chu_thich_hay_khoang_trang() {
        let a = "component A at a/**\ncomponent B at b/**\n";
        let b = "# ghi chú mới\ncomponent A    at a/**\n\ncomponent B at b/**\n";
        assert_eq!(hash(a), hash(b), "chú thích và khoảng trắng không phải là luật");
    }

    #[test]
    fn hash_khong_doi_vi_thu_tu_khai_bao() {
        let a = "component A at a/**\ncomponent B at b/**\n";
        let b = "component B at b/**\ncomponent A at a/**\n";
        assert_eq!(hash(a), hash(b));
    }

    #[test]
    fn hash_doi_khi_trang_thai_doi() {
        let a = "component A at a/** #accepted";
        let b = "component A at a/** #locked";
        assert_ne!(hash(a), hash(b), "đổi trạng thái là đổi luật");
    }
}
