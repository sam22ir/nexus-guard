//! Stopping a sign-in that is waiting.

use tokio_util::sync::CancellationToken;

/// Cancels one sign-in. Clone it before calling `wait`, which consumes the sign-in, and
/// hand the clone to whatever shows the Cancel button. Cancelling is safe at any time and
/// more than once; a cancelled sign-in saves nothing.
#[derive(Clone, Default)]
pub struct CancelHandle(CancellationToken);

impl CancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    pub(crate) async fn cancelled(&self) {
        self.0.cancelled().await;
    }
}
