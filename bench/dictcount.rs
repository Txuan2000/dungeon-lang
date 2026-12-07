use std::collections::HashMap;
fn main() {
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut x: i64 = 12345;
    for _ in 0..3000000 {
        x = (x * 1103515245 + 12345) % 2147483648;
        let k = x % 100003;
        *counts.entry(k).or_insert(0) += 1;
    }
    let mut best: i64 = 0;
    for v in counts.values() {
        if *v > best {
            best = *v;
        }
    }
    println!("{}", counts.len());
    println!("{}", best);
}
