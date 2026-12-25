use platform::Error;

#[derive(Debug, Clone)]
pub struct Besteron;

impl Besteron {
    pub fn new(_api: &str) -> Result<Self, Error> {
        Ok(Self)
    }
}
