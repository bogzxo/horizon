// A length prefix preserves pasted newlines and arbitrary UTF-8 task names.
pub fn encode_tasks(items: &[String]) -> String {
    let mut text = String::from("Horizon tasks 1\n");
    for item in items {
        text.push_str(&format!("{}\n{}", item.len(), item));
    }
    text
}
pub fn decode_tasks(text: &str) -> Result<Vec<String>, String> {
    let mut tail = text
        .strip_prefix("Horizon tasks 1\n")
        .ok_or("Unrecognized task file")?;
    let mut items = Vec::new();
    while !tail.is_empty() {
        let (len, body) = tail.split_once('\n').ok_or("Missing task length")?;
        let len = len.parse::<usize>().map_err(|_| "Invalid task length")?;
        let (item, next) = body
            .split_at_checked(len)
            .ok_or("Truncated task or invalid UTF-8 boundary")?;
        items.push(item.to_owned());
        tail = next;
    }
    Ok(items)
}

/// Tests never resolve a user path, even when an unexpected menu command fires.
/// Each scene owns a separate store, so parallel fixtures cannot affect one another.
#[derive(Default)]
pub struct TaskStore {
    #[cfg(test)]
    memory: std::sync::Arc<horizon::desktop::MemoryStorage>,
}

#[cfg(not(test))]
impl TaskStore {
    fn path() -> Result<std::path::PathBuf, String> {
        horizon::desktop::PlatformStorage::state("HelloDesktopApp")
            .map(|root| root.join("tasks.txt"))
            .map_err(|e| e.to_string())
    }

    pub fn load(&self) -> Result<String, String> {
        horizon::desktop::PlatformStorage::read_to_string(&Self::path()?).map_err(|e| e.to_string())
    }

    pub fn save(&self, text: &str) -> Result<(), String> {
        horizon::desktop::PlatformStorage::write_string(&Self::path()?, text)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
impl TaskStore {
    pub fn load(&self) -> Result<String, String> {
        use horizon::desktop::StorageBackend;
        let bytes = self
            .memory
            .read("tasks.txt".as_ref())
            .map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }

    pub fn save(&self, text: &str) -> Result<(), String> {
        use horizon::desktop::StorageBackend;
        use std::io::Write;
        let mut write = self
            .memory
            .begin_write("tasks.txt".as_ref())
            .map_err(|e| e.to_string())?;
        write
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
        write.commit().map_err(|e| e.to_string())
    }
}
