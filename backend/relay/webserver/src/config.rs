use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: Server,
    pub edms: Edms,
    pub tasks: Tasks,
    pub share: Share,
}

/// File transfers. Relative paths are from the config file's folder.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Share {
    pub work_dir: PathBuf,
    pub turn_file: PathBuf,
    /// The largest zip EDMS may put in the outbox.
    pub max_upload_mb: u64,
    /// The largest share this side sends or accepts.
    pub max_share_mb: u64,
}

impl Default for Share {
    fn default() -> Self {
        Self { work_dir: "work".into(), turn_file: "turn.yaml".into(), max_upload_mb: 2048, max_share_mb: 2048 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    pub host: String,
    pub port: u16,
}

/// The EDMS webserver this Relay runs next to.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Edms {
    pub url: String,
    pub ping_seconds: u64,
}

/// The buffering limits: this many tasks run at once, this many more wait,
/// and anything beyond that is refused until there is room.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tasks {
    pub max_running: usize,
    pub max_queued: usize,
    pub timeout_seconds: u64,
}

impl Default for Server {
    fn default() -> Self {
        Self { host: "0.0.0.0".into(), port: 3001 }
    }
}

impl Default for Edms {
    fn default() -> Self {
        Self { url: "http://localhost:3000".into(), ping_seconds: 30 }
    }
}

impl Default for Tasks {
    fn default() -> Self {
        Self { max_running: 4, max_queued: 16, timeout_seconds: 3600 }
    }
}

/// Reads `RELAY_CONFIG_PATH` (default `config.yaml`). No file means the
/// defaults; a file that can't be understood stops the server, so a typo
/// isn't silently ignored. `RELAY_EDMS_URL` overrides the EDMS address.
pub fn load() -> Result<Config, String> {
    let path = std::env::var("RELAY_CONFIG_PATH").unwrap_or_else(|_| "config.yaml".into());
    let mut config = match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| format!("{path}: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(e) => return Err(format!("{path}: {e}")),
    };
    if let Ok(url) = std::env::var("RELAY_EDMS_URL") {
        config.edms.url = url;
    }
    let base = Path::new(&path).parent().unwrap_or(Path::new(""));
    config.share.work_dir = base.join(&config.share.work_dir);
    config.share.turn_file = base.join(&config.share.turn_file);
    Ok(config)
}

fn parse(text: &str) -> Result<Config, String> {
    let config: Config = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
    if config.tasks.max_running == 0 || config.edms.ping_seconds == 0 {
        return Err("tasks.max_running and edms.ping_seconds must be at least 1".into());
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_config_is_valid() {
        let config = parse(include_str!("../../config.yaml")).unwrap();
        assert_eq!(config.server.port, 3001);
    }

    #[test]
    fn what_is_left_out_has_a_default_and_a_typo_is_refused() {
        let config = parse("server:\n  port: 9000\n").unwrap();
        assert_eq!((config.server.port, config.tasks.max_running), (9000, 4));
        assert!(parse("tasks:\n  max_runing: 2\n").is_err());
        assert!(parse("tasks:\n  max_running: 0\n").is_err());
    }
}
