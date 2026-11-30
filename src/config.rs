use std::collections::BTreeMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Webp,
    Jpeg,
}

impl Default for OutputFormat {
    fn default() -> Self {
        Self::Webp
    }
}

impl OutputFormat {
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawListen {
    Port(u16),
    Addr(String),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawMemcache {
    Bytes(u64),
    Text(String),
}

#[derive(Debug, Deserialize)]
struct RawConfig {
    listen: RawListen,
    #[serde(default = "default_memcache")]
    memcache: RawMemcache,
    locations: BTreeMap<String, RawLocationConfig>,
}

fn default_memcache() -> RawMemcache {
    RawMemcache::Text("256m".to_string())
}

fn default_thumbsize() -> u32 {
    300
}

fn default_bigsize() -> u32 {
    1500
}

fn default_thumbpage() -> usize {
    50
}

fn default_jpeg_quality() -> u8 {
    85
}

#[derive(Debug, Deserialize)]
struct RawLocationConfig {
    path: PathBuf,
    #[serde(default = "default_thumbsize")]
    thumbsize: u32,
    #[serde(default = "default_bigsize")]
    bigsize: u32,
    #[serde(default = "default_thumbpage")]
    thumbpage: usize,
    #[serde(default = "default_jpeg_quality")]
    jpeg_quality: u8,
    #[serde(default)]
    format: OutputFormat,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub listen_addr: SocketAddr,
    pub memcache_bytes: usize,
    pub locations: Vec<LocationConfig>,
}

#[derive(Debug, Clone)]
pub struct LocationConfig {
    pub id: u16,
    pub url_prefix: String,
    pub dir_path: PathBuf,
    pub thumbsize: u32,
    pub bigsize: u32,
    pub thumbpage: usize,
    pub jpeg_quality: u8,
    pub format: OutputFormat,
}

pub enum CliAction {
    Run { config_path: PathBuf },
    Help,
    Version,
}

pub fn parse_cli_args<I>(args: I) -> Result<CliAction>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _bin = iter.next();

    let mut config_path: Option<PathBuf> = None;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "-c" | "--config" => {
                let val = iter
                    .next()
                    .context("Missing file path after -c / --config")?;
                config_path = Some(PathBuf::from(val));
            }
            s if s.starts_with("--config=") => {
                let val = s.trim_start_matches("--config=");
                if val.is_empty() {
                    bail!("Empty path in --config=");
                }
                config_path = Some(PathBuf::from(val));
            }
            s if s.starts_with('-') => {
                bail!("Unknown option: {s}. Use --help for usage.");
            }
            positional => {
                if config_path.is_some() {
                    bail!("Unexpected extra positional argument: {positional}");
                }
                config_path = Some(PathBuf::from(positional));
            }
        }
    }

    Ok(CliAction::Run {
        config_path: config_path.unwrap_or_else(|| PathBuf::from("config.json")),
    })
}

pub fn print_usage() {
    println!(
        "\
rust-photo-server {}
Minimalist on-the-fly resizing HTTP photo gallery server

USAGE:
    rust-photo-server [OPTIONS] [CONFIG_JSON]

ARGS:
    [CONFIG_JSON]           Path to JSON config file (default: ./config.json)

OPTIONS:
    -c, --config <FILE>     Path to JSON config file
    -h, --help              Print help information
    -V, --version           Print version information",
        env!("CARGO_PKG_VERSION")
    );
}

impl AppConfig {
    pub fn from_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file: {}", path.display()))?;
        Self::from_json_str(&content)
            .with_context(|| format!("Invalid configuration in {}", path.display()))
    }

    pub fn from_json_str(json: &str) -> Result<Self> {
        let raw: RawConfig = serde_json::from_str(json).context("JSON syntax/schema error")?;

        let listen_addr = match raw.listen {
            RawListen::Port(port) => {
                if port == 0 {
                    bail!("'listen' port must be between 1 and 65535");
                }
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)
            }
            RawListen::Addr(s) => {
                if let Ok(port) = s.trim().parse::<u16>() {
                    if port == 0 {
                        bail!("'listen' port must be between 1 and 65535");
                    }
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)
                } else {
                    s.trim()
                        .parse::<SocketAddr>()
                        .with_context(|| format!("Invalid 'listen' socket address: '{s}'"))?
                }
            }
        };

        let memcache_u64 = match raw.memcache {
            RawMemcache::Bytes(b) => b,
            RawMemcache::Text(ref s) => parse_byte_size(s)
                .with_context(|| format!("Invalid 'memcache' size specification: '{s}'"))?,
        };
        let memcache_bytes = usize::try_from(memcache_u64)
            .context("'memcache' size exceeds platform address space")?;

        if raw.locations.is_empty() {
            bail!("'locations' in config must contain at least one gallery section");
        }
        if raw.locations.len() > usize::from(u16::MAX) {
            bail!("Too many locations configured");
        }

        let mut normalized_seen = std::collections::HashSet::new();
        let mut locations = Vec::with_capacity(raw.locations.len());

        for (idx, (raw_prefix, loc)) in raw.locations.into_iter().enumerate() {
            let url_prefix = normalize_url_prefix(&raw_prefix)?;
            if !normalized_seen.insert(url_prefix.clone()) {
                bail!("Duplicate normalized location URL prefix: '{url_prefix}'");
            }

            if loc.thumbsize < 16 || loc.thumbsize > 8192 {
                bail!(
                    "Location '{url_prefix}': 'thumbsize' must be in range 16..=8192 (got {})",
                    loc.thumbsize
                );
            }
            if loc.bigsize < 16 || loc.bigsize > 16384 {
                bail!(
                    "Location '{url_prefix}': 'bigsize' must be in range 16..=16384 (got {})",
                    loc.bigsize
                );
            }
            if loc.thumbpage == 0 || loc.thumbpage > 10_000 {
                bail!(
                    "Location '{url_prefix}': 'thumbpage' must be in range 1..=10000 (got {})",
                    loc.thumbpage
                );
            }
            if loc.jpeg_quality == 0 || loc.jpeg_quality > 100 {
                bail!(
                    "Location '{url_prefix}': 'jpeg_quality' must be in range 1..=100 (got {})",
                    loc.jpeg_quality
                );
            }

            locations.push(LocationConfig {
                id: idx as u16,
                url_prefix,
                dir_path: loc.path,
                thumbsize: loc.thumbsize,
                bigsize: loc.bigsize,
                thumbpage: loc.thumbpage,
                jpeg_quality: loc.jpeg_quality,
                format: loc.format,
            });
        }

        Ok(Self {
            listen_addr,
            memcache_bytes,
            locations,
        })
    }
}

