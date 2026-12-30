use std::sync::atomic::{AtomicI64, Ordering};

static LIVE: AtomicI64 = AtomicI64::new(0);

pub struct Point(i64);
impl Drop for Point {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}
impl Point {
    pub fn new(at: i64) -> Point {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Point(at)
    }
    pub fn at(&self) -> i64 {
        self.0
    }
}
pub fn unnamed(_: i32, _: i32, a1: i32) -> i32 {
    a1
}
pub fn live() -> i64 {
    LIVE.load(Ordering::SeqCst)
}
pub fn names(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("n{i}")).collect()
}
