//! Where plugin requests and catalog downloads run: the backend runtime and
//! one shared async client that follows the app's proxy settings.

use std::future::Future;

use reqwest::Client;
use tokio::runtime::Handle;

use crate::settings::ProxyConfig;

#[derive(Default)]
pub struct Transport {
    handle: Option<Handle>,
    /// Headless tests have no backend; they run on a runtime of their own.
    #[cfg(test)]
    private: Option<tokio::runtime::Runtime>,
    proxy: ProxyConfig,
    client: Option<Result<Client, String>>,
}

impl Transport {
    /// Work runs on `handle`. The first one given is kept.
    pub fn set_runtime(&mut self, handle: &Handle) {
        if self.handle.is_none() {
            self.handle = Some(handle.clone());
        }
    }

    /// The shared client is rebuilt when the proxy settings change.
    pub fn set_proxy(&mut self, proxy: &ProxyConfig) {
        if self.proxy != *proxy {
            proxy.clone_into(&mut self.proxy);
            self.client = None;
        }
    }

    /// The shared client; an invalid proxy setting is an error here, never a
    /// request that bypasses the proxy.
    pub fn client(&mut self) -> Result<Client, String> {
        self.client
            .get_or_insert_with(|| crate::http::build_plain_client(&self.proxy))
            .clone()
    }

    /// Runs `work` on the runtime.
    pub fn spawn(&mut self, work: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
        let handle = self.handle()?;
        drop(handle.spawn(work));
        Ok(())
    }

    /// Whether work runs on the test-only runtime instead of a given one.
    #[cfg(test)]
    pub fn uses_private_runtime(&self) -> bool {
        self.private.is_some()
    }

    #[cfg(not(test))]
    fn handle(&mut self) -> Result<Handle, String> {
        self.handle
            .clone()
            .ok_or_else(|| "the network is not available yet".to_owned())
    }

    #[cfg(test)]
    fn handle(&mut self) -> Result<Handle, String> {
        if let Some(handle) = &self.handle {
            return Ok(handle.clone());
        }
        if self.private.is_none() {
            self.private = Some(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?,
            );
        }
        self.private
            .as_ref()
            .map(|runtime| runtime.handle().clone())
            .ok_or_else(|| "no runtime".to_owned())
    }
}
