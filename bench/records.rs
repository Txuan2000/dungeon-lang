struct User {
    name: String,
    city: String,
    age: i64,
}

fn make(i: i64) -> User {
    User {
        name: format!("user{}", i % 100),
        city: "Hue".to_string(),
        age: i % 90,
    }
}

fn score(u: User) -> i64 {
    let tag = u.name + &u.city;
    tag.len() as i64 + u.age
}

fn main() {
    let mut total = 0i64;
    for i in 0..4_000_000 {
        total += score(make(i));
    }
    println!("{total}");
}
