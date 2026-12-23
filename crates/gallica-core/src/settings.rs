//! Persistent settings.

use rust_i18n::t;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use config::{Config, Environment, File, FileFormat};
use gallica::document::PreviewSize;
use gallica::iiif::MAX_DIMENSION;
use gallica::{ClientBuilder, DEFAULT_USER_AGENT, ImageVariant, QuotaClass, Quotas};
use serde::{Deserialize, Serialize};

use crate::files::write_atomic;

/// Prefix of the environment variables that override the file:
/// `GALLICA_CONTACT`, `GALLICA_OUTPUT_DIR`,
/// `GALLICA_QUOTAS__DOCUMENT_TEXTS_PER_MINUTE` (`__` separates nested keys).
pub const ENV_PREFIX: &str = "GALLICA";

/// Where the MCP server listens when the settings do not say: this machine
/// only.
pub const DEFAULT_MCP_LISTEN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8377);

/// Errors while loading or saving settings.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// No config directory could be determined.
    #[error("no configuration directory on this system")]
    NoConfigDir,
    /// File error.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The error.
        #[source]
        source: std::io::Error,
    },
    /// The file or the environment does not hold valid settings.
    #[error("{path}: {message}")]
    Parse {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// User settings, persisted as TOML in the platform configuration directory.
///
/// Loading layers, last wins: the defaults, the file, then the `GALLICA_*`
/// environment variables (see [`ENV_PREFIX`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Contact address appended to the User-Agent. Required before a run.
    pub contact: Option<String>,
    /// Where files go.
    pub output_dir: PathBuf,
    /// How page images are fetched.
    pub variant: VariantSpec,
    /// Overwrite existing files.
    pub overwrite: bool,
    /// Also fetch the plain text of each item.
    pub save_text: bool,
    /// Restrict a periodical to these years (inclusive). They belong to a
    /// target, so the settings file does not keep them: a job file does.
    pub years: Option<(u16, u16)>,
    /// Keep only the first N items of the plan.
    pub max_issues: Option<usize>,
    /// Quota overrides, if the BnF grants more than the published limits.
    pub quotas: Option<Quotas>,
    /// Minimum delay between requests, in milliseconds.
    pub min_request_interval_ms: Option<u64>,
    /// Gallica base URL override (tests, mirrors).
    pub base_url: Option<String>,
    /// Language of the messages, a code of [`crate::lang::LANGUAGES`]. The
    /// one of the system when absent.
    pub language: Option<String>,
    /// Colours of the desktop application, those of the system when absent.
    pub theme: Option<Theme>,
    /// Address the MCP server listens on when an application starts it,
    /// [`DEFAULT_MCP_LISTEN`] when absent.
    pub mcp_listen: Option<SocketAddr>,
}

/// Colours of the desktop application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Dark on light.
    Light,
    /// Light on dark.
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        let home = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf());
        Settings {
            contact: None,
            output_dir: home.unwrap_or_else(|| PathBuf::from(".")).join("Gallica"),
            variant: VariantSpec::HighRes,
            overwrite: false,
            save_text: false,
            years: None,
            max_issues: None,
            quotas: None,
            min_request_interval_ms: None,
            base_url: None,
            language: None,
            theme: None,
            mcp_listen: None,
        }
    }
}

