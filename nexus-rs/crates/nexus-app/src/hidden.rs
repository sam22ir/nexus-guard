//! Text that must never reach a log, a panic message or a test failure by accident: sign-in
//! links (they carry the OAuth `state`), the local access token, the device code on its way
//! through messages. `Debug` prints a fixed placeholder; the text is read with `expose` at
//! the one place that needs it (opening the link, copying it, drawing the code).

#[derive(Clone, PartialEq, Eq)]
pub struct Hidden(String);

impl Hidden {
    pub fn new(text: impl Into<String>) -> Self {
        Hidden(text.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hidden(..)")
    }
}
