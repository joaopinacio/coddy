use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

pub const MAX_AUTH_FILE_BYTES: u64 = 64 * 1024;
pub const EXPIRY_MARGIN_SECS: u64 = 600;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CredentialError {
    #[error(
        "the Cursor sign-in file {0} does not exist, run `cursor-agent login` and mount its auth.json there"
    )]
    Missing(PathBuf),
    #[error("the Cursor sign-in file {0} cannot be read")]
    Unreadable(PathBuf),
    #[error("the Cursor sign-in file {0} is not a regular file")]
    NotAFile(PathBuf),
    #[error("the Cursor sign-in file is larger than {MAX_AUTH_FILE_BYTES} bytes")]
    TooLarge,
    #[error("the Cursor sign-in file is not a JSON object")]
    NotJson,
    #[error("the Cursor sign-in file has no usable {0}")]
    MissingField(&'static str),
    #[error(
        "the Cursor sign-in file holds {0}, only the subscription sign-in of `cursor-agent login` is supported"
    )]
    Unsupported(&'static str),
    #[error("the Cursor sign-in tokens carry no readable expiry")]
    NoExpiry,
    #[error(
        "the Cursor sign-in expired, run `cursor-agent login` again and replace the mounted auth.json"
    )]
    Expired,
}

#[derive(Clone)]
pub struct SignIn {
    raw: Vec<u8>,
    secrets: Vec<String>,
    expires_at: u64,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

fn token<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn nonempty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(_) => true,
    }
}

fn base64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0_u32;
    let mut bits = 0_u32;
    for byte in text.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}

pub fn jwt_expiry(token: &str) -> Option<u64> {
    let mut parts = token.split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    let claims: Value = serde_json::from_slice(&base64url(payload)?).ok()?;
    let exp = claims.get("exp")?;
    exp.as_u64().or_else(|| {
        exp.as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.trunc() as u64)
    })
}

impl SignIn {
    pub fn parse(raw: Vec<u8>) -> Result<Self, CredentialError> {
        let value: Value = serde_json::from_slice(&raw).map_err(|_| CredentialError::NotJson)?;
        let object = value.as_object().ok_or(CredentialError::NotJson)?;
        if nonempty(object.get("apiKey")) {
            return Err(CredentialError::Unsupported("an API key"));
        }
        if nonempty(object.get("bedrockCredentials")) {
            return Err(CredentialError::Unsupported("AWS Bedrock credentials"));
        }
        let access =
            token(object, "accessToken").ok_or(CredentialError::MissingField("accessToken"))?;
        let refresh =
            token(object, "refreshToken").ok_or(CredentialError::MissingField("refreshToken"))?;
        let expires_at = [access, refresh]
            .into_iter()
            .filter_map(jwt_expiry)
            .max()
            .ok_or(CredentialError::NoExpiry)?;
        let mut secrets: Vec<String> = [access, refresh]
            .into_iter()
            .chain(token(object, "dpopKey"))
            .map(str::to_owned)
            .collect();
        secrets.sort();
        secrets.dedup();
        Ok(Self {
            raw,
            secrets,
            expires_at,
        })
    }

    pub fn read(path: &Path) -> Result<Self, CredentialError> {
        let file = std::fs::File::open(path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => CredentialError::Missing(path.to_path_buf()),
            _ => CredentialError::Unreadable(path.to_path_buf()),
        })?;
        let metadata = file
            .metadata()
            .map_err(|_| CredentialError::Unreadable(path.to_path_buf()))?;
        if !metadata.is_file() {
            return Err(CredentialError::NotAFile(path.to_path_buf()));
        }
        if metadata.len() > MAX_AUTH_FILE_BYTES {
            return Err(CredentialError::TooLarge);
        }
        let mut raw = Vec::new();
        file.take(MAX_AUTH_FILE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|_| CredentialError::Unreadable(path.to_path_buf()))?;
        if u64::try_from(raw.len()).map_or(true, |length| length > MAX_AUTH_FILE_BYTES) {
            return Err(CredentialError::TooLarge);
        }
        Self::parse(raw)
    }

    pub fn ensure_fresh(&self, now: u64) -> Result<(), CredentialError> {
        if self.expires_at <= now.saturating_add(EXPIRY_MARGIN_SECS) {
            Err(CredentialError::Expired)
        } else {
            Ok(())
        }
    }

    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    pub fn bytes(&self) -> &[u8] {
        &self.raw
    }

    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }
}

#[cfg(test)]
mod tests {
    use super::{CredentialError, EXPIRY_MARGIN_SECS, SignIn, jwt_expiry};

