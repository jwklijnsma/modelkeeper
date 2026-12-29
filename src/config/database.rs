use laravel::config::database::{ConnectionConfig, Database};
use laravel::config::{self, Env};

/// SQLite in storage/app unless DB_CONNECTION=postgres and DATABASE_URL say otherwise.
#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);
    let sqlite = "sqlite://storage/app/database.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000";
    database.add_connection("sqlite", ConnectionConfig::new(sqlite)).apply_env(env);
    database
        .add_connection("postgres", ConnectionConfig::new("postgres://postgres@127.0.0.1/modelkeeper"))
        .apply_env(env);
    database
}
