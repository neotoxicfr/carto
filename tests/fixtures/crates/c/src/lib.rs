// does not depend on alpha-core: its own shared_thing is not there
pub fn caller_c() -> u32 {
    shared_thing()
}
