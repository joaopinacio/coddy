use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

pub const DEFAULT_BASE: &str = "/var/lib/coddy/snapshots";
pub const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(String),
}

impl Decision {
    pub fn verdict(&self) -> Value {
        match self {
            Self::Allow => json!({ "permission": "allow" }),
            Self::Deny(reason) => json!({
                "permission": "deny",
                "user_message": format!("Blocked by the Coddy reviewer policy: {reason}."),
                "agent_message": format!(
                    "This call was blocked: {reason}. Only reading and searching files inside the review snapshot is allowed."
                ),
            }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Policy {
    pub base: PathBuf,
}

pub fn decide(input: &Value, policy: &Policy) -> Decision {
    match check(input, policy) {
        Ok(()) => Decision::Allow,
        Err(reason) => Decision::Deny(reason),
    }
}

fn short(text: &str) -> String {
    text.chars().take(MAX_NAME_CHARS).collect()
}

fn check(input: &Value, policy: &Policy) -> Result<(), String> {
    let object = input
        .as_object()
        .ok_or_else(|| "the hook input is not a JSON object".to_owned())?;
    let event = string_field(object, "hook_event_name")?;
    match event {
        "preToolUse" | "beforeReadFile" => {}
        other => return Err(format!("the {} event is not allowed", short(other))),
    }
    let roots = workspace_roots(object, &policy.base)?;
    let cwd = object.get("cwd").and_then(Value::as_str);
    let scope = Scope { roots, cwd };
    if event == "beforeReadFile" {
        let path = string_field(object, "file_path")?;
        return scope.check_path(path);
    }
    let tool = string_field(object, "tool_name")?;
    let input = object
        .get("tool_input")
        .and_then(Value::as_object)
        .ok_or_else(|| "the tool input is not an object".to_owned())?;
    match tool {
        "Read" => scope.check_path(string_field(input, "file_path")?),
        "List" => scope.check_optional_path(input, &["file_path", "target_directory", "path"]),
        "Grep" => {
            scope.check_optional_path(input, &["file_path", "path"])?;
            scope.check_optional_pattern(input, &["glob"])
        }
        "Glob" => {
            scope.check_optional_path(input, &["target_directory", "file_path", "path"])?;
            scope.check_optional_pattern(input, &["glob_pattern", "pattern", "glob"])
        }
        other => Err(format!("the {} tool is not allowed", short(other))),
    }
}

fn string_field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is missing or not a string"))
}

fn workspace_roots(object: &Map<String, Value>, base: &Path) -> Result<Vec<PathBuf>, String> {
    let listed = object
        .get("workspace_roots")
        .and_then(Value::as_array)
        .filter(|roots| !roots.is_empty())
        .ok_or_else(|| "the workspace is not named".to_owned())?;
    let mut roots = Vec::with_capacity(listed.len());
    for entry in listed {
        let raw = entry
            .as_str()
            .ok_or_else(|| "a workspace root is not a string".to_owned())?;
        let root = std::fs::canonicalize(raw)
            .map_err(|_| "a workspace root cannot be resolved".to_owned())?;
        if root == base || !root.starts_with(base) {
            return Err("the workspace is not a review snapshot".to_owned());
        }
        roots.push(root);
    }
    Ok(roots)
}

struct Scope<'a> {
    roots: Vec<PathBuf>,
    cwd: Option<&'a str>,
}

impl Scope<'_> {
    fn anchor(&self) -> &Path {
        self.cwd
            .map(Path::new)
            .filter(|cwd| cwd.is_absolute())
            .and_then(|cwd| self.real(cwd).ok())
            .and_then(|real| self.roots.iter().find(|root| real.starts_with(root)))
            .unwrap_or(&self.roots[0])
    }

    fn check_optional_path(&self, input: &Map<String, Value>, keys: &[&str]) -> Result<(), String> {
        for key in keys {
            if let Some(value) = input.get(*key) {
                let path = value
                    .as_str()
                    .ok_or_else(|| format!("{key} is not a string"))?;
                return self.check_path(path);
            }
        }
        Ok(())
    }

    fn check_optional_pattern(
        &self,
        input: &Map<String, Value>,
        keys: &[&str],
    ) -> Result<(), String> {
        for key in keys {
            if let Some(value) = input.get(*key) {
                let pattern = value
                    .as_str()
                    .ok_or_else(|| format!("{key} is not a string"))?;
                if pattern.contains("..")
                    || pattern.starts_with('/')
                    || pattern.starts_with('~')
                    || pattern.contains('\0')
                {
                    return Err("a search pattern reaches outside the snapshot".to_owned());
                }
            }
        }
        Ok(())
    }

    fn check_path(&self, raw: &str) -> Result<(), String> {
        if raw.is_empty() || raw.contains('\0') || raw.starts_with('~') {
            return Err("the path is empty or not a plain path".to_owned());
        }
        let path = Path::new(raw);
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.anchor().join(path)
        };
        let real = self.real(&joined)?;
        if self.roots.iter().any(|root| real.starts_with(root)) {
            Ok(())
        } else {
            Err("the path is outside the review snapshot".to_owned())
        }
    }

    fn real(&self, path: &Path) -> Result<PathBuf, String> {
        let mut real = PathBuf::new();
        let mut missing = false;
        for component in path.components() {
            match component {
                Component::RootDir => real.push("/"),
                Component::CurDir => {}
                Component::Prefix(_) => return Err("the path has a prefix".to_owned()),
                Component::ParentDir => {
                    if missing || !real.pop() {
                        return Err("the path climbs out through a missing directory".to_owned());
                    }
                }
                Component::Normal(name) => {
                    let next = real.join(name);
                    if missing {
                        real = next;
                        continue;
                    }
                    match std::fs::symlink_metadata(&next) {
                        Ok(_) => {
                            real = std::fs::canonicalize(&next)
                                .map_err(|_| "the path cannot be resolved".to_owned())?;
                        }
                        Err(error) if error.kind() == ErrorKind::NotFound => {
                            missing = true;
                            real = next;
                        }
                        Err(_) => return Err("the path cannot be read".to_owned()),
                    }
                }
            }
        }
        Ok(real)
    }
}