impl Settings {
    /// The configuration file path on this platform.
    pub fn config_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "gallica")
            .map(|d| d.config_dir().join("config.toml"))
    }

    /// Loads the settings from the configuration file (defaults when absent)
    /// and the environment.
    pub fn load() -> Result<Settings, SettingsError> {
        let path = Self::config_path().ok_or(SettingsError::NoConfigDir)?;
        Self::load_from(&path)
    }

    /// Loads the settings from a TOML file (defaults when absent) and the
    /// environment.
    pub fn load_from(path: &Path) -> Result<Settings, SettingsError> {
        Self::load_with(path, Some(Environment::with_prefix(ENV_PREFIX)))
    }

    /// Loads the settings of a file alone, without the environment: what
    /// saving starts from, so that an override does not become permanent.
    pub fn load_file(path: &Path) -> Result<Settings, SettingsError> {
        Self::load_with(path, None)
    }

    /// What a front end starts with: the settings in force, from `path` or
    /// the platform file and the environment, and those of the file alone.
    pub fn load_both(path: Option<&Path>) -> Result<(Settings, Settings), SettingsError> {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => Self::config_path().ok_or(SettingsError::NoConfigDir)?,
        };
        Ok((Self::load_from(&path)?, Self::load_file(&path)?))
    }

    fn load_with(path: &Path, env: Option<Environment>) -> Result<Settings, SettingsError> {
        let parse = |e: config::ConfigError| SettingsError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        };
        // Missing keys take their defaults through `#[serde(default)]`.
        let mut builder =
            Config::builder().add_source(File::from(path).format(FileFormat::Toml).required(false));
        if let Some(env) = env {
            builder =
                builder.add_source(env.prefix_separator("_").separator("__").try_parsing(true));
        }
        let mut settings: Settings = builder
            .build()
            .map_err(parse)?
            .try_deserialize()
            .map_err(parse)?;
        // Files written before the years stopped being saved have them.
        settings.years = None;
        Ok(settings)
    }

    /// Saves the settings to the configuration file.
    pub fn save(&self) -> Result<PathBuf, SettingsError> {
        let path = Self::config_path().ok_or(SettingsError::NoConfigDir)?;
        self.save_to(&path)?;
        Ok(path)
    }

    /// Saves the settings to a file, creating parent directories. The years
    /// are left out.
    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        let io = |source| SettingsError::Io {
            path: path.to_path_buf(),
            source,
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let kept = Settings {
            years: None,
            ..self.clone()
        };
        let text = toml::to_string_pretty(&kept).map_err(|e| SettingsError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        write_atomic(path, &text).map_err(io)
    }

    /// The User-Agent sent to Gallica.
    pub fn user_agent(&self) -> String {
        match self
            .contact
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(contact) => format!("{DEFAULT_USER_AGENT} contact:{contact}"),
            None => DEFAULT_USER_AGENT.to_string(),
        }
    }

    /// `true` when a contact address is set.
    pub fn has_contact(&self) -> bool {
        self.contact
            .as_deref()
            .map(str::trim)
            .is_some_and(|c| !c.is_empty())
    }

    /// `true` for a contact address that can be sent in a header.
    pub fn is_valid_contact(contact: &str) -> bool {
        contact.chars().all(|c| matches!(c, ' '..='~'))
    }

    /// What a job file keeps: not the contact address, since download folders
    /// get shared, nor how this computer reaches the BnF.
    pub fn for_job(&self) -> Settings {
        Settings {
            contact: None,
            quotas: None,
            min_request_interval_ms: None,
            base_url: None,
            language: None,
            theme: None,
            mcp_listen: None,
            ..self.clone()
        }
    }

    /// Takes over what a job file describes, see [`Settings::for_job`].
    pub fn apply_job(&mut self, job: Settings) {
        *self = Settings {
            contact: self.contact.take(),
            quotas: self.quotas.take(),
            min_request_interval_ms: self.min_request_interval_ms,
            base_url: self.base_url.take(),
            language: self.language.take(),
            theme: self.theme,
            mcp_listen: self.mcp_listen,
            ..job
        };
    }

    /// Where the MCP server listens.
    pub fn mcp_listen(&self) -> SocketAddr {
        self.mcp_listen.unwrap_or(DEFAULT_MCP_LISTEN)
    }

    /// The quotas in force.
    pub fn quotas(&self) -> Quotas {
        self.quotas.clone().unwrap_or_default()
    }

    /// The image variant.
    pub fn image_variant(&self) -> ImageVariant {
        self.variant.to_image_variant()
    }

    /// A client builder configured from these settings.
    pub fn client_builder(&self) -> Result<ClientBuilder, gallica::Error> {
        let mut b = gallica::Client::builder()
            .user_agent(self.user_agent())
            .quotas(self.quotas());
        if let Some(ms) = self.min_request_interval_ms {
            b = b.min_request_interval(std::time::Duration::from_millis(ms));
        }
        if let Some(url) = &self.base_url {
            b = b.base_url(url)?;
        }
        Ok(b)
    }
}

