fn window(i: i64) -> Vec<i64> {
    vec![i, i + 1, i + 2]
}

fn sum(i: i64) -> i64 {
    let w = window(i);
    let mut s = 0;
    for x in &w {
        s += x;
    }
    s
}

fn main() {
    let mut total = 0i64;
    for i in 0..20_000_000 {
        total += sum(i) % 7;
    }
    println!("{total}");
}
