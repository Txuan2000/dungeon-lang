fn main() {
    let mut s = String::new();
    for i in 0..200000 {
        s += "ab";
        if i % 3 == 0 {
            s += "c";
        }
    }
    println!("{}", s.len());
}
