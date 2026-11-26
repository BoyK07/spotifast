use serde::Deserialize;

/// The plugin API version this build implements.
pub const API_VERSION: u32 = 1;

const MAX_ID_LEN: usize = 64;

/// `plugin.toml`. Unknown keys are ignored so later manifest sections do not
/// break older hosts.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub api_version: u32,
    pub entry: String,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let manifest: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), String> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= MAX_ID_LEN
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            && !self.id.starts_with(['-', '_']);
        if !id_ok {
            return Err(format!(
                "invalid id {:?}: use lowercase letters, digits, '-' and '_' (max {MAX_ID_LEN})",
                self.id
            ));
        }
        for (field, value) in [
            ("name", &self.name),
            ("version", &self.version),
            ("entry", &self.entry),
        ] {
            if value.trim().is_empty() {
                return Err(format!("{field} must not be empty"));
            }
        }
        if self.api_version != API_VERSION {
            return Err(format!(
                "plugin needs plugin API version {}, this Spotifast provides version {API_VERSION}",
                self.api_version
            ));
        }
        Ok(())
    }
}
