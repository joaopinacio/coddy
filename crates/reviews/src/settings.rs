use std::num::NonZeroU32;

use time::Duration;

use crate::domain::AgentProvider;
use crate::validate::Caps;

#[derive(Debug, Clone)]
pub struct ReviewSettings {
    pub prompt_id: String,
    pub provider: AgentProvider,
    pub agent_deadline: Duration,
    pub max_attempts: NonZeroU32,
    pub retry_base: Duration,
    pub retry_max: Duration,
    pub stuck_after: Duration,
    pub batch: u32,
    pub caps: Caps,
}

impl ReviewSettings {
    pub fn new(prompt_id: impl Into<String>) -> Self {
        Self {
            prompt_id: prompt_id.into(),
            provider: AgentProvider::default(),
            agent_deadline: Duration::minutes(10),
            max_attempts: NonZeroU32::new(3).unwrap_or(NonZeroU32::MIN),
            retry_base: Duration::seconds(30),
            retry_max: Duration::minutes(10),
            stuck_after: Duration::minutes(30),
            batch: 100,
            caps: Caps::default(),
        }
    }

    pub fn retry_delay(&self, attempt: u32) -> Duration {
        let doublings = attempt.saturating_sub(1).min(20);
        self.retry_base
            .checked_mul(1_i32 << doublings)
            .map_or(self.retry_max, |delay| delay.min(self.retry_max))
    }

    pub fn job_key(review: crate::domain::ReviewId, attempt: u32) -> String {
        format!("review:{}:attempt:{attempt}", review.0)
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::ReviewSettings;
    use crate::domain::ReviewId;

    #[test]
    fn the_retry_delay_doubles_and_stops_at_the_maximum() {
        let mut settings = ReviewSettings::new("p");
        settings.retry_base = Duration::seconds(10);
        settings.retry_max = Duration::seconds(45);

        let delays: Vec<_> = (1..=5)
            .map(|attempt| settings.retry_delay(attempt).whole_seconds())
            .collect();

        assert_eq!(delays, [10, 20, 40, 45, 45]);
    }

    #[test]
    fn the_task_key_names_the_review_and_the_attempt() {
        assert_eq!(
            ReviewSettings::job_key(ReviewId(7), 2),
            "review:7:attempt:2"
        );
    }
}
