use std::collections::HashMap;

#[repr(C)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[no_mangle]
pub extern "C" fn shapes_mid(a: Point, b: Point) -> Point {
    Point {
        x: (a.x + b.x) / 2.0,
        y: (a.y + b.y) / 2.0,
    }
}

#[no_mangle]
pub extern "C" fn shapes_threads(count: i32) -> i64 {
    let work = |k| std::thread::spawn(move || (0..k as i64).collect::<Vec<_>>().iter().sum::<i64>());
    let parts: Vec<_> = (1..=count).map(work).collect();
    parts.into_iter().map(|t| t.join().unwrap()).sum()
}

#[no_mangle]
pub extern "C" fn shapes_distinct(data: *const i32, len: usize) -> i32 {
    let values = unsafe { std::slice::from_raw_parts(data, len) };
    let mut seen = HashMap::new();
    for v in values {
        *seen.entry(v).or_insert(0) += 1;
    }
    seen.len() as i32
}

#[no_mangle]
pub extern "C" fn shapes_caught(divisor: i32) -> i32 {
    std::panic::set_hook(Box::new(|_| {}));
    std::panic::catch_unwind(|| 100 / divisor).unwrap_or(-1)
}
