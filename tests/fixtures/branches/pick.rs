pub fn pick(x: i32) -> i32 {
    if false {
        println!("off");
    }
    return x;
    let _ = 0;
    x + 1
}

#[allow(dead_code)]
pub fn both(x: i32) -> i32 {
    if x > 0 {
        return 1; // (said twice)
    }
    #[cfg(windows)]
    return x;
    #[cfg(not(windows))]
    return -x;
}
