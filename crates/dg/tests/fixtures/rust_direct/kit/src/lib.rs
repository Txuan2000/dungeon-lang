use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub mod shapes {
    #[derive(Clone, Debug, PartialEq)]
    pub struct Point {
        pub x: f64,
        pub y: f64,
    }

    impl Point {
        pub fn scale(&mut self, by: f64) -> &mut Self {
            self.x *= by;
            self.y *= by;
            self
        }
        pub fn add(&mut self, other: &Point) {
            self.x += other.x;
            self.y += other.y;
        }
        pub fn into_sum(self) -> f64 {
            self.x + self.y
        }
    }
}

pub use shapes::Point;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Low,
    None,
    High,
}

impl Level {
    pub fn next(self) -> Level {
        match self {
            Level::Low => Level::None,
            _ => Level::High,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "level {self:?}")
    }
}

#[derive(Debug)]
pub struct Broken;

pub type Outcome<T> = Result<T, Broken>;

pub fn small(a: i8, b: i16, c: i32, d: u8, e: u16, f: u32) -> i64 {
    i64::from(a) + i64::from(b) + i64::from(c) + i64::from(d) + i64::from(e) + i64::from(f)
}
pub fn wide(a: u64, b: usize, c: isize) -> (u64, usize, isize) {
    (a, b + 1, c - 1)
}
pub fn halves(a: f32, b: f64) -> (f32, f64) {
    (a / 2.0, b / 2.0)
}
pub fn flip(yes: bool, c: char) -> (bool, char) {
    (!yes, c.to_ascii_uppercase())
}
pub fn shout(text: &str) -> String {
    text.to_uppercase()
}
pub fn own(text: String, more: &String) -> usize {
    text.len() + more.len()
}
pub fn trimmed(text: &str) -> &str {
    text.trim()
}
pub fn maybe_owned(text: &str) -> Cow<'_, str> {
    text.replace('a', "b").into()
}
pub fn any_text(text: impl AsRef<str>, other: impl Into<String>) -> String {
    format!("{}+{}", text.as_ref(), other.into())
}
pub fn file_name(path: &Path) -> Option<PathBuf> {
    path.file_name().map(PathBuf::from)
}
pub fn total(xs: &[i64]) -> i64 {
    xs.iter().sum()
}
pub fn double(xs: Vec<u32>) -> Vec<u32> {
    xs.iter().map(|x| x * 2).collect()
}
pub fn sizes(xs: &[usize]) -> Vec<usize> {
    xs.iter().map(|x| x + 1).collect()
}
pub fn four(xs: [u8; 4]) -> [u8; 4] {
    [xs[3], xs[2], xs[1], xs[0]]
}
pub fn glue(parts: &[&str], more: &[String], last: Vec<String>) -> String {
    [parts.concat(), more.concat(), last.concat()].join("|")
}
pub fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(' ')
}
pub fn split(text: &str) -> Vec<&str> {
    text.split(',').collect()
}
pub fn half(n: Option<i64>, name: Option<&str>) -> Option<String> {
    Some(format!("{} {}", n? / 2, name.unwrap_or("?")))
}
pub fn nested() -> Vec<Option<(i64, Vec<String>)>> {
    vec![Some((1, vec!["a".into(), "b".into()])), None]
}
pub fn check(ok: bool) -> Outcome<Level> {
    if ok { Ok(Level::High) } else { Err(Broken) }
}
pub fn raise(level: Level) -> Level {
    level.next()
}
pub fn explode(why: &str) -> i64 {
    panic!("{why}")
}
pub fn same_text(text: &str) -> &str {
    text
}
pub fn points(n: usize) -> Vec<Point> {
    (0..n).map(|i| Point { x: i as f64, y: 0.0 }).collect()
}
pub fn take_all<T: fmt::Debug>(x: T) -> String {
    format!("{x:?}")
}
pub async fn later() {}
/// # Safety
pub unsafe fn raw(p: *const u8) -> u8 {
    *p
}
pub fn call(f: impl Fn(i64) -> i64) -> i64 {
    f(1)
}
pub fn large(n: u128) -> u128 {
    n
}
#[macro_export]
macro_rules! kit {
    () => {};
}

thread_local! {
    static LIVE: Rc<RefCell<i64>> = Rc::default();
}
pub struct Counted {
    n: i64,
}
impl Counted {
    pub fn new(n: i64) -> Counted {
        LIVE.with(|l| *l.borrow_mut() += 1);
        Counted { n }
    }
    pub fn n(&self) -> i64 {
        self.n
    }
    pub fn close(&self) -> i64 {
        -self.n
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        LIVE.with(|l| *l.borrow_mut() -= 1);
    }
}
pub fn live() -> i64 {
    LIVE.with(|l| *l.borrow())
}

pub struct Line<'a> {
    text: &'a str,
    at: usize,
}
impl<'a> Line<'a> {
    pub fn text(&self) -> &'a str {
        self.text
    }
    pub fn at(&self) -> usize {
        self.at
    }
    pub fn len_with(&self, n: usize) -> usize {
        self.text.len() + n
    }
}
pub struct Lines<'a>(std::iter::Enumerate<std::str::Lines<'a>>);
impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;
    fn next(&mut self) -> Option<Line<'a>> {
        self.0.next().map(|(at, text)| Line { text, at })
    }
}
pub fn lines(text: &str) -> Lines<'_> {
    Lines(text.lines().enumerate())
}

pub struct Counter(u32);
impl Counter {
    pub fn up_to(n: u32) -> Counter {
        Counter(n)
    }
}
impl Iterator for Counter {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        self.0 = self.0.checked_sub(1)?;
        Some(self.0)
    }
}
impl Counted {
    pub fn made(n: u128) -> Counted {
        Counted::new(n as i64)
    }
}
