use serde::Deserialize;
use serde_json::Value;

/// The plugin API version this build implements.
pub const API_VERSION: u32 = 1;

const MAX_ID_LEN: usize = 64;
const MAX_SETTINGS: usize = 64;
const MAX_KEY_LEN: usize = 64;
const MAX_CHOICES: usize = 64;
const MAX_LABEL_CHARS: usize = 200;
/// Longest value a text setting keeps, in characters.
pub const MAX_TEXT_SETTING: usize = 1024;
const DEFAULT_COLOR: &str = "#ffffff";

/// One entry of the plugin's settings schema (`[[settings]]` in
/// `plugin.toml`).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(try_from = "RawSetting")]
pub struct Setting {
    pub key: String,
    pub label: String,
    pub description: String,
    pub kind: SettingKind,
    /// Already valid for `kind`.
    pub default: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingKind {
    Bool,
    Number {
        min: f64,
        max: f64,
        step: Option<f64>,
    },
    Text,
    Choice(Vec<String>),
    /// `#rrggbb` or `#rrggbbaa`.
    Color,
}

impl SettingKind {
    /// The form of `value` this kind accepts, or `None` when it is not one.
    /// Numbers are clamped to their range, colours written in lowercase.
    pub fn coerce(&self, value: &Value) -> Option<Value> {
        match self {
            Self::Bool => value.as_bool().map(Value::Bool),
            Self::Number { min, max, .. } => value
                .as_f64()
                .filter(|number| number.is_finite())
                .map(|number| Value::from(number.clamp(*min, *max))),
            Self::Text => value
                .as_str()
                .map(|text| Value::String(text.chars().take(MAX_TEXT_SETTING).collect())),
            Self::Choice(choices) => value
                .as_str()
                .filter(|text| choices.iter().any(|choice| choice == text))
                .map(|text| Value::String(text.to_owned())),
            Self::Color => value
                .as_str()
                .filter(|text| is_color(text))
                .map(|text| Value::String(text.to_ascii_lowercase())),
        }
    }

