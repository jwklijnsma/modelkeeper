use laravel::console::{Console, command};
use laravel::hash::Password;
use laravel::model::{create, update};

use crate::models::{Role, User};

/// Create a user, or give an existing one a new password and role.
///
/// The password is read from MK_ADMIN_PASSWORD, so it does not end up in the shell history.
#[command("modelkeeper:user")]
async fn user(
    email: String,
    #[arg(long)] name: Option<String>,
    /// viewer, operator or admin
    #[arg(long, default_value = "admin")]
    role: String,
    /// Do nothing when there is a user already (first start).
    #[arg(long)]
    if_no_users: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    if if_no_users && User::query().exists().await? {
        return Ok(0);
    }
    let role = match role.as_str() {
        "viewer" => Role::Viewer,
        "operator" => Role::Operator,
        "admin" => Role::Admin,
        _ => {
            console.error("The role is viewer, operator or admin.");
            return Ok(1);
        }
    };
    let password = std::env::var("MK_ADMIN_PASSWORD").unwrap_or_default();
    if password.chars().count() < 12 {
        console.error("Set MK_ADMIN_PASSWORD to a password of at least 12 characters.");
        return Ok(1);
    }
    let password = Password::from(password);
    let email = email.trim().to_lowercase();
    if let Some(mut user) = User::first_where(User::email.eq(&email)).await? {
        update!(user { password: &password, role, active: true }).await?;
        console.success(format!("Updated {email}."));
    } else {
        create!(User { name: name.as_deref().unwrap_or("Administrator"), email: &email, password: &password, role })
            .await?;
        console.success(format!("Created {email}."));
    }
    Ok(0)
}
