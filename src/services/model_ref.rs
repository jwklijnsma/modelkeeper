use modelkeeper_registry::{admin, names};

use crate::config::modelkeeper::settings;

/// The full name of a model in the registry: host/project/model:tag.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelRef {
    pub project: String,
    pub model: String,
    pub tag: String,
}

impl ModelRef {
    /// None when a part is not a name Ollama accepts.
    pub fn new(project: &str, model: &str, tag: &str) -> Option<Self> {
        let valid = names::valid_project(project) && names::valid_model(model) && names::valid_tag(tag);
        valid.then(|| Self { project: project.into(), model: model.into(), tag: tag.into() })
    }

    /// The name a model of an Ollama server gets in a project: `qwen3:8b` or
    /// `models.lan/team/assistant:v2` keep their last part and tag.
    pub fn for_import(project: &str, source: &str) -> Option<Self> {
        let last = source.rsplit('/').next()?;
        let (model, tag) = last.split_once(':').unwrap_or((last, "latest"));
        Self::new(project, model, tag)
    }

    /// Host and port, as they appear in the name of a model.
    pub fn host() -> String {
        let url = settings().public_url;
        url.split_once("://").map_or(url.as_str(), |(_, host)| host).trim_end_matches('/').to_string()
    }

    /// Plain http: Ollama wants to hear that this is on purpose.
    pub fn insecure() -> bool {
        settings().public_url.starts_with("http://")
    }

    pub fn short(&self) -> String {
        format!("{}/{}:{}", self.project, self.model, self.tag)
    }

    pub fn full(&self) -> String {
        format!("{}/{}", Self::host(), self.short())
    }

    /// `ollama pull ...`, ready to paste.
    pub fn command(&self, verb: &str) -> String {
        let flag = if Self::insecure() { " --insecure" } else { "" };
        format!("ollama {verb} {}{flag}", self.full())
    }

    pub fn for_registry(&self) -> admin::Name {
        admin::Name { project: self.project.clone(), model: self.model.clone(), tag: self.tag.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_models_keep_their_last_name() {
        let name = |source| ModelRef::for_import("team", source).map(|r| r.short());
        assert_eq!(name("qwen3:8b").as_deref(), Some("team/qwen3:8b"));
        assert_eq!(name("qwen3").as_deref(), Some("team/qwen3:latest"));
        assert_eq!(name("models.lan:5000/other/assistant:v2").as_deref(), Some("team/assistant:v2"));
        assert_eq!(name("hf.co/someone/..:x"), None);
    }
}
