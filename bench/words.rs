fn first(line: &str) -> String {
    let parts: Vec<String> = line.split(' ').map(str::to_string).collect();
    if parts.is_empty() {
        return String::new();
    }
    parts[0].clone()
}

fn same(a: &str, b: &str) -> bool {
    a == b
}

fn main() {
    let lines = ["the quick fox", "a b c d", "hello world", "x"];
    let mut n = 0i64;
    for _ in 0..1_500_000 {
        for line in lines {
            let w = first(line);
            if same(&w, "hello") || w.starts_with('t') {
                n += w.len() as i64;
            }
        }
    }
    println!("{n}");
}
