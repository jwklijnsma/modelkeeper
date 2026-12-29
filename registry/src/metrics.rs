//! Counters for Prometheus.

use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

#[derive(Default)]
pub struct Metrics {
    pub pulls: AtomicU64,
    pub pushes: AtomicU64,
    pub sent_bytes: AtomicU64,
    pub received_bytes: AtomicU64,
    pub upstream_bytes: AtomicU64,
    pub cache_hits: AtomicU64,
    pub cache_misses: AtomicU64,
    pub logins_failed: AtomicU64,
}

impl Metrics {
    pub fn render(&self, gauges: &[(&str, &str, u64)]) -> String {
        let mut out = String::new();
        let counters = [
            ("pulls_total", "Models pulled (manifests served)", &self.pulls),
            ("pushes_total", "Models pushed", &self.pushes),
            ("sent_bytes_total", "Bytes of model files sent to clients", &self.sent_bytes),
            ("received_bytes_total", "Bytes of model files received from clients", &self.received_bytes),
            ("upstream_bytes_total", "Bytes fetched from upstream registries", &self.upstream_bytes),
            ("cache_hits_total", "Requests for upstream files answered from disk", &self.cache_hits),
            ("cache_misses_total", "Requests for upstream files that had to be fetched", &self.cache_misses),
            ("logins_failed_total", "Refused logins", &self.logins_failed),
        ];
        for (name, help, value) in counters {
            let value = value.load(Relaxed);
            let _ = writeln!(
                out,
                "# HELP modelkeeper_{name} {help}\n# TYPE modelkeeper_{name} counter\nmodelkeeper_{name} {value}"
            );
        }
        for (name, help, value) in gauges {
            let _ = writeln!(
                out,
                "# HELP modelkeeper_{name} {help}\n# TYPE modelkeeper_{name} gauge\nmodelkeeper_{name} {value}"
            );
        }
        out
    }
}