    fn fallback(&self) -> Value {
        match self {
            Self::Bool => Value::Bool(false),
            Self::Number { min, .. } => Value::from(*min),
            Self::Text => Value::String(String::new()),
            Self::Choice(choices) => Value::String(choices.first().cloned().unwrap_or_default()),
            Self::Color => Value::String(DEFAULT_COLOR.to_owned()),
        }
    }
}

fn is_color(text: &str) -> bool {
    let digits = text.strip_prefix('#').unwrap_or("");
    matches!(digits.len(), 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

impl Setting {
    /// The value to use for what `plugins.json` holds: the stored value when
    /// it is still valid, otherwise the default.
    pub fn resolve(&self, stored: Option<&Value>) -> Value {
        stored
            .and_then(|value| self.kind.coerce(value))
            .unwrap_or_else(|| self.default.clone())
    }
}

#[derive(Deserialize)]
struct RawSetting {
    key: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    description: String,
    default: Option<toml::Value>,
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
    choices: Option<Vec<String>>,
}

impl RawSetting {
    fn kind(&self) -> Result<SettingKind, String> {
        let key = &self.key;
        Ok(match self.kind.as_str() {
            "bool" => SettingKind::Bool,
            "number" => {
                let (Some(min), Some(max)) = (self.min, self.max) else {
                    return Err(format!("number setting {key:?} needs min and max"));
                };
                if !(min.is_finite() && max.is_finite() && min <= max) {
                    return Err(format!("number setting {key:?} needs min <= max"));
                }
                if self
                    .step
                    .is_some_and(|step| !(step.is_finite() && step > 0.0))
                {
                    return Err(format!("number setting {key:?} needs a positive step"));
                }
                SettingKind::Number {
                    min,
                    max,
                    step: self.step,
                }
            }
            "string" => SettingKind::Text,
            "choice" => {
                let choices = self.choices.clone().unwrap_or_default();
                if choices.is_empty()
                    || choices.len() > MAX_CHOICES
                    || choices.iter().any(String::is_empty)
                {
                    return Err(format!(
                        "choice setting {key:?} needs 1 to {MAX_CHOICES} non-empty choices"
                    ));
                }
                SettingKind::Choice(choices)
            }
            "color" => SettingKind::Color,
            other => {
                return Err(format!(
                    "setting {key:?} has unknown type {other:?} \
                     (use bool, number, string, choice or color)"
                ));
            }
        })
    }

    fn default(&self, kind: &SettingKind) -> Result<Value, String> {
        let key = &self.key;
        let wrong = || format!("default of setting {key:?} does not fit its type");
        let Some(given) = &self.default else {
            return Ok(kind.fallback());
        };
        let value = match (kind, given) {
            (SettingKind::Bool, toml::Value::Boolean(on)) => Value::Bool(*on),
            (SettingKind::Number { min, max, .. }, number) => {
                let number = match number {
                    toml::Value::Float(float) => *float,
                    #[allow(clippy::cast_precision_loss)]
                    toml::Value::Integer(int) => *int as f64,
                    _ => return Err(wrong()),
                };
                if !(*min..=*max).contains(&number) {
                    return Err(format!("default of setting {key:?} is outside min..max"));
                }
                Value::from(number)
            }
            (
                SettingKind::Text | SettingKind::Choice(_) | SettingKind::Color,
                toml::Value::String(text),
            ) => Value::String(text.clone()),
            _ => return Err(wrong()),
        };
        kind.coerce(&value).ok_or_else(wrong)
    }
}

impl TryFrom<RawSetting> for Setting {
    type Error = String;

    fn try_from(raw: RawSetting) -> Result<Self, String> {
        let key_ok = !raw.key.is_empty()
            && raw.key.len() <= MAX_KEY_LEN
            && raw
                .key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !key_ok {
            return Err(format!(
                "invalid setting key {:?}: use lowercase letters, digits, '-' and '_' (max {MAX_KEY_LEN})",
                raw.key
            ));
        }
        let kind = raw.kind()?;
        let default = raw.default(&kind)?;
        let label = if raw.label.trim().is_empty() {
            raw.key.clone()
        } else {
            raw.label.chars().take(MAX_LABEL_CHARS).collect()
        };
        Ok(Self {
            key: raw.key,
            label,
            description: raw.description.chars().take(MAX_LABEL_CHARS * 2).collect(),
            kind,
            default,
        })
    }
}

/// `plugin.toml`. Unknown keys are ignored so later manifest sections do not
/// break older hosts.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// A png or jpeg file inside the plugin folder, used as its icon. Only
    /// read when the page shows the plugin, so a bad one never stops it.
    #[serde(default, deserialize_with = "lenient_string")]
    pub icon: Option<String>,
    pub api_version: u32,
    pub entry: String,
    #[serde(default)]
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub permissions: Permissions,
}

/// A value of any other type than a string counts as absent, so a wrong
/// `icon` never fails the manifest.
fn lenient_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.as_str().map(str::to_owned))
}

/// What a plugin asks the owner to allow.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Permissions {
    /// Hosts it may send HTTP requests to.
    #[serde(default)]
    pub network: Vec<String>,
    /// Setting the graphics driver's present method for Spotifast.
    #[serde(default)]
    pub gpu_driver: bool,
}

/// Plugin ids are folder names: lowercase letters, digits, `-` and `_`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !id.starts_with(['-', '_'])
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut manifest: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        manifest.validate()?;
        manifest.permissions.network = super::net::normalize_hosts(&manifest.permissions.network)?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.id) {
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
        if self.settings.len() > MAX_SETTINGS {
            return Err(format!("at most {MAX_SETTINGS} settings are allowed"));
        }
        for (at, setting) in self.settings.iter().enumerate() {
            if self.settings[..at]
                .iter()
                .any(|other| other.key == setting.key)
            {
                return Err(format!("duplicate setting key {:?}", setting.key));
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
