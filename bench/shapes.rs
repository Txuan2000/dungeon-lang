enum Shape {
    Circle(i64),
    Label(String),
    Box(i64, i64),
}

fn pick(i: i64) -> Shape {
    if i % 16 == 0 {
        return Shape::Label("abc".to_string());
    }
    if i % 2 == 0 {
        return Shape::Circle(i % 10);
    }
    Shape::Box(i % 5, i % 7)
}

fn area(s: Shape) -> i64 {
    match s {
        Shape::Circle(r) => 3 * r * r,
        Shape::Label(t) => t.len() as i64,
        Shape::Box(a, b) => a * b,
    }
}

fn main() {
    let mut total = 0i64;
    for i in 0..60_000_000 {
        total += area(pick(i));
    }
    println!("{total}");
}
