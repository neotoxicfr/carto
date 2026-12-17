pub struct Acc;

impl Acc {
    fn bump(&self) -> u32 {
        1
    }

    pub fn twice(&self) -> u32 {
        self.bump() + self.bump()
    }
}

pub struct Other;

impl Other {
    fn bump(&self) -> u32 {
        2
    }
}

pub fn run_all(v: &[u32]) -> Vec<u32> {
    v.iter().copied().map(double).collect()
}

fn double(x: u32) -> u32 {
    x * 2
}