/// How page images are fetched, in a form that reads and writes as text:
/// `highres`, `medres`, `lowres`, `thumbnail`, `width:<px>`, `full`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VariantSpec {
    /// Pre-computed preview fitting in 1024×1536 px.
    #[default]
    HighRes,
    /// Pre-computed preview fitting in 512×768 px.
    MedRes,
    /// Pre-computed preview fitting in 256×384 px.
    LowRes,
    /// Pre-computed preview fitting in 128×192 px.
    Thumbnail,
    /// IIIF image scaled to this width, 1500 px at most.
    Width(u32),
    /// The largest image IIIF serves: half the master resolution. The 15 MB
    /// per minute of the BnF make it the slowest choice.
    Full,
}

impl VariantSpec {
    /// All the fixed choices, for menus (width is free-form).
    pub const CHOICES: [VariantSpec; 6] = [
        VariantSpec::HighRes,
        VariantSpec::MedRes,
        VariantSpec::LowRes,
        VariantSpec::Thumbnail,
        VariantSpec::Width(1000),
        VariantSpec::Full,
    ];

    /// The SDK variant.
    pub fn to_image_variant(self) -> ImageVariant {
        match self {
            VariantSpec::HighRes => ImageVariant::Preview(PreviewSize::HighRes),
            VariantSpec::MedRes => ImageVariant::Preview(PreviewSize::MedRes),
            VariantSpec::LowRes => ImageVariant::Preview(PreviewSize::LowRes),
            VariantSpec::Thumbnail => ImageVariant::Preview(PreviewSize::Thumbnail),
            VariantSpec::Width(w) => ImageVariant::width(w),
            VariantSpec::Full => ImageVariant::full(),
        }
    }

    /// The quota class.
    pub fn quota_class(self) -> QuotaClass {
        self.to_image_variant().quota_class()
    }

    /// `true` for the largest images, which the transfer volume of the BnF
    /// limits to a few per minute.
    pub fn is_full_resolution(self) -> bool {
        self.to_image_variant().is_full_resolution()
    }

    /// Human description.
    pub fn description(self) -> String {
        match self {
            VariantSpec::HighRes => t!("highres preview, fits 1024×1536 px, 50/min"),
            VariantSpec::MedRes => t!("medres preview, fits 512×768 px, 50/min"),
            VariantSpec::LowRes => t!("lowres preview, fits 256×384 px, 50/min"),
            VariantSpec::Thumbnail => t!("thumbnail, fits 128×192 px, 50/min"),
            VariantSpec::Width(w) if w > MAX_DIMENSION => t!(
                "IIIF %{max} px wide (the most served, not %{asked}), 15 MB/min",
                max = MAX_DIMENSION,
                asked = w
            ),
            VariantSpec::Width(w) => t!("IIIF %{width} px wide, 15 MB/min", width = w),
            VariantSpec::Full => t!("largest IIIF image, half the master, 15 MB/min"),
        }
        .into_owned()
    }
}

impl fmt::Display for VariantSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VariantSpec::HighRes => f.write_str("highres"),
            VariantSpec::MedRes => f.write_str("medres"),
            VariantSpec::LowRes => f.write_str("lowres"),
            VariantSpec::Thumbnail => f.write_str("thumbnail"),
            VariantSpec::Width(w) => write!(f, "width:{w}"),
            VariantSpec::Full => f.write_str("full"),
        }
    }
}

impl FromStr for VariantSpec {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "highres" => Ok(VariantSpec::HighRes),
            "medres" => Ok(VariantSpec::MedRes),
            "lowres" => Ok(VariantSpec::LowRes),
            "thumbnail" => Ok(VariantSpec::Thumbnail),
            "full" => Ok(VariantSpec::Full),
            other => match other
                .strip_prefix("width:")
                .or_else(|| other.strip_prefix("width="))
            {
                Some(w) => w
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|w| *w > 0)
                    .map(VariantSpec::Width)
                    .ok_or_else(|| {
                        t!("invalid width in %{text}", text = format!("{s:?}")).into_owned()
                    }),
                None => Err(t!(
                    "unknown variant %{text}: expected highres, medres, lowres, thumbnail, width:<px> or full",
                    text = format!("{s:?}")
                )
                .into_owned()),
            },
        }
    }
}

