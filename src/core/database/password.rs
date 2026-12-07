use std::fmt;
use zeroize::Zeroizing;

#[derive(Clone, PartialEq)]
pub struct SavedPassword(Zeroizing<String>);

impl SavedPassword {
    pub fn new(password: String) -> Option<Self> {
        (!password.is_empty()).then(|| Self(Zeroizing::new(password)))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for SavedPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SavedPassword(..)")
    }
}
