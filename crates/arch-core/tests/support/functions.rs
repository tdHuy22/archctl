//! In mọi hàm của các file đọc từ stdin, cho `bench/enclosing.py` đối chiếu.

use arch_core::scan::enclosing::Functions;

fn main() {
    for file in std::io::stdin().lines().map_while(Result::ok) {
        let Ok(src) = std::fs::read_to_string(&file) else { continue };
        for f in Functions::of(&file, &src).all() {
            println!("{file}\t{}\t{}\t{}", f.start, f.end, f.name);
        }
    }
}
