//! Native browser sign-in. The renderer sees the account label only. Neither
//! the PKCE verifier nor the resulting bearer key crosses the webview bridge.
use std::{sync::Mutex, time::Duration};

use odex_config::{ROGUE_API, ROGUE_PROVIDER_ID as ID};
use odex_mcp_client::oauth::{generate_pkce, wait_for_callback};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::{
    hub::{CallError, CallResult},
    secrets, shell, Desktop,
};

const PROFILE: &str = "rogue:profile";
const CLIENT: &str = "odex-desktop";
const TIMEOUT: Duration = Duration::from_secs(600);
// Only one window may change this account. Cancellation belongs to the window
// that opened the browser and stops being available once exchange begins.
static OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static WAITING: Mutex<Option<(String, CancellationToken)>> = Mutex::new(None);

fn secret_id() -> String {
    format!("provider:{ID}:api_key")
}

fn origin() -> &'static str {
    ROGUE_API.strip_suffix("/v1").unwrap()
}

fn authorize_url(redirect: &str, state: &str, challenge: &str) -> Url {
    let mut url = Url::parse(&format!("{}/odex/connect", origin())).unwrap();
    url.query_pairs_mut()
        .append_pair("client_id", CLIENT)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", challenge)
        .append_pair("state", state);
    url
}

#[derive(Deserialize)]
struct Grant {
    email: String,
    key_name: String,
    access_token: String,
}

async fn exchange(http: &Client, host: &str, redirect: &str, code: &str, verifier: &str) -> Result<Grant, CallError> {
    let response = http
        .post(format!("{host}/api/odex/token"))
        .form(&[
            ("client_id", CLIENT),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect),
            ("code", code),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .map_err(|_| CallError::new("Could not reach RogueIntelligence. Check your connection and try again."))?;
    if !response.status().is_success() {
        let message = match response.status() {
            StatusCode::TOO_MANY_REQUESTS => "Too many sign-in attempts. Try again in a few minutes.",
            StatusCode::UNAUTHORIZED => "Your RogueIntelligence session changed. Sign in again.",
            StatusCode::NOT_FOUND => "This RogueIntelligence gateway needs the Odex connection update.",
            _ => "RogueIntelligence could not issue a key. Check your API key limit and start sign-in again.",
        };
        return Err(CallError::new(message));
    }
    let invalid = || CallError::new("RogueIntelligence returned an invalid sign-in response.");
    let grant: Grant = response.json().await.map_err(|_| invalid())?;
    if !grant
        .access_token
        .strip_prefix("ri_")
        .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid());
    }
    Ok(grant)
}

async fn revoke(http: &Client, host: &str, key: &str) -> Result<(), CallError> {
    let response = http.post(format!("{host}/api/odex/disconnect")).bearer_auth(key).send().await;
    match response.map(|r| r.status()) {
        // A key revoked on the website is already unusable.
        Ok(StatusCode::NO_CONTENT | StatusCode::UNAUTHORIZED) => Ok(()),
        _ => Err(CallError::new("Could not revoke your Odex key. Your connection is still saved. Try again or revoke it in RogueIntelligence → API keys.")),
    }
}

async fn ensure_available(d: &Desktop) -> Result<(), CallError> {
    let config = d.engine.request("config/read", json!({})).await?;
    if secrets::has(PROFILE)
        || secrets::has(&secret_id())
        || !config["user"]["model_providers"][ID].is_null()
        || !config["effective"]["model_providers"][ID].is_null()
    {
        return Err(CallError::new(
            "The rogue-account endpoint already exists. Disconnect it or rename your manual endpoint first.",
        ));
    }
    Ok(())
}

async fn save(d: &Desktop, grant: &Grant) -> CallResult {
    ensure_available(d).await?;
    let profile = json!({"email":grant.email,"keyName":grant.key_name});
    secrets::set(PROFILE, Some(&profile.to_string()))?;
    let result = d
        .engine
        .request(
            "provider/upsert",
            json!({
                "id":ID, "apiKey":grant.access_token,
                "provider":{"name":"RogueIntelligence","base_url":ROGUE_API,"wire_api":"chat","enabled":true}
            }),
        )
        .await;
    if let Err(err) = result {
        // A failure saving the encrypted key can follow a successful config write.
        let _ = d.engine.request("provider/remove", json!({"id":ID})).await;
        let _ = secrets::set(PROFILE, None);
        return Err(err);
    }
    Ok(profile)
}

async fn connect(d: &Desktop, label: &str, http: &Client) -> CallResult {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let redirect = format!("http://{}/callback", listener.local_addr()?);
    let pkce = generate_pkce();
    let state = generate_pkce().verifier;
    let url = authorize_url(&redirect, &state, &pkce.challenge);
    let cancel = CancellationToken::new();
    *WAITING.lock().unwrap() = Some((label.to_owned(), cancel.clone()));
    let code = async {
        ensure_available(d).await?;
        if cancel.is_cancelled() {
            return Ok(None);
        }
        shell::try_open_external(url.as_str()).map_err(|_| CallError::new("Could not open the default browser."))?;
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Ok(None),
            result = wait_for_callback(&listener, &state, TIMEOUT) => result.map(Some)
                .map_err(|_| CallError::new("Sign-in was declined or expired. You can start again.")),
        }
    }
    .await;
    WAITING.lock().unwrap().take();
    drop(listener);
    let Some(code) = code? else { return Ok(Value::Null) };
    let grant = exchange(http, origin(), &redirect, &code, &pkce.verifier).await?;
    let result = save(d, &grant).await;
    if result.is_err() && revoke(http, origin(), &grant.access_token).await.is_err() {
        return Err(CallError::new(format!(
            "Odex could not save the connection. Revoke {} in RogueIntelligence → API keys.",
            grant.key_name
        )));
    }
    result
}

pub async fn command(d: &Desktop, label: &str, cmd: &str) -> CallResult {
    match cmd {
        "rogue:account" => {
            return Ok(secrets::get(PROFILE)
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .map(|v| json!({"email":v["email"],"keyName":v["keyName"]}))
                .unwrap_or(Value::Null));
        }
        "rogue:cancel" => {
            if let Some((owner, cancel)) = &*WAITING.lock().unwrap() {
                if owner == label {
                    cancel.cancel();
                }
            }
            return Ok(Value::Null);
        }
        _ => {}
    }
    let _guard = OPERATION.try_lock().map_err(|_| CallError::new("An account change is already in progress."))?;
    let http =
        Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).build()?;
    match cmd {
        "rogue:connect" => connect(d, label, &http).await,
        "rogue:disconnect" => {
            if !secrets::has(PROFILE) {
                return Err(CallError::new("No RogueIntelligence account is connected."));
            }
            if let Some(key) = secrets::get(&secret_id()) {
                revoke(&http, origin(), &key).await?;
            } else if secrets::has(&secret_id()) {
                return Err(CallError::new("Unlock your system key store or revoke the key on the website."));
            }
            d.engine.request("provider/remove", json!({"id":ID})).await?;
            if secrets::has(&secret_id()) {
                secrets::set(&secret_id(), None)?;
            }
            secrets::set(PROFILE, None)?;
            Ok(Value::Null)
        }
        _ => Err(CallError::new("Unknown account action.")),
    }
}
