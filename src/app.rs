use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::SecurityHeaders;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::{Application, model};

use crate::http::middleware::{browser_hardening, share_page_data};
use crate::models::User;
use crate::routes;
use crate::services::registry::RegistryError;
use crate::services::sso;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_services(|app| {
            app.social().extend(sso::PROVIDER, |_| sso::Oidc);
        })
        .with_routing(|routing, _| {
            routing.web(routes::web::routes).health("/up");
        })
        .with_middleware(|middleware, _| {
            // X-Forwarded-* only counts when a proxy on a private address sent it, so nobody can
            // fake the address that the sign-in limit and the audit log go by...
            middleware.trust_proxies([
                "10.0.0.0/8",
                "172.16.0.0/12",
                "192.168.0.0/16",
                "127.0.0.0/8",
                "::1/128",
                "fc00::/7",
            ]);
            middleware.trust_forwarded_headers(["X-Forwarded-For", "X-Forwarded-Proto"]);
            middleware.remove::<SecurityHeaders>().append(browser_hardening);
            middleware.web(|web| {
                web.append(share_page_data);
            });
        })
        .with_views(|views, _| {
            views.share("version", modelkeeper_registry::VERSION);
            views.minijinja(|templates| {
                templates.add_filter("bytes", human_bytes);
                templates.add_filter("ago", time_ago);
                templates.add_filter("short_digest", short_digest);
            });
        })
        .with_errors(|errors, _| {
            // The registry is another program: say what is wrong with it instead of a blank 500...
            errors.dont_report::<RegistryError>();
            errors.render(|error: &RegistryError, request, status| {
                if request.method() != "GET" {
                    return Some(Redirect::back().with("warn", error.to_string()).into_response());
                }
                if matches!(error, RegistryError::NotFound) {
                    return Some((status, view("errors.missing", ())).into_response());
                }
                let page = view("errors.registry", data! { message => error.to_string() });
                Some((status, page).into_response())
            });
        })
}

pub fn create() -> Application {
    configure().create()
}

/// Decimal units, like Ollama shows them.
fn human_bytes(bytes: u64) -> String {
    let units = [("TB", 1e12), ("GB", 1e9), ("MB", 1e6), ("kB", 1e3)];
    for (unit, size) in units {
        let value = bytes as f64 / size;
        if value >= 1.0 {
            return if value < 10.0 { format!("{value:.1} {unit}") } else { format!("{value:.0} {unit}") };
        }
    }
    format!("{bytes} B")
}

/// A time from the registry, in seconds since 1970.
fn time_ago(seconds: Option<i64>) -> String {
    match seconds.filter(|s| *s > 0).and_then(|s| Timestamp::from_second(s).ok()) {
        Some(time) => time.for_humans(),
        None => "never".into(),
    }
}

fn short_digest(digest: String) -> String {
    digest.trim_start_matches("sha256:").chars().take(12).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_ollamas() {
        let sizes =
            [(0, "0 B"), (999, "999 B"), (1_500, "1.5 kB"), (4_700_000_000, "4.7 GB"), (42_000_000_000, "42 GB")];
        for (bytes, text) in sizes {
            assert_eq!(human_bytes(bytes), text);
        }
    }

    #[test]
    fn digests_are_shortened() {
        assert_eq!(short_digest(format!("sha256:{}", "ab".repeat(32))), "abababababab");
    }
}
