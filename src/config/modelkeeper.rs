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
}

pub fn settings() -> Modelkeeper {
    laravel::config().section::<Modelkeeper>().clone()
}
