extern "C" {
    fn add(a: i32, b: i32) -> i32;
}

pub fn total() -> i32 {
    unsafe { add(1, 2) }
}

pub fn twice() -> i32 {
    total() + total()
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        assert_eq!(super::twice(), 6);
    }
}
