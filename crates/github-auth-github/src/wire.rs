use serde::Deserialize;

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Reply<T> {
    Failure(Failure),
    Success(T),
}

#[derive(Deserialize)]
pub struct Failure {
    pub error: String,
}

#[derive(Deserialize)]
pub struct DeviceCodeBody {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: i64,
    pub interval: i64,
}

#[derive(Deserialize)]
pub struct TokenBody {
    pub access_token: String,
    pub expires_in: Option<i64>,
    pub refresh_token: Option<String>,
    pub refresh_token_expires_in: Option<i64>,
}

#[derive(Deserialize)]
pub struct UserBody {
    pub login: String,
}
