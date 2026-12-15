use std::collections::HashMap;

const SMOKE_PROMPT: &str = "Read changed-files.json in the current directory. Reply with one line: the number of changed files and the path of the first one. Do not modify anything.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub json_schema: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PromptRegistry(HashMap<String, Prompt>);

impl PromptRegistry {
    pub fn bundled() -> Self {
        Self::default().with(
            "smoke",
            Prompt {
                text: SMOKE_PROMPT.to_owned(),
                json_schema: None,
            },
        )
    }

    #[must_use]
    pub fn with(mut self, id: &str, prompt: Prompt) -> Self {
        self.0.insert(id.to_owned(), prompt);
        self
    }

    pub fn get(&self, id: &str) -> Option<&Prompt> {
        self.0.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::{Prompt, PromptRegistry};

    #[test]
    fn the_bundled_registry_has_a_smoke_prompt_that_reads_the_snapshot() {
        let registry = PromptRegistry::bundled();

        let prompt = registry.get("smoke").expect("smoke prompt");

        assert!(prompt.text.contains("changed-files.json"));
        assert_eq!(prompt.json_schema, None);
        assert_eq!(registry.get("missing"), None);
    }

    #[test]
    fn a_registered_prompt_replaces_an_earlier_one_with_the_same_id() {
        let registry = PromptRegistry::bundled()
            .with(
                "smoke",
                Prompt {
                    text: "a".to_owned(),
                    json_schema: None,
                },
            )
            .with(
                "smoke",
                Prompt {
                    text: "b".to_owned(),
                    json_schema: None,
                },
            );

        assert_eq!(registry.get("smoke").unwrap().text, "b");
    }
}
