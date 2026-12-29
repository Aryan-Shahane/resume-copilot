//! One HTTPS client for the model APIs, using Windows' own TLS.

use std::sync::{Arc, OnceLock};

pub fn agent() -> ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            let tls = native_tls::TlsConnector::new().expect("TLS is unavailable");
            ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).build()
        })
        .clone()
}
