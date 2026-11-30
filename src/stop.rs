use std::{fmt, future::Future};
use tokio::sync::watch;

#[derive(Clone, Debug, Default)]
pub(crate) struct Stop(watch::Sender<bool>);

#[derive(Debug)]
pub(crate) struct Stopped;

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stopped by operator")
    }
}
impl std::error::Error for Stopped {}

impl Stop {
    pub(crate) fn request(&self) {
        self.0.send_replace(true);
    }

    pub(crate) fn requested(&self) -> bool {
        *self.0.borrow()
    }

    pub(crate) fn check(&self) -> anyhow::Result<()> {
        if self.requested() {
            Err(Stopped.into())
        } else {
            Ok(())
        }
    }

    pub(crate) async fn wait(&self) {
        let mut receiver = self.0.subscribe();
        let _ = receiver.wait_for(|stop| *stop).await;
    }

    pub(crate) async fn during<T>(
        &self,
        work: impl Future<Output = anyhow::Result<T>>,
    ) -> anyhow::Result<T> {
        tokio::select! {
            biased;
            _ = self.wait() => Err(Stopped.into()),
            result = work => result,
        }
    }
}
