//! Dòng nào nằm trong hàm nào.

use arch_core::scan::enclosing::Functions;

// Đồng hồ thời gian CPU của luồng: máy tải nặng không làm test thời gian trượt.
#[path = "../src/testclock.rs"]
#[allow(dead_code)]
mod testclock;

/// Mỗi dòng có `§tên` ở chú thích cuối phải ra đúng hàm đó; `§-` là ngoài mọi
/// hàm.
fn kiem(path: &str, src: &str) {
    let f = Functions::of(path, src);
    let mut n = 0;
    for (i, line) in src.lines().enumerate() {
        let Some((_, want)) = line.rsplit_once('§') else { continue };
        n += 1;
        let want = (want != "-").then_some(want);
        assert_eq!(f.at(i + 1), want, "{path}:{}: {line}\n{:#?}", i + 1, f.all());
    }
    assert!(n > 0);
}

#[test]
fn rust() {
    kiem(
        "a.rs",
        "use a::b; // §-
fn f<T: Into<u8>>(x: impl Fn(u8) -> u8, y: [u8; 3]) -> impl Iterator<Item = u8> // §f
where T: Copy { // §f
    let s = \"}\"; // §f
    let g = |x| { x }; // §f
    fn inner() { } // §inner
    1 // §f
}
impl<'a, T> crate::Tr<T> for m::Order<'a, T> where T: Copy {
    const X: u8 = 1; // §-
    pub async fn total(&self) { // §Order::total
        if x { y() } // §Order::total
    }
}
trait Tr { fn a(&self); // §-
    fn b(&self) { } // §Tr::b
}
type F = fn(u8) -> u8; // §-
mod t { fn g() { } } // §g
struct S { f: fn(u8) } // §-
",
    );
}

#[test]
fn python() {
    kiem(
        "a.py",
        "import a  # §-
class Order(Base):
    x = 1  # §-
    @deco
    async def total(
        self,  # §Order.total
    ):
        s = '''
def fake():
'''
        def inner():
            return 1  # §inner

        # chú thích
        return f(  # §Order.total
1)
def g(): return 1  # §g
x = 2  # §-
",
    );
}

#[test]
fn go() {
    kiem(
        "a.go",
        "package a // §-
type T struct { f func(int) } // §-
func f(x interface{}) interface{} { // §f
	g := func(a int) string { return a } // §f
	return struct{}{} // §f
}
func (r *Repo[K]) Get(k K) (v int, err error) { // §Repo.Get
	return // §Repo.Get
}
var h = func(a int) string { return a } // §-
func Map[K any](k K) { } // §Map
",
    );
}

#[test]
fn java() {
    kiem(
        "A.java",
        "class Order<T> extends Base { // §-
  private final Map<String, Integer> m = new HashMap<>(); // §-
  Order() { super(); } // §Order.Order
  @Override public List<T> total(int a, List<String> b) throws IOException, X { // §Order.total
    if (a > 1) { b(); } // §Order.total
    try { c(); } catch (E e) { d(); } // §Order.total
    run(() -> { x(); }); // §Order.total
    new Thread() { public void run() { // §run
      y(); // §run
    } };
  }
  abstract void z(); // §-
}
",
    );
}

#[test]
fn typescript() {
    kiem(
        "a.ts",
        "import x from 'x' // §-
export async function f<T>(a: T): Promise<{ b: T }> { // §f
  if (a) { g() } // §f
  items.forEach((i) => { h(i) }) // §f
}
class Order extends Base { // §-
  x = 1 // §-
  async total(a: number): Promise<number> { // §Order.total
    return a // §Order.total
  }
  handle = (e: Event) => { // §Order.handle
    e.stop() // §Order.handle
  }
}
export const g: Handler = async (req, res) => { // §g
  res.end() // §g
}
const o = { // §-
  m() { return 1 }, // §m
  n: (a) => { return a }, // §n
  k: function () { return 1 }, // §k
}
function h(a: string): { b: string; c: { d: number } } { // §h
  return j(a) // §h
}
function e<T extends { a: string; b: U }>(a: T) { // §e
  return a // §e
}
async function w() { // §w
  for await (const x of y) { z() } // §w
  const cb: (v: string) => void = (v) => { u(v) } // §cb
}
describe('x', () => { // §-
  y() // §-
})
",
    );
}

#[test]
fn c_va_cpp() {
    kiem(
        "a.cpp",
        "int table[] = { 1, 2 }; // §-
struct P { int x; }; // §-
static int f(int (*cb)(int), struct P *p) // §f
{
  struct P q = { 1 }; // §f
  for (;;) { } // §f
}
namespace ns { extern \"C\" {
template <class T> T g(T x) noexcept(true) { return x; } // §g
} }
class EXPORT Order final : public Base { // §-
  int v() const override { return 1; } // §Order::v
};
Order::Order(int a) : Base(a), x_{a}, y_(1) { // §Order::Order
  z(); // §Order::Order
}
Order::~Order() { } // §Order::~Order
bool operator==(const A &a, const A &b) { return true; } // §operator==
enum E { A, B }; // §-
static enum E pick(int a) { return A; } // §pick
",
    );
}

/// Mã đối kháng: ngoặc lồng sâu, chữ ký dài. Hook gọi hàm này.
#[test]
fn doi_khang_khong_treo() {
    let n = 100_000;
    let start = testclock::Clock::start();
    for (path, src) in [
        ("a.ts", format!("{}{}", "f() {".repeat(n), "}".repeat(n))),
        ("a.ts", format!("x = {}", "(a) => {".repeat(n))),
        ("a.cpp", format!("int f() : {}", "a{1},".repeat(n))),
        ("a.cpp", "(".repeat(n)),
        ("a.go", "func (".repeat(n)),
        ("a.rs", "impl<".repeat(n)),
        ("a.py", (0..3000).map(|i| format!("{}def f():\n", " ".repeat(i))).collect()),
    ] {
        Functions::of(path, &src);
    }
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// Không có thân, không dấu `;`, hay khối đứng riêng: không gán tên bừa.
#[test]
fn khong_chac_thi_khong_noi() {
    kiem(
        "a.ts",
        "declare function g(): void
if (1) {
  x() // §-
}
function over(a: string): void
if (1) {
  x() // §-
}
const h = function (a)
{
  y() // §h
}
setup(x)
{
  y() // §-
}
class A {
  m(a)
  {
    y() // §A.m
  }
}
",
    );
    kiem(
        "a.rs",
        "impl Tr for (P, Q) {
    fn f() { } // §Tr::f
}
impl Tr for fn(u8) -> u8 {
    fn f() { } // §Tr::f
}
impl Tr for [P] {
    fn f() { } // §Tr::f
}
",
    );
    // `=>` trong tham số kiểu, và `>` không có `<`.
    Functions::of("a.ts", "f<(a) => b>(c) {}\n=> x>(c) {}\n< =>(c) {}");
}
