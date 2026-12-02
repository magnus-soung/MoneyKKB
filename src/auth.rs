use crate::supabase::Supabase;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct SignUpRequest {
    email: String,
    password: String,
}

#[derive(Serialize)]
struct SignInRequest {
    email: String,
    password: String,
}

#[derive(Debug, Deserialize)]
pub struct AuthResponse {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_type: Option<String>,
    pub user: Option<AuthUser>,
}

#[derive(Debug, Deserialize)]
pub struct AuthUser {
    pub id: String,
    pub email: Option<String>,
}

impl Supabase {
    pub async fn register(&self, email: &str, password: &str) -> Result<AuthResponse, String> {
        let response = self
            .client
            .post(format!("{}/auth/v1/signup", self.url))
            .header("apikey", &self.key)
            .json(&SignUpRequest {
                email: email.to_string(),
                password: password.to_string(),
            })
            .send()
            .await
            .map_err(|e| e.to_string())?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(body);
        }

        serde_json::from_str(&body).map_err(|e| e.to_string())
    }

    pub async fn login(&self, email: &str, password: &str) -> Result<AuthResponse, String> {
        let response = self
            .client
            .post(format!("{}/auth/v1/token?grant_type=password", self.url))
            .header("apikey", &self.key)
            .json(&SignInRequest {
                email: email.to_string(),
                password: password.to_string(),
            })
            .send()
            .await
            .map_err(|e| e.to_string())?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!("Login failed (HTTP {}): {}", status, body));
        }

        serde_json::from_str(&body).map_err(|e| e.to_string())
    }
}
