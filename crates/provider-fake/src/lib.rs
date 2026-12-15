use provider::process::{ProcessSpec, run};
use provider::{Invocation, Limits, Output, Provider, ProviderError};

const SHELL: &str = "/bin/sh";
const OK_SCRIPT: &str = "printf 'fake-review prompt=%s snapshot=%s entries=%s\\n' \"$1\" \"$(basename \"$2\")\" \"$(ls -A \"$2\" | wc -l | tr -d ' ')\"";
const SLOW_SCRIPT: &str = "sleep 3600 & wait";
const CRASH_SCRIPT: &str = "echo 'fake provider crashed on purpose' >&2; exit 70";
pub const PROMPT_PREFIX: &str = "fake-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behavior {
    Ok,
    Slow,
    Crash,
}

impl Behavior {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ok" => Some(Self::Ok),
            "slow" => Some(Self::Slow),
            "crash" => Some(Self::Crash),
            _ => None,
        }
    }

    fn script(self) -> &'static str {
        match self {
            Self::Ok => OK_SCRIPT,
            Self::Slow => SLOW_SCRIPT,
            Self::Crash => CRASH_SCRIPT,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FakeProvider {
    default: Behavior,
}

impl FakeProvider {
    pub fn new(default: Behavior) -> Self {
        Self { default }
    }

    fn behavior_for(&self, prompt_id: &str) -> Behavior {
        prompt_id
            .strip_prefix(PROMPT_PREFIX)
            .and_then(Behavior::parse)
            .unwrap_or(self.default)
    }
}

impl Provider for FakeProvider {
    async fn run(&self, invocation: &Invocation, limits: &Limits) -> Result<Output, ProviderError> {
        let behavior = self.behavior_for(&invocation.prompt_id);
        let spec = ProcessSpec::new(SHELL)
            .arg("-c")
            .arg(behavior.script())
            .arg("fake")
            .arg(&invocation.prompt_id)
            .arg(&invocation.snapshot);
        run(spec, limits).await
    }
}