impl Serialize for VariantSpec {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for VariantSpec {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_spec_roundtrip() {
        for v in VariantSpec::CHOICES {
            assert_eq!(v.to_string().parse::<VariantSpec>().unwrap(), v);
        }
        assert_eq!(
            "WIDTH:800".parse::<VariantSpec>().unwrap(),
            VariantSpec::Width(800)
        );
        assert!("width:0".parse::<VariantSpec>().is_err());
        assert!("huge".parse::<VariantSpec>().is_err());
        assert!(VariantSpec::Full.is_full_resolution());
        assert!(!VariantSpec::Width(1500).is_full_resolution());
        assert_eq!(
            VariantSpec::Width(1000).quota_class(),
            QuotaClass::IiifImage
        );
        assert_eq!(VariantSpec::HighRes.quota_class(), QuotaClass::Preview);
        assert!(VariantSpec::Width(2000).description().contains("1500 px"));
    }

    #[test]
    fn settings_toml_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        assert_eq!(Settings::load_from(&path).unwrap(), Settings::default());
        let s = Settings {
            contact: Some("me@example.org".into()),
            variant: VariantSpec::Width(900),
            years: Some((1900, 1910)),
            quotas: Some(Quotas::unlimited()),
            ..Settings::default()
        };
        s.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("variant = \"width:900\""), "{text}");
        assert!(!text.contains("years"), "{text}");
        let kept = Settings {
            years: None,
            ..s.clone()
        };
        assert_eq!(Settings::load_from(&path).unwrap(), kept);
        // A file of an earlier version has them: they are not read.
        std::fs::write(&path, format!("years = [1914, 1914]\n{text}")).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), kept);
        assert!(s.user_agent().ends_with("contact:me@example.org"));
        assert!(!Settings::default().has_contact());
    }

    #[test]
    fn mcp_address() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(Settings::default().mcp_listen(), DEFAULT_MCP_LISTEN);
        assert!(DEFAULT_MCP_LISTEN.ip().is_loopback());
        std::fs::write(&path, "mcp_listen = \"127.0.0.1:9000\"\n").unwrap();
        let s = Settings::load_file(&path).unwrap();
        assert_eq!(s.mcp_listen().port(), 9000);
        // It says how this computer is reached: not for a job file.
        assert_eq!(s.for_job().mcp_listen, None);
        let mut here = s.clone();
        here.apply_job(Settings::default());
        assert_eq!(here.mcp_listen, s.mcp_listen);
        std::fs::write(&path, "mcp_listen = \"nowhere\"\n").unwrap();
        assert!(Settings::load_file(&path).is_err());
    }

    #[test]
    fn environment_overrides_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        std::fs::write(&path, "contact = \"file@example.org\"\noverwrite = true\n").unwrap();
        let env = |vars: &[(&str, &str)]| {
            Some(
                Environment::with_prefix(ENV_PREFIX).source(Some(
                    vars.iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                )),
            )
        };
        let s = Settings::load_with(&path, env(&[])).unwrap();
        assert_eq!(s.contact.as_deref(), Some("file@example.org"));
        assert!(s.overwrite);

        let s = Settings::load_with(
            &path,
            env(&[
                ("GALLICA_CONTACT", "env@example.org"),
                ("GALLICA_OUTPUT_DIR", "/tmp/out"),
                ("GALLICA_VARIANT", "width:800"),
                ("GALLICA_MAX_ISSUES", "3"),
                ("GALLICA_QUOTAS__DOCUMENT_TEXTS_PER_MINUTE", "10"),
                ("GALLICA_QUOTAS__PDFS_PER_MINUTE", "unlimited"),
            ]),
        )
        .unwrap();
        assert_eq!(s.contact.as_deref(), Some("env@example.org"));
        assert_eq!(s.output_dir, PathBuf::from("/tmp/out"));
        assert_eq!(s.variant, VariantSpec::Width(800));
        assert_eq!(s.max_issues, Some(3));
        let quotas = s.quotas.unwrap();
        assert_eq!(quotas.document_texts_per_minute, Some(10));
        assert_eq!(quotas.pdfs_per_minute, None);
        assert_eq!(
            quotas.requests_per_minute,
            Some(150),
            "a limit left out keeps the BnF's figure"
        );
        assert_eq!(quotas.iiif_bytes_per_minute, Some(15_000_000));
        assert!(s.overwrite, "the file still applies");

        let err = Settings::load_with(&path, env(&[("GALLICA_VARIANT", "huge")])).unwrap_err();
        assert!(err.to_string().contains("unknown variant"), "{err}");
    }
}
