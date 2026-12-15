use github_api::domain::{Etag, RateLimit, Resource};
use reqwest::header::{ETAG, HeaderMap, LINK, RETRY_AFTER};
use time::{Duration, OffsetDateTime};

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

pub fn rate_limit(headers: &HeaderMap) -> RateLimit {
    RateLimit {
        remaining: text(headers, "x-ratelimit-remaining")
            .and_then(|value| value.trim().parse().ok()),
        reset_at: text(headers, "x-ratelimit-reset")
            .and_then(|value| value.trim().parse().ok())
            .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok()),
    }
}

pub fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    text(headers, RETRY_AFTER.as_str())
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(Duration::seconds)
}

pub fn etag(headers: &HeaderMap) -> Option<Etag> {
    text(headers, ETAG.as_str()).map(|value| Etag::new(value.to_owned()))
}

pub fn next_link(headers: &HeaderMap) -> Option<Resource> {
    headers
        .get_all(LINK)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .find_map(|entry| {
            let (target, params) = entry.trim().strip_prefix('<')?.split_once('>')?;
            params
                .split(';')
                .any(|param| param.trim().replace(' ', "") == "rel=\"next\"")
                .then(|| Resource::path(target))
        })
}

pub fn poll_interval(headers: &HeaderMap) -> Option<Duration> {
    text(headers, "x-poll-interval")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|seconds| *seconds >= 0)
        .map(Duration::seconds)
}
