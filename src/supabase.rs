use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;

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

// One row of group_members, as stored in Supabase.
#[derive(Deserialize)]
struct MembershipRow {
    user_id: String,
    role: String,
}

// One row of profiles.
#[derive(Deserialize)]
struct ProfileRow {
    id: String,
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct GroupIdRow {
    group_id: String,
}

// A group member ready to show in the app.
#[derive(Debug, Clone)]
pub struct MemberRecord {
    pub user_id: String,
    pub role: String,
    pub display_name: String,
}

// One expense of a group, as stored in Supabase. Amounts are whole centavos.
#[derive(Debug, Clone, Deserialize)]
pub struct ExpenseRecord {
    pub id: String,
    pub description: String,
    pub amount_cents: i64,
    pub currency: String,
    pub paid_by: String,
    pub created_at: String,
    pub original_amount_cents: Option<i64>,
    pub original_currency: Option<String>,
    pub fx_rate: Option<f64>,
}

// One person's share of an expense. Amounts are whole centavos.
#[derive(Debug, Clone, Deserialize)]
pub struct SplitRecord {
    pub expense_id: String,
    pub user_id: String,
    pub amount_cents: i64,
}

// A payment from one member to another. Amounts are whole centavos.
#[derive(Debug, Clone, Deserialize)]
pub struct SettlementRecord {
    pub id: String,
    pub from_user: String,
    pub to_user: String,
    pub amount_cents: i64,
    pub currency: String,
    pub created_at: String,
}

impl Supabase {
    pub fn new() -> Result<Self, String> {
        let mut loaded = false;
        let mut searched: Vec<String> = Vec::new();

        for env_path in env_file_candidates() {
            searched.push(env_path.display().to_string());

            if env_path.is_file() {
                dotenvy::from_path(&env_path)
                    .map_err(|e| format!("Could not load {}: {}", env_path.display(), e))?;
                loaded = true;
                break;
            }
        }

        if !loaded {
            return Err(format!(
                "Could not find .env (looked in: {})",
                searched.join(", ")
            ));
        }

        let url = env::var("SUPABASE_URL")
            .map_err(|_| "SUPABASE_URL is missing from .env".to_string())?;

        let key = env::var("SUPABASE_PUBLISHABLE_KEY")
            .map_err(|_| "SUPABASE_PUBLISHABLE_KEY is missing from .env".to_string())?;

        Ok(Self {
            client: Client::builder()
                .pool_max_idle_per_host(0)
                .build()
                .map_err(|e| e.to_string())?,
            url,
            key,
        })
    }

    pub async fn test_connection(&self) -> Result<(), String> {
        let response = self
            .client
            .get(format!("{}/auth/v1/health", self.url))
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

    // LOAD GROUP MEMBERS
    pub async fn get_group_members(
        &self,
        access_token: &str,
        group_id: &str,
    ) -> Result<Vec<MemberRecord>, String> {
        // Step 1: who is in this group?
        let response = self
            .client
            .get(format!(
                "{}/rest/v1/group_members?select=user_id,role&group_id=eq.{}&order=joined_at.asc",
                self.url, group_id
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load members: {}", e))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!(
                "Loading members failed (HTTP {}): {}",
                status, body
            ));
        }

        let memberships: Vec<MembershipRow> =
            serde_json::from_str(&body).map_err(|e| format!("Could not read members: {}", e))?;

        if memberships.is_empty() {
            return Ok(Vec::new());
        }

        // Step 2: look up the display names of those users.
        let ids = memberships
            .iter()
            .map(|member| member.user_id.as_str())
            .collect::<Vec<_>>()
            .join(",");

        let response = self
            .client
            .get(format!(
                "{}/rest/v1/profiles?select=id,display_name&id=in.({})",
                self.url, ids
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load profiles: {}", e))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!(
                "Loading profiles failed (HTTP {}): {}",
                status, body
            ));
        }

