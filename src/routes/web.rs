use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::prelude::*;

use crate::http::handlers::{
    account, audit, auth, catalog, clients, dashboard, projects, servers, sso, tags, transfers, users,
};
use crate::http::middleware::{admins_only, check_account, operators_only};

pub fn routes(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
        route.get("/two-factor", auth::show_challenge);
        route.post("/two-factor", auth::challenge);
        route.get("/auth/login", sso::redirect);
        route.get("/auth/callback", sso::callback);
    });

    route.middleware((Authenticate, check_account)).group(|route| {
        route.post("/logout", auth::logout);
        route.get("/account", account::show);
        route.put("/account/password", account::update_password);
        route.post("/account/two-factor", account::enable_two_factor);
        route.post("/account/two-factor/confirm", account::confirm_two_factor);
        route.delete("/account/two-factor", account::disable_two_factor);

        // Everyone who is signed in may look...
        route.get("/", dashboard::index);
        route.get("/activity", dashboard::activity);
        route.get("/models", catalog::index);
        route.get("/models/{project}/{model}", catalog::show);
        route.get("/models/{project}/{model}/{tag}", tags::show);
        route.get("/projects", projects::index);
        route.get("/clients", clients::index);
        route.get("/servers", servers::index);
        route.get("/servers/{server}", servers::show);
        route.get("/transfers", transfers::index);

        // Operators and administrators change things...
        route.middleware(operators_only).group(|route| {
            route.post("/cleanup", dashboard::cleanup);

            route.delete("/models/{project}/{model}", catalog::destroy);
            route.delete("/models/{project}/{model}/{tag}", tags::destroy);
            route.post("/models/{project}/{model}/{tag}/deploy", tags::deploy);
            route.post("/models/{project}/{model}/{tag}/copy", tags::copy);

            route.get("/projects/create", projects::create);
            route.post("/projects", projects::store);
            route.get("/projects/{project}/edit", projects::edit);
            route.put("/projects/{project}", projects::update);
            route.delete("/projects/{project}", projects::destroy);

            route.get("/clients/create", clients::create);
            route.post("/clients", clients::store);
            route.get("/clients/{client}/edit", clients::edit);
            route.put("/clients/{client}", clients::update);
            route.post("/clients/{client}/token", clients::replace_token);
            route.delete("/clients/{client}", clients::destroy);

            route.get("/servers/create", servers::create);
            route.post("/servers", servers::store);
            route.get("/servers/{server}/edit", servers::edit);
            route.put("/servers/{server}", servers::update);
            route.post("/servers/{server}/check", servers::check);
            route.post("/servers/{server}/import", servers::import);
            route.delete("/servers/{server}/models", servers::delete_model);
            route.delete("/servers/{server}", servers::destroy);

            route.post("/transfers/{transfer}/cancel", transfers::cancel);
        });

        // Administrators manage people...
        route.middleware(admins_only).group(|route| {
            route.get("/users", users::index);
            route.get("/users/create", users::create);
            route.post("/users", users::store);
            route.get("/users/{user}/edit", users::edit);
            route.put("/users/{user}", users::update);
            route.post("/users/{user}/reset-two-factor", users::reset_two_factor);
            route.delete("/users/{user}", users::destroy);
            route.get("/audit", audit::index);
        });
    });
}
