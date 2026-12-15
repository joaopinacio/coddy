use std::collections::HashMap;

const SMOKE_PROMPT: &str = "Read changed-files.json in the current directory. Reply with one line: the number of changed files and the path of the first one. Do not modify anything.";

const OUTPUT_RULES: &str = "\n\nTools: you can only read and search files with your read, grep and list tools. Anything else is blocked.\n\nAnswer format: your final message must be exactly one JSON object and nothing else. No code fence, no text before or after it. Do not call a tool after you start the final message. The object must match this JSON Schema:\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct PromptRegistry(HashMap<String, Prompt>);

impl PromptRegistry {
    pub fn bundled() -> Self {
        Self::default()
            .with(
                "smoke",
                Prompt {
                    text: SMOKE_PROMPT.to_owned(),
                },
            )
            .with(
                finder_prompt::PROMPT_ID,
                Prompt {
                    text: format!(
                        "{}{OUTPUT_RULES}{}",
                        finder_prompt::PROMPT,
                        finder_prompt::OUTPUT_SCHEMA
                    ),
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
    use super::PromptRegistry;

    #[test]
    fn the_review_prompt_is_the_shared_finder_prompt_plus_the_json_answer_rules_and_schema() {
        let registry = PromptRegistry::bundled();

        let prompt = registry
            .get(finder_prompt::PROMPT_ID)
            .expect("review prompt");

        assert!(prompt.text.starts_with(finder_prompt::PROMPT));
        assert!(prompt.text.ends_with(finder_prompt::OUTPUT_SCHEMA));
        assert!(prompt.text.contains("exactly one JSON object"));
        assert!(!prompt.text.starts_with('-'));
    }

    #[test]
    fn the_smoke_prompt_reads_the_snapshot_and_unknown_ids_are_missing() {
        let registry = PromptRegistry::bundled();

        assert!(
            registry
                .get("smoke")
                .unwrap()
                .text
                .contains("changed-files.json")
        );
        assert_eq!(registry.get("missing"), None);
    }
}
