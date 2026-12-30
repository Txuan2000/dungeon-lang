use std::any::Any;
use std::cell::{Ref, RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};

pub type Held = Rc<RefCell<Box<dyn Any>>>;

#[derive(Default)]
pub struct Same(u64);

impl Hasher for Same {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {}
    fn write_i64(&mut self, n: i64) {
        self.0 = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

static NEXT: AtomicI64 = AtomicI64::new(1);

thread_local! {
    static OBJECTS: RefCell<HashMap<i64, Held, BuildHasherDefault<Same>>> = RefCell::default();
    static ANSWER: RefCell<Answer> = RefCell::default();
    static TEXTS: RefCell<VecDeque<String>> = RefCell::default();
}

struct Stop(String);

pub fn stop(why: impl Into<String>) -> ! {
    resume_unwind(Box::new(Stop(why.into())))
}

fn gone(name: &str) -> ! {
    stop(format!("đối tượng `{name}` của Rust đã đóng, đã được chuyển đi, khác kiểu, hoặc thuộc thread khác"))
}

pub fn held(id: i64, name: &str) -> Held {
    let found = OBJECTS.with(|o| o.borrow().get(&id).cloned());
    found.unwrap_or_else(|| gone(name))
}

pub fn look<'a, T: 'static>(h: &'a Held, name: &str) -> Ref<'a, T> {
    let all = h
        .try_borrow()
        .unwrap_or_else(|_| stop(format!("`{name}` đang được sửa trong cùng lời gọi")));
    Ref::filter_map(all, |x| x.downcast_ref()).unwrap_or_else(|_| gone(name))
}

pub fn change<'a, T: 'static>(h: &'a Held, name: &str) -> RefMut<'a, T> {
    let all = h
        .try_borrow_mut()
        .unwrap_or_else(|_| stop(format!("`{name}` được truyền hai lần trong lời gọi sửa nó")));
    RefMut::filter_map(all, |x| x.downcast_mut()).unwrap_or_else(|_| gone(name))
}

pub fn take<T: 'static>(id: i64, name: &str) -> T {
    drop(look::<T>(&held(id, name), name));
    let own = OBJECTS.with(|o| o.borrow_mut().remove(&id));
    let own = own.and_then(|h| Rc::try_unwrap(h).ok());
    let own = own.and_then(|c| c.into_inner().downcast().ok());
    *own.unwrap_or_else(|| gone(name))
}

pub struct Call;

pub fn text(call: &Call, p: *const u8, n: u64) -> &str {
    let bytes = items(call, p, n as i64);
    std::str::from_utf8(bytes).unwrap_or_else(|_| stop("chuỗi truyền cho Rust không phải UTF-8"))
}

pub fn items<T>(_: &Call, p: *const T, n: i64) -> &[T] {
    if n <= 0 || p.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(p, n as usize) }
}

pub fn texts(n: i64) -> Vec<String> {
    TEXTS.with(|t| t.borrow_mut().drain(..n as usize).collect())
}

pub fn index(n: i64) -> usize {
    usize::try_from(n).unwrap_or_else(|_| stop(format!("Rust cần số không âm, nhận {n}")))
}

#[derive(Default)]
pub struct Answer {
    nums: Vec<u64>,
    blobs: Vec<u64>,
}

impl Answer {
    pub fn num(&mut self, n: u64) {
        self.nums.push(n);
    }

    pub fn items<T: Copy>(&mut self, all: &[T]) {
        let size = std::mem::size_of_val(all);
        self.num(all.len() as u64);
        let at = self.blobs.len();
        self.blobs.resize(at + size.div_ceil(8), 0);
        let to = self.blobs[at..].as_mut_ptr().cast::<u8>();
        unsafe { std::ptr::copy_nonoverlapping(all.as_ptr().cast::<u8>(), to, size) }
    }

    pub fn wide(&mut self, all: impl ExactSizeIterator<Item = i64>) {
        self.num(all.len() as u64);
        self.blobs.extend(all.map(|n| n as u64));
    }

    pub fn text(&mut self, s: &str) {
        self.items(s.as_bytes());
    }

    pub fn list<T>(&mut self, all: impl IntoIterator<Item = T>, mut each: impl FnMut(&mut Self, T)) {
        let at = self.nums.len();
        self.num(0);
        let mut n = 0;
        for x in all {
            n += 1;
            if n > 100_000_000 {
                stop("Rust trả về hơn 100 triệu phần tử");
            }
            each(self, x);
        }
        self.nums[at] = n;
    }

    fn clear(&mut self) {
        self.nums.clear();
        self.nums.shrink_to(1 << 16);
        self.nums.extend([0; 3]);
        self.blobs.clear();
        self.blobs.shrink_to(1 << 16);
    }

    fn ready(&mut self) -> *const u64 {
        self.nums[0] = self.nums.len() as u64;
        self.nums[1] = self.blobs.as_ptr() as usize as u64;
        self.nums[2] = self.blobs.len() as u64 * 8;
        self.nums.as_ptr()
    }
}

pub fn object<T: 'static>(x: T) -> i64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let new: Box<dyn Any> = Box::new(x);
    OBJECTS.with(|o| o.borrow_mut().insert(id, Rc::new(RefCell::new(new))));
    id
}

pub struct Why<'a, T: ?Sized>(pub &'a T);