pub fn normalize_url_prefix(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Location URL prefix cannot be empty");
    }
    if trimmed.contains('?') || trimmed.contains('#') || trimmed.contains('\\') {
        bail!("Location URL prefix '{trimmed}' must not contain '?', '#', or '\\'");
    }

    let with_leading = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    };

    let collapsed = if with_leading == "/" {
        "/".to_string()
    } else {
        with_leading.trim_end_matches('/').to_string()
    };

    if collapsed.contains("//") {
        bail!("Location URL prefix '{raw}' must not contain '//'");
    }

    Ok(collapsed)
}

/// Parses human-readable byte sizes such as `"800m"`, `"900mb"`, `"1.5g"`, `"512k"`, `"0"`.
pub fn parse_byte_size(input: &str) -> Result<u64> {
    let s = input.trim().to_ascii_lowercase();
    if s.is_empty() {
        bail!("empty size string");
    }

    let split_pos = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());

    let (num_part, unit_part) = s.split_at(split_pos);
    if num_part.is_empty() {
        bail!("missing numeric part in '{input}'");
    }

    let multiplier: u64 = match unit_part.trim() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        "t" | "tb" | "tib" => 1024_u64 * 1024 * 1024 * 1024,
        other => bail!("unsupported size unit '{other}'"),
    };

    if num_part.contains('.') {
        let val: f64 = num_part
            .parse()
            .with_context(|| format!("invalid number '{num_part}'"))?;
        if !val.is_finite() || val < 0.0 {
            bail!("size cannot be negative or non-finite");
        }
        let bytes = val * (multiplier as f64);
        if bytes > (u64::MAX as f64) {
            bail!("size overflow");
        }
        Ok(bytes.round() as u64)
    } else {
        let val: u64 = num_part
            .parse()
            .with_context(|| format!("invalid integer '{num_part}'"))?;
        val.checked_mul(multiplier).context("size overflow")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_byte_size() {
        assert_eq!(parse_byte_size("0").unwrap(), 0);
        assert_eq!(parse_byte_size("800m").unwrap(), 800 * 1024 * 1024);
        assert_eq!(parse_byte_size("900M").unwrap(), 900 * 1024 * 1024);
        assert_eq!(parse_byte_size("800mb").unwrap(), 800 * 1024 * 1024);
        assert_eq!(parse_byte_size("512k").unwrap(), 512 * 1024);
        assert_eq!(parse_byte_size("1.5g").unwrap(), (1.5 * 1073741824.0) as u64);
        assert!(parse_byte_size("abc").is_err());
        assert!(parse_byte_size("100xyz").is_err());
    }

    #[test]
    fn test_config_json_parsing() {
        let json = r#"{
            "listen": 8080,
            "memcache": "800m",
            "locations": {
                "/section1": {
                    "path": "/tmp/section1path/",
                    "thumbsize": 300,
                    "bigsize": 1500,
                    "thumbpage": 50,
                    "jpeg_quality": 85
                }
            }
        }"#;
        let cfg = AppConfig::from_json_str(json).unwrap();
        assert_eq!(cfg.listen_addr.port(), 8080);
        assert_eq!(cfg.listen_addr.ip().to_string(), "0.0.0.0");
        assert_eq!(cfg.memcache_bytes, 800 * 1024 * 1024);
        assert_eq!(cfg.locations.len(), 1);
        assert_eq!(cfg.locations[0].url_prefix, "/section1");
        assert_eq!(cfg.locations[0].thumbsize, 300);
        assert_eq!(cfg.locations[0].bigsize, 1500);
        assert_eq!(cfg.locations[0].thumbpage, 50);
        assert_eq!(cfg.locations[0].jpeg_quality, 85);
        assert_eq!(cfg.locations[0].format, OutputFormat::Webp);
    }
}
