
use reqwest::Client;
use std::env;

#[derive(Clone)]
pub struct Supabase {
    pub client: Client,
    pub url: String,
    pub key: String,
}

impl Supabase {
    pub fn new() -> Result<Self, String> {
        dotenvy::dotenv().ok();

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
    let response = self.client
        .get(format!("{}/rest/v1/", self.url))
        .header("apikey", &self.key)
        .send()
        .await
        .map_err(|e| format!("Connection failed: {}", e))?;

    if response.status().is_success()
        || response.status().as_u16() == 404
    {
        Ok(())
    } else {
        Err(format!("Supabase returned: {}", response.status()))
    }
}

}
