use laravel::config::Section;

#[derive(Clone, Section)]
pub struct Modelkeeper {
    /// Admin API of the registry (its second port).
    #[env("MK_REGISTRY_URL", default = "http://127.0.0.1:5001")]
    pub registry_url: String,

    /// Secret shared with the registry: the same value on both sides.
    #[env("MK_REGISTRY_TOKEN", required)]
    pub registry_token: String,

    /// Address the Ollama servers use for the registry. With http:// they need --insecure.
    #[env("MK_PUBLIC_URL", default = "http://localhost:5000")]
    pub public_url: String,

    /// Everybody must set up two-factor authentication.
    #[env("MK_REQUIRE_2FA", default = false)]
    pub require_2fa: bool,

    /// Single sign-on with an OpenID Connect provider: on when issuer, client id and secret are set.
    #[env("MK_OIDC_ISSUER", default = "")]
    pub sso_issuer: String,
    #[env("MK_OIDC_CLIENT_ID", default = "")]
    pub sso_client_id: String,
    #[env("MK_OIDC_CLIENT_SECRET", default = "")]
    pub sso_client_secret: String,

    /// The name on the button.
    #[env("MK_OIDC_NAME", default = "single sign-on")]
    pub sso_name: String,

    /// Groups that may sign in, comma separated. Empty: everybody the provider lets through.
    #[env("MK_OIDC_ALLOWED_GROUPS", default = "")]
    pub sso_allowed_groups: String,

    /// Groups that become operator or administrator. Both empty: roles are managed in the panel.
    #[env("MK_OIDC_OPERATOR_GROUPS", default = "")]
    pub sso_operator_groups: String,
    #[env("MK_OIDC_ADMIN_GROUPS", default = "")]
    pub sso_admin_groups: String,

    /// Link to an existing account by an address the provider does not call verified. Only when
    /// users cannot choose their own address at the provider.
    #[env("MK_OIDC_LINK_BY_EMAIL", default = false)]
    pub sso_link_by_email: bool,
}

impl Modelkeeper {
    /// Issuer, client id and secret, when all three are set.
    pub fn sso_client(&self) -> Option<(String, String, String)> {
        let set = |value: &String| Some(value.trim().to_string()).filter(|v| !v.is_empty());
        Some((set(&self.sso_issuer)?, set(&self.sso_client_id)?, set(&self.sso_client_secret)?))
    }
}

pub fn settings() -> Modelkeeper {
    laravel::config().section::<Modelkeeper>().clone()
}