    pub(crate) fn jwt(exp: &str) -> String {
        let engine = |text: &str| {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let bytes = text.as_bytes();
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let mut block = [0_u8; 3];
                block[..chunk.len()].copy_from_slice(chunk);
                let n =
                    (u32::from(block[0]) << 16) | (u32::from(block[1]) << 8) | u32::from(block[2]);
                for index in 0..=chunk.len() {
                    out.push(ALPHABET[((n >> (18 - 6 * index)) & 63) as usize] as char);
                }
            }
            out
        };
        format!(
            "{}.{}.c2lnbmF0dXJl",
            engine(r#"{"alg":"none"}"#),
            engine(&format!(r#"{{"sub":"user","exp":{exp}}}"#))
        )
    }

    fn file(access_exp: &str, refresh_exp: &str) -> Vec<u8> {
        format!(
            r#"{{"accessToken":"{}","refreshToken":"{}"}}"#,
            jwt(access_exp),
            jwt(refresh_exp)
        )
        .into_bytes()
    }

    #[test]
    fn the_expiry_is_read_from_the_jwt_payload() {
        assert_eq!(jwt_expiry(&jwt("1893456000")), Some(1_893_456_000));
        assert_eq!(jwt_expiry(&jwt("1893456000.9")), Some(1_893_456_000));
        assert_eq!(jwt_expiry("not-a-jwt"), None);
        assert_eq!(jwt_expiry("a.b"), None);
        assert_eq!(jwt_expiry("a.!!!.c"), None);
        assert_eq!(jwt_expiry(&jwt("\"soon\"")), None);
    }

    #[test]
    fn the_sign_in_lasts_until_the_later_of_the_two_tokens() {
        let sign_in = SignIn::parse(file("1000", "5000")).unwrap();

        assert_eq!(sign_in.expires_at(), 5000);
        assert!(sign_in.ensure_fresh(5000 - EXPIRY_MARGIN_SECS - 1).is_ok());
        assert_eq!(
            sign_in.ensure_fresh(5000 - EXPIRY_MARGIN_SECS),
            Err(CredentialError::Expired)
        );
        assert_eq!(sign_in.ensure_fresh(5000), Err(CredentialError::Expired));
    }

    #[test]
    fn one_unreadable_token_is_fine_when_the_other_has_an_expiry() {
        let raw = format!(
            r#"{{"accessToken":"opaque-access-token","refreshToken":"{}"}}"#,
            jwt("9000")
        );

        assert_eq!(SignIn::parse(raw.into_bytes()).unwrap().expires_at(), 9000);
    }

    #[test]
    fn malformed_files_are_refused_with_a_specific_error() {
        let cases: [(&str, &[u8], CredentialError); 8] = [
            ("not json", b"nope", CredentialError::NotJson),
            ("array", b"[]", CredentialError::NotJson),
            (
                "no access token",
                br#"{"refreshToken":"x"}"#,
                CredentialError::MissingField("accessToken"),
            ),
            (
                "no refresh token",
                br#"{"accessToken":"x"}"#,
                CredentialError::MissingField("refreshToken"),
            ),
            (
                "blank access token",
                br#"{"accessToken":"  ","refreshToken":"x"}"#,
                CredentialError::MissingField("accessToken"),
            ),
            (
                "numeric token",
                br#"{"accessToken":5,"refreshToken":"x"}"#,
                CredentialError::MissingField("accessToken"),
            ),
            (
                "no expiry anywhere",
                br#"{"accessToken":"a.b.c","refreshToken":"d.e.f"}"#,
                CredentialError::NoExpiry,
            ),
            (
                "opaque tokens",
                br#"{"accessToken":"abc","refreshToken":"def"}"#,
                CredentialError::NoExpiry,
            ),
        ];

        for (name, raw, expected) in cases {
            assert_eq!(SignIn::parse(raw.to_vec()).unwrap_err(), expected, "{name}");
        }
    }

    #[test]
    fn api_keys_and_cloud_credentials_are_refused_because_only_the_subscription_is_supported() {
        for (field, value) in [
            ("apiKey", r#""key_abc""#),
            ("bedrockCredentials", r#"{"accessKey":"a","secretKey":"b"}"#),
        ] {
            let raw = format!(
                r#"{{"accessToken":"{}","refreshToken":"{}","{field}":{value}}}"#,
                jwt("9000"),
                jwt("9000")
            );

            let error = SignIn::parse(raw.into_bytes()).unwrap_err();

            assert!(matches!(error, CredentialError::Unsupported(_)), "{field}");
        }
        let empty = format!(
            r#"{{"accessToken":"{}","refreshToken":"{}","apiKey":"","bedrockCredentials":{{}}}}"#,
            jwt("9000"),
            jwt("9000")
        );
        assert!(SignIn::parse(empty.into_bytes()).is_ok());
    }

    #[test]
    fn the_debug_output_and_the_errors_never_show_a_token() {
        let access = jwt("9000");
        let sign_in = SignIn::parse(file("9000", "9000")).unwrap();

        let debug = format!("{sign_in:?}");

        assert!(!debug.contains(&access), "{debug}");
        for error in [
            CredentialError::Expired,
            CredentialError::NoExpiry,
            CredentialError::NotJson,
        ] {
            assert!(!error.to_string().contains(&access));
        }
    }

    #[test]
    fn the_secrets_list_has_both_tokens_and_the_dpop_key_without_duplicates() {
        let raw = format!(
            r#"{{"accessToken":"{0}","refreshToken":"{0}","dpopKey":"dpop-private-key-material"}}"#,
            jwt("9000")
        );

        let sign_in = SignIn::parse(raw.into_bytes()).unwrap();

        assert_eq!(sign_in.secrets().len(), 2);
        assert!(
            sign_in
                .secrets()
                .iter()
                .any(|s| s == "dpop-private-key-material")
        );
    }
}
