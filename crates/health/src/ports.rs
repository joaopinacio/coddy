use std::future::Future;

use crate::domain::HealthError;

pub trait DatabaseProbe: Send + Sync + 'static {
    fn ping(&self) -> impl Future<Output = Result<(), HealthError>> + Send;
}
