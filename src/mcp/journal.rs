//! Crash boundary for a single Android editor. No transport credentials,
//! script contents, mutation payloads or outstanding reply handles on disk.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: u64,
    pub tool: String,
    pub project: Option<String>,
    pub revision: u64,
    pub target: String,
    pub read: Option<Value>,
}

impl Record {
    pub fn new(id: u64, tool: &str, args: &Value, project: Option<String>, revision: u64) -> Self {
        let mut target = args["path"]
            .as_str()
            .or_else(|| args["parent"].as_str())
            .unwrap_or("")
            .to_owned();
        super::clip_text(&mut target, 220);
        let read = if super::policy::recoverable(tool, project.as_deref(), project.as_deref())
            && args.to_string().len() <= 4096
        {
            // Keep only the supported query fields. Clients sometimes add
            // arbitrary metadata to arguments, including private credentials.
            let mut query = serde_json::Map::new();
            for field in [
                "path",
                "depth",
                "class",
                "name",
                "offset",
                "limit",
                "properties",
                "start_line",
                "end_line",
            ] {
                if let Some(value) = args.get(field) {
                    query.insert(field.to_string(), value.clone());
                }
            }
            Some(Value::Object(query))
        } else {
            None
        };
        Self {
            id,
            tool: tool.into(),
            project,
            revision,
            target,
            read,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    paused: bool,
    records: Vec<Record>,
}

#[derive(Default)]
pub struct Journal {
    file: Option<PathBuf>,
    pub recovered: Vec<Record>,
    pub active: Vec<Record>,
    pub error: Option<String>,
}

impl Journal {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(&mut self, file: PathBuf) -> bool {
        self.file = Some(file.clone());
        if !file.exists() {
            return false;
        }
        let saved = std::fs::metadata(&file)
            .ok()
            .filter(|m| m.len() <= 2 << 20)
            .and_then(|_| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<Snapshot>(&bytes).ok());
        match saved {
            Some(s) if s.records.len() <= 128 => {
                self.recovered = s.records;
                s.paused || !self.recovered.is_empty()
            }
            _ => {
                self.error=Some("Unreadable operation journal. Review Auto Saves, then discard the damaged queue.".into());
                true
            }
        }
    }

    pub fn flush(&mut self, paused: bool) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = &self.file {
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            let data = Snapshot {
                paused,
                records: self.recovered.iter().chain(&self.active).cloned().collect(),
            };
            let result = serde_json::to_vec(&data)
                .map_err(|e| e.to_string())
                .and_then(|bytes| crate::autosave::atomic_write_file(file, &bytes));
            if let Err(e) = result {
                self.error = Some(e.clone());
                return Err(e);
            }
        }
        let _ = paused;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_never_serializes_a_write() {
        let item = Record::new(
            4,
            "set_source",
            &serde_json::json!({"path":"Main","source":"sensitive contents"}),
            Some("project".into()),
            2,
        );
        assert!(!serde_json::to_string(&item).unwrap().contains("sensitive"));
        assert!(item.read.is_none());
        let query = Record::new(
            5,
            "get_tree",
            &serde_json::json!({"path":"Workspace","token":"do-not-save"}),
            Some("project".into()),
            2,
        );
        assert_eq!(query.read, Some(serde_json::json!({"path":"Workspace"})));
    }
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn interrupted_operations_require_review() {
        let path = std::env::temp_dir().join(format!("rs-queue-{}.json", std::process::id()));
        let mut live = Journal {
            file: Some(path.clone()),
            ..Default::default()
        };
        live.active.push(Record::new(
            8,
            "get_tree",
            &serde_json::json!({}),
            Some("a".into()),
            12,
        ));
        live.flush(false).unwrap();
        let mut reopened = Journal::default();
        assert!(reopened.load(path.clone()));
        assert!(reopened.active.is_empty());
        assert_eq!(reopened.recovered[0].tool, "get_tree");
        std::fs::write(&path, b"{").unwrap();
        assert!(reopened.load(path.clone()));
        assert!(reopened.flush(false).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
