fn main() {
    let n: i64 = 10000000;
    let mut composite: Vec<bool> = Vec::new();
    for _ in 0..=n {
        composite.push(false);
    }
    let mut count: i64 = 0;
    for i in 2..=n {
        if !composite[i as usize] {
            count += 1;
            let mut j = i * i;
            while j <= n {
                composite[j as usize] = true;
                j += i;
            }
        }
    }
    println!("{}", count);
}
