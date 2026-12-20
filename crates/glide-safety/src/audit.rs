use glide_core::Action;
use serde::Serialize;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditEntry {
    pub step: u32,
    pub thought: String,
    pub action: Option<Action>,
    pub risk: String,
    pub decision: String,
    pub result: String,
    /// The action as performed, with targets resolved to input coordinates
    /// (when it has targets).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Action>,
    /// Elements the action touched, as the accessibility tree names them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
}

/// Append-only JSON Lines log of every agent step.
pub struct AuditLog {
    path: PathBuf,
    file: File,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl AuditLog {
    pub fn create(dir: &Path) -> io::Result<AuditLog> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("audit-{}-{}.jsonl", now_secs(), std::process::id()));
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        // Thoughts and typed text can hold secrets: keep the log owner-only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&path)?;
        Ok(AuditLog { path, file })
    }

    pub fn record(&mut self, e: &AuditEntry) -> io::Result<()> {
        let mut v = serde_json::to_value(e).map_err(io::Error::other)?;
        v["ts"] = now_secs().into();
        writeln!(self.file, "{v}")?;
        self.file.flush()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn log_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("glide-audit-perm-{}", std::process::id()));
        let log = AuditLog::create(&dir).unwrap();
        let mode = std::fs::metadata(log.path()).unwrap().permissions().mode();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }

    #[test]
    fn writes_one_json_line_per_entry_with_ts() {
        let dir = std::env::temp_dir().join(format!("glide-audit-test-{}", std::process::id()));
        let mut log = AuditLog::create(&dir).unwrap();
        let e = AuditEntry {
            step: 1,
            thought: "t".into(),
            action: Some(Action::Wait { ms: 5 }),
            risk: "safe".into(),
            decision: "allowed".into(),
            result: "ok".into(),
            resolved: None,
            targets: vec![],
        };
        log.record(&e).unwrap();
        log.record(&AuditEntry {
            step: 2,
            action: None,
            ..e.clone()
        })
        .unwrap();
        let text = std::fs::read_to_string(log.path()).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["step"], 1);
        assert_eq!(lines[0]["action"]["type"], "wait");
        assert!(lines[0]["ts"].as_u64().unwrap() > 0);
        assert_eq!(lines[1]["action"], serde_json::Value::Null);
        // Empty grounding fields are left out of the line.
        assert!(lines[0].get("resolved").is_none() && lines[0].get("targets").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
