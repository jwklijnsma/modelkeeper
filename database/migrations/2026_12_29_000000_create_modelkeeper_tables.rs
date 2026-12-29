use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("projects", |table| {
            table.id();
            table.string("name").unique();
            table.string("description").nullable();
            table.string("kind");
            table.boolean("public").default(false);
            table.boolean("immutable_tags").default(false);
            table.integer("quota_gb").nullable();
            table.string("upstream_url").nullable();
            table.string("upstream_namespace").nullable();
            table.integer("refresh_minutes").default(60);
            table.integer("expire_days").nullable();
            table.timestamps();
        })
        .await?;

    // Whoever talks to the registry: an Ollama server (by its key) or a tool (by a token)...
    tx.schema()
        .create("clients", |table| {
            table.id();
            table.string("name").unique();
            table.string("kind");
            table.string("public_key").nullable().unique();
            table.string("token_sha256").nullable();
            table.boolean("active").default(true);
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("grants", |table| {
            table.id();
            table.foreign_id("client_id").constrained().cascade_on_delete();
            table.foreign_id("project_id").constrained().cascade_on_delete();
            table.string("access");
            table.unique(["client_id", "project_id"]);
        })
        .await?;

    tx.schema()
        .create("servers", |table| {
            table.id();
            table.string("name").unique();
            table.string("url");
            table.string("version").nullable();
            table.json("models").nullable();
            table.string("last_error").nullable();
            table.timestamp("checked_at").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("transfers", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.string("started_by").nullable();
            table.string("job_id").index();
            table.string("kind");
            table.string("model");
            table.string("state").index();
            table.text("status");
            table.big_integer("completed").default(0);
            table.big_integer("total").default(0);
            table.timestamp("finished_at").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("audit_logs", |table| {
            table.id();
            table.string("actor").nullable();
            table.string("action").index();
            table.string("subject").nullable();
            table.string("details").nullable();
            table.string("ip").nullable();
            table.timestamp("created_at").index();
        })
        .await
}