        let profiles: Vec<ProfileRow> =
            serde_json::from_str(&body).map_err(|e| format!("Could not read profiles: {}", e))?;

        // Combine the two lists, keeping the membership order (owner first).
        let members = memberships
            .into_iter()
            .map(|member| {
                let display_name = profiles
                    .iter()
                    .find(|profile| profile.id == member.user_id)
                    .and_then(|profile| profile.display_name.clone())
                    .unwrap_or_else(|| "Unknown member".to_string());

                MemberRecord {
                    user_id: member.user_id,
                    role: member.role,
                    display_name,
                }
            })
            .collect();

        Ok(members)
    }

    // COUNT THE MEMBERS OF EVERY GROUP THE USER BELONGS TO
    pub async fn get_member_counts(
        &self,
        access_token: &str,
    ) -> Result<HashMap<String, usize>, String> {
        let response = self
            .client
            .get(format!(
                "{}/rest/v1/group_members?select=group_id",
                self.url
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load member counts: {}", e))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!(
                "Loading member counts failed (HTTP {}): {}",
                status, body
            ));
        }

        let rows: Vec<GroupIdRow> = serde_json::from_str(&body)
            .map_err(|e| format!("Could not read member counts: {}", e))?;

        let mut counts = HashMap::new();
        for row in rows {
            *counts.entry(row.group_id).or_insert(0) += 1;
        }

