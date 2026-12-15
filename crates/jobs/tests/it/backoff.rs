use jobs::retry::Backoff;
use time::Duration;

#[test]
fn delay_doubles_per_attempt_and_stops_at_the_cap() {
    let backoff = Backoff {
        base: Duration::seconds(10),
        max: Duration::minutes(5),
    };
    let cases = [
        (1, 10),
        (2, 20),
        (3, 40),
        (4, 80),
        (5, 160),
        (6, 300),
        (50, 300),
    ];

    for (attempt, seconds) in cases {
        assert_eq!(
            backoff.delay(attempt),
            Duration::seconds(seconds),
            "attempt {attempt}"
        );
    }
}
