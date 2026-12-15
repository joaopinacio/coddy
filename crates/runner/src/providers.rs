use std::future::Future;
use std::pin::Pin;

use provider::{Invocation, Limits, Output, Provider, ProviderError};
use runner_protocol::ProviderName;

type RunFuture<'a> = Pin<Box<dyn Future<Output = Result<Output, ProviderError>> + Send + 'a>>;

trait Erased: Send + Sync {
    fn run<'a>(&'a self, invocation: &'a Invocation, limits: &'a Limits) -> RunFuture<'a>;
}

impl<P: Provider> Erased for P {
    fn run<'a>(&'a self, invocation: &'a Invocation, limits: &'a Limits) -> RunFuture<'a> {
        Box::pin(Provider::run(self, invocation, limits))
    }
}

#[derive(Default)]
pub struct Providers {
    entries: Vec<(ProviderName, Box<dyn Erased>)>,
}

impl Providers {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn single(name: ProviderName, provider: impl Provider) -> Self {
        Self::new().with(name, provider)
    }

    #[must_use]
    pub fn with(mut self, name: ProviderName, provider: impl Provider) -> Self {
        self.entries.retain(|(known, _)| *known != name);
        self.entries.push((name, Box::new(provider)));
        self
    }

    pub fn names(&self) -> Vec<ProviderName> {
        self.entries.iter().map(|(name, _)| *name).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub async fn run(
        &self,
        name: ProviderName,
        invocation: &Invocation,
        limits: &Limits,
    ) -> Result<Output, ProviderError> {
        let Some((_, provider)) = self.entries.iter().find(|(known, _)| *known == name) else {
            return Err(ProviderError::Failed(format!(
                "this runner does not serve the {name:?} provider"
            )));
        };
        provider.run(invocation, limits).await
    }
}