pub trait Shown {
    fn why(&self) -> String;
}

impl<T: std::fmt::Display + ?Sized> Shown for &Why<'_, T> {
    fn why(&self) -> String {
        self.0.to_string()
    }
}

pub trait Written {
    fn why(&self) -> String;
}

impl<T: std::fmt::Debug + ?Sized> Written for Why<'_, T> {
    fn why(&self) -> String {
        format!("{:?}", self.0)
    }
}

fn reason(why: Box<dyn Any + Send>) -> String {
    TEXTS.with(|t| t.borrow_mut().clear());
    if let Some(Stop(s)) = why.downcast_ref() {
        return s.clone();
    }
    let given = why.downcast_ref::<String>().map(String::as_str);
    let given = given.or(why.downcast_ref::<&str>().copied());
    format!("mã Rust panic: {}", given.unwrap_or("không rõ lý do"))
}

#[repr(C)]
pub struct One<T> {
    value: T,
    ok: i64,
}

pub fn one<T: Default>(work: impl FnOnce() -> T) -> One<T> {
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(value) => One { value, ok: 1 },
        Err(why) => {
            failed(why);
            One {
                value: T::default(),
                ok: 0,
            }
        }
    }
}

#[cold]
fn failed(why: Box<dyn Any + Send>) {
    ANSWER.with(|a| {
        let mut all = a.borrow_mut();
        all.clear();
        all.text(&reason(why));
    });
}

pub fn answer(work: impl FnOnce(&mut Answer)) -> *const u64 {
    ANSWER.with(|a| {
        let done = catch_unwind(AssertUnwindSafe(|| {
            let mut all = a.borrow_mut();
            all.clear();
            work(&mut all);
            all.ready()
        }));
        done.unwrap_or_else(|why| {
            failed(why);
            std::ptr::null()
        })
    })
}

#[no_mangle]
pub extern "C" fn dgrs_why() -> *const u64 {
    ANSWER.with(|a| a.borrow_mut().ready())
}

#[no_mangle]
pub extern "C" fn dgrs_put(p: *const u8, n: u64) {
    let s = String::from_utf8_lossy(items(&Call, p, n as i64)).into_owned();
    TEXTS.with(|t| t.borrow_mut().push_back(s));
}

#[no_mangle]
pub extern "C" fn dgrs_close(id: i64) {
    let old = OBJECTS.try_with(|o| o.borrow_mut().remove(&id)).ok();
    let _ = catch_unwind(AssertUnwindSafe(|| drop(old)));
}
