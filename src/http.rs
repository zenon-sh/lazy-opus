//! HTTP settings shared by the hosting and Jira clients.

use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig};

/// An agent that returns error statuses as responses (to read the service's
/// message), with a timeout and the system's certificates: company proxies
/// often add their own.
pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("lazy-opus")
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}