        Ok(counts)
    }

    // CREATE AN INVITE CODE (group admins/owners only)
    pub async fn create_group_invite(
        &self,
        access_token: &str,
        group_id: &str,
    ) -> Result<String, String> {
        let body = format!(r#"{{"p_group_id":"{}","p_days":7}}"#, group_id);

        let response = self
            .client
            .post(format!("{}/rest/v1/rpc/create_group_invite", self.url))
            .header("apikey", &self.key)
            .header("Content-Type", "application/json")
            .bearer_auth(access_token)
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Could not create invite: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        serde_json::from_str::<String>(&text)
            .map_err(|e| format!("Could not read invite code: {}", e))
    }

    // JOIN A GROUP WITH AN INVITE CODE
    pub async fn join_group_with_code(
        &self,
        access_token: &str,
        code: &str,
    ) -> Result<String, String> {
        let body = serde_json::json!({ "p_code": code }).to_string();

        let response = self
            .client
            .post(format!("{}/rest/v1/rpc/join_group_with_code", self.url))
            .header("apikey", &self.key)
            .header("Content-Type", "application/json")
            .bearer_auth(access_token)
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Could not join group: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        // The function returns the id of the group that was joined.
        serde_json::from_str::<String>(&text)
            .map_err(|e| format!("Could not read joined group: {}", e))
    }

    // REMOVE A MEMBER FROM A GROUP (group admins/owners only, regular members only)
    pub async fn remove_group_member(
        &self,
        access_token: &str,
        group_id: &str,
        user_id: &str,
    ) -> Result<(), String> {
        let response = self
            .client
            .delete(format!(
                "{}/rest/v1/group_members?group_id=eq.{}&user_id=eq.{}",
                self.url, group_id, user_id
            ))
            .header("apikey", &self.key)
            // Ask Supabase to return the rows it deleted so we can tell if anything happened.
            .header("Prefer", "return=representation")
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not remove member: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        let deleted: Vec<serde_json::Value> = serde_json::from_str(&text)
            .map_err(|e| format!("Could not read the removal result: {}", e))?;

        if deleted.is_empty() {
            return Err("Only group admins can remove regular members.".to_string());
        }

        Ok(())
    }

    // ADD AN EXPENSE (split equally between the given people)
    pub async fn add_expense(
        &self,
        access_token: &str,
        group_id: &str,
        description: &str,
        amount_cents: i64,
        paid_by: &str,
        split_users: &[String],
    ) -> Result<String, String> {
        let body = serde_json::json!({
            "p_group_id": group_id,
            "p_description": description,
            "p_amount_cents": amount_cents,
            "p_paid_by": paid_by,
            "p_split_users": split_users,
        })
        .to_string();

        let response = self
            .client
            .post(format!("{}/rest/v1/rpc/add_expense", self.url))
            .header("apikey", &self.key)
            .header("Content-Type", "application/json")
            .bearer_auth(access_token)
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Could not add expense: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        // The function returns the id of the new expense.
        serde_json::from_str::<String>(&text)
            .map_err(|e| format!("Could not read the new expense: {}", e))
    }

    // LOAD A GROUP'S EXPENSES (newest first)
    pub async fn get_expenses(
        &self,
        access_token: &str,
        group_id: &str,
    ) -> Result<Vec<ExpenseRecord>, String> {
        let response = self
            .client
            .get(format!(
                "{}/rest/v1/expenses?select=id,description,amount_cents,currency,paid_by,created_at,original_amount_cents,original_currency,fx_rate&group_id=eq.{}&order=created_at.desc",
                self.url, group_id
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load expenses: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        serde_json::from_str(&text).map_err(|e| format!("Could not read expenses: {}", e))
    }

    // LOAD EVERY PERSON'S SHARE OF EVERY EXPENSE IN A GROUP
    pub async fn get_group_splits(
        &self,
        access_token: &str,
        group_id: &str,
    ) -> Result<Vec<SplitRecord>, String> {
        let response = self
            .client
            .get(format!(
                "{}/rest/v1/expense_splits?select=expense_id,user_id,amount_cents&group_id=eq.{}",
                self.url, group_id
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load splits: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        serde_json::from_str(&text).map_err(|e| format!("Could not read splits: {}", e))
    }

    // Calls a database function (RPC) and returns the response text.
    async fn call_rpc(
        &self,
        access_token: &str,
        function: &str,
        body: serde_json::Value,
    ) -> Result<String, String> {
        let response = self
            .client
            .post(format!("{}/rest/v1/rpc/{}", self.url, function))
            .header("apikey", &self.key)
            .header("Content-Type", "application/json")
            .bearer_auth(access_token)
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| format!("Request failed: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        Ok(text)
    }

    // RECORD A PAYMENT BETWEEN TWO MEMBERS, in one currency
    pub async fn add_settlement(
        &self,
        access_token: &str,
        group_id: &str,
        from_user: &str,
        to_user: &str,
        amount_cents: i64,
        currency: &str,
    ) -> Result<(), String> {
        self.call_rpc(
            access_token,
            "add_settlement",
            serde_json::json!({
                "p_group_id": group_id,
                "p_from": from_user,
                "p_to": to_user,
                "p_amount_cents": amount_cents,
                "p_currency": currency,
            }),
        )
        .await?;

        Ok(())
    }

    // LOAD EVERY PAYMENT OF A GROUP
    pub async fn get_settlements(
        &self,
        access_token: &str,
        group_id: &str,
    ) -> Result<Vec<SettlementRecord>, String> {
        let response = self
            .client
            .get(format!(
                "{}/rest/v1/settlements?select=id,from_user,to_user,amount_cents,currency,created_at&group_id=eq.{}",
                self.url, group_id
            ))
            .header("apikey", &self.key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("Could not load payments: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(error_message(&text));
        }

        serde_json::from_str(&text).map_err(|e| format!("Could not read payments: {}", e))
    }

    // DELETE AN EXPENSE (the person who added it, or a group admin)
    pub async fn delete_expense(&self, access_token: &str, expense_id: &str) -> Result<(), String> {
        self.call_rpc(
            access_token,
            "delete_expense",
            serde_json::json!({ "p_expense_id": expense_id }),
        )
        .await?;

        Ok(())
    }

    // REVOKE EVERY ACTIVE INVITE CODE OF A GROUP (admins only)
    pub async fn revoke_group_invites(
        &self,
        access_token: &str,
        group_id: &str,
    ) -> Result<i64, String> {
        let text = self
            .call_rpc(
                access_token,
                "revoke_group_invites",
                serde_json::json!({ "p_group_id": group_id }),
            )
            .await?;

        text.trim()
            .parse::<i64>()
            .map_err(|e| format!("Could not read the result: {}", e))
    }

    // LEAVE A GROUP
    pub async fn leave_group(&self, access_token: &str, group_id: &str) -> Result<(), String> {
        self.call_rpc(
            access_token,
            "leave_group",
            serde_json::json!({ "p_group_id": group_id }),
        )
        .await?;

        Ok(())
    }

    // CREATE OR EDIT AN EXPENSE (in one currency, optionally remembering a conversion)
    pub async fn save_expense(
        &self,
        access_token: &str,
        input: &ExpenseInput,
    ) -> Result<String, String> {
        let text = self
            .call_rpc(
                access_token,
                "save_expense",
                serde_json::json!({
                    "p_expense_id": input.expense_id,
                    "p_group_id": input.group_id,
                    "p_description": input.description,
                    "p_amount_cents": input.amount_cents,
                    "p_currency": input.currency,
                    "p_paid_by": input.paid_by,
                    "p_split_users": input.split_users,
                    "p_split_amounts": input.split_amounts,
                    "p_original_amount_cents": input.fx.as_ref().map(|fx| fx.original_amount_cents),
                    "p_original_currency": input.fx.as_ref().map(|fx| fx.original_currency.clone()),
                    "p_fx_rate": input.fx.as_ref().map(|fx| fx.rate),
                }),
            )
            .await?;

        serde_json::from_str::<String>(&text)
            .map_err(|e| format!("Could not read the saved expense: {}", e))
    }

    // LOAD THE CURRENCIES THE EXCHANGE-RATE SERVICE KNOWS (metals and crypto are left out)
    pub async fn fetch_currencies(&self) -> Result<Vec<CurrencyInfo>, String> {
        let response = self
            .client
            .get("https://api.frankfurter.dev/v2/currencies")
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Could not reach the exchange-rate service: {}", e))?;

        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;

        if !status.is_success() {
            return Err(format!(
                "The exchange-rate service answered HTTP {}",
                status.as_u16()
            ));
        }

        let rows: Vec<CurrencyRow> = serde_json::from_str(&text)
            .map_err(|e| format!("Could not read the currency list: {}", e))?;

        let mut list: Vec<CurrencyInfo> = rows
            .into_iter()
            .filter(|row| {
                row.kind == "currency"
                    && row.iso_code.len() == 3
                    && row.iso_code.bytes().all(|byte| byte.is_ascii_uppercase())
            })
            .map(|row| CurrencyInfo {
                code: row.iso_code,
                name: row.name,
            })
            .collect();

        list.sort_by(|a, b| a.code.cmp(&b.code));
        list.dedup_by(|a, b| a.code == b.code);

        Ok(list)
    }

    // GET THE CURRENT EXCHANGE RATE: how much 1 `from` is worth in `to`.
    // This calls the free Frankfurter service. Only the currency codes are sent there;
    // the Supabase key and your login token are never sent to it.
    pub async fn fetch_rate(&self, from: &str, to: &str) -> Result<f64, String> {
        let urls = [
            format!(
                "https://api.frankfurter.dev/v2/rate/{}/{}",
                from.to_lowercase(),
                to.to_lowercase()
            ),
            format!(
                "https://api.frankfurter.dev/v1/latest?base={}&symbols={}",
                from.to_uppercase(),
                to.to_uppercase()
            ),
        ];

        let mut last_error = String::from("no answer");

        for url in urls {
            let response = match self
                .client
                .get(&url)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
            {
                Ok(response) => response,
                Err(e) => {
                    last_error = format!("could not reach the service ({})", e);
                    continue;
                }
            };

            let status = response.status();

            let text = match response.text().await {
                Ok(text) => text,
                Err(e) => {
                    last_error = e.to_string();
                    continue;
                }
            };

            if !status.is_success() {
                last_error = format!("the service answered HTTP {}", status.as_u16());
                continue;
            }

            let value: serde_json::Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(e) => {
                    last_error = format!("unreadable answer ({})", e);
                    continue;
                }
            };

            // Either {"rate": 58.2} or {"rates": {"PHP": 58.2}}.
            let rate = value
                .get("rate")
                .and_then(|rate| rate.as_f64())
                .or_else(|| {
                    value
                        .get("rates")
                        .and_then(|rates| rates.get(to.to_uppercase()))
                        .and_then(|rate| rate.as_f64())
                });

            match rate {
                Some(rate) if rate.is_finite() && rate > 0.0 => return Ok(rate),
                _ => last_error = "the answer had no usable rate".to_string(),
            }
        }

        Err(format!("Exchange rate unavailable: {}", last_error))
    }

    // DELETE A PAYMENT
    pub async fn delete_settlement(
        &self,
        access_token: &str,
        settlement_id: &str,
    ) -> Result<(), String> {
        self.call_rpc(
            access_token,
            "delete_settlement",
            serde_json::json!({ "p_settlement_id": settlement_id }),
        )
        .await?;

        Ok(())
    }

    // GET A NEW ACCESS TOKEN FROM A SAVED REFRESH TOKEN
    // Errors that start with "HTTP 400/401/403" mean the server rejected the session.
    pub async fn refresh_session(
        &self,
        refresh_token: &str,
    ) -> Result<crate::auth::AuthResponse, String> {
        let response = self
            .client
            .post(format!(
                "{}/auth/v1/token?grant_type=refresh_token",
                self.url
            ))
            .header("apikey", &self.key)
            .json(&serde_json::json!({ "refresh_token": refresh_token }))
            .send()
            .await
            .map_err(|e| format!("Network error: {}", e))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| format!("Network error: {}", e))?;

        if !status.is_success() {
            return Err(format!(
                "HTTP {}: {}",
                status.as_u16(),
                error_message(&body)
            ));
        }

        serde_json::from_str(&body).map_err(|e| format!("Could not read the session: {}", e))
    }
}

// The folder for per-user settings: $XDG_CONFIG_HOME, or ~/.config.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }

    env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
}

// The places the .env file is looked for, in order.
fn env_file_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    if let Ok(dir) = env::current_dir() {
        paths.push(dir.join(".env"));
    }

    if let Some(dir) = config_dir() {
        paths.push(dir.join("moneykkb").join(".env"));
    }

    paths
}

// Exchange-rate details stored with a converted expense.
#[derive(Debug, Clone)]
pub struct FxInfo {
    pub original_amount_cents: i64,
    pub original_currency: String,
    pub rate: f64,
}

// Everything needed to create or edit an expense. Amounts are whole centavos.
#[derive(Debug, Clone)]
pub struct ExpenseInput {
    pub expense_id: Option<String>,
    pub group_id: String,
    pub description: String,
    pub amount_cents: i64,
    pub currency: String,
    pub paid_by: String,
    pub split_users: Vec<String>,
    pub split_amounts: Option<Vec<i64>>,
    pub fx: Option<FxInfo>,
}

// A currency offered in the currency picker.
#[derive(Debug, Clone)]
pub struct CurrencyInfo {
    pub code: String,
    pub name: String,
}

// One row of the exchange-rate service's currency list.
#[derive(Deserialize)]
struct CurrencyRow {
    iso_code: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

// Pulls the human-readable "message" out of a Supabase error body, if there is one.
fn error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("message")?.as_str().map(str::to_string))
        .unwrap_or_else(|| body.to_string())
}
