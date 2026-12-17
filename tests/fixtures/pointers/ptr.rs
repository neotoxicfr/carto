fn double(x: i32) -> i32 {
    x * 2
}

fn triple(x: i32) -> i32 {
    x * 3
}

pub fn table() -> [fn(i32) -> i32; 2] {
    let first = double;
    [first, triple]
}
