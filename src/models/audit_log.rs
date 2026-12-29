use laravel::context;
use laravel::model::{create, model};
use laravel::time::Timestamp;

/// Who did what: every sign-in and every change made through the panel.
#[model]
pub struct AuditLog {
    pub id: u64,
    pub actor: Option<String>,
    pub action: String,
    pub subject: Option<String>,
    pub details: Option<String>,
    pub ip: Option<String>,
    pub created_at: Timestamp,
}

impl AuditLog {
    /// The signed-in user and address come from the request (see `share_page_data`).
    pub async fn write(action: &str, subject: &str, details: &str) -> laravel::Result<()> {
        Self::write_as(context::get_hidden("actor"), action, subject, details).await
    }

    /// Never put secrets in the details.
    pub async fn write_as(actor: Option<String>, action: &str, subject: &str, details: &str) -> laravel::Result<()> {
        let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
        create!(AuditLog {
            actor,
            action,
            subject: some(subject),
            details: some(details),
            ip: context::get_hidden::<String>("ip"),
        })
        .await?;
        Ok(())
    }
}
