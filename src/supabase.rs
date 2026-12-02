use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::env;

#[derive(Clone)]
pub struct Supabase {
    pub client: Client,
    pub url: String,
    pub key: String,
}

// A group returned by Supabase.
#[derive(Debug, Clone, Deserialize)]
pub struct GroupRecord {
    pub id: String,
    pub name: String,
    pub currency: String,
    pub created_by: String,
}

// Data sent when creating a group.
#[derive(Serialize)]
struct CreateGroupRequest {
    name: String,
    currency: String,
    created_by: String,
}

impl Supabase {
    pub fn new() -> Result<Self, String> {
        let env_path = env::current_dir().map_err(|e| e.to_string())?.join(".env");

        dotenvy::from_path(&env_path).map_err(|e| format!("Could not load .env: {}", e))?;

        let url = env::var("SUPABASE_URL")
            .map_err(|_| "SUPABASE_URL is missing from .env".to_string())?;

        let key = env::var("SUPABASE_PUBLISHABLE_KEY")
            .map_err(|_| "SUPABASE_PUBLISHABLE_KEY is missing from .env".to_string())?;

        Ok(Self {
            client: Client::new(),
            url,
            key,
        })
    }

    pub async fn test_connection(&self) -> Result<(), String> {
        let response = self
            .client
            .get(format!("{}/rest/v1/", self.url))
            .header("apikey", &self.key)
            .send()
            .await
            .map_err(|e| format!("Connection failed: {}", e))?;

        if response.status().is_success() || response.status().as_u16() == 404 {
            Ok(())
        } else {
            Err(format!("Supabase returned: {}", response.status()))
        }
    }

    // LOAD GROUPS
    pub async fn get_groups(&self, access_token: &str) -> Result<Vec<GroupRecord>, String> {
        let response = self
            .client
            .get(format!(
                "{}/rest/v1/groups?select=id,name,currency,created_by&order=created_at.desc",
                self.url
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load groups: {}", e))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!("Loading groups failed (HTTP {}): {}", status, body));
        }

        serde_json::from_str(&body).map_err(|e| format!("Could not read groups: {}", e))
    }

    // CREATE GROUP
    pub async fn create_group(
        &self,
        access_token: &str,
        user_id: &str,
        name: &str,
    ) -> Result<GroupRecord, String> {
        let response = self
            .client
            .post(format!(
                "{}/rest/v1/groups?select=id,name,currency,created_by",
                self.url
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .header("Prefer", "return=representation")
            .json(&CreateGroupRequest {
                name: name.to_string(),
                currency: "PHP".to_string(),
                created_by: user_id.to_string(),
            })
            .send()
            .await
            .map_err(|e| format!("Could not create group: {}", e))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!("Creating group failed (HTTP {}): {}", status, body));
        }

        let mut groups: Vec<GroupRecord> = serde_json::from_str(&body)
            .map_err(|e| format!("Could not read created group: {}", e))?;

        groups
            .pop()
            .ok_or_else(|| "Supabase did not return the created group.".to_string())
    }
}
