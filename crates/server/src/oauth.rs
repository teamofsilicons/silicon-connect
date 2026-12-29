//! Provider (upstream MCP) OAuth: PKCE authorization of a provider account for a
//! connection. Unrelated to Silicon Accounts sign-in.
use crate::{
    auth::{self, Auth, Live},
    connections::{self, ConnectionRecord, ProviderGrant},
    error::{Error, Result},
    state::{App, hash, now, secret},
    store::ENV,
};
use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, header},
    response::{Html, IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, time::Duration};

/// One provider authorization in progress (expires after 10 minutes). `other`
/// keeps fields of earlier releases; such attempts can no longer complete.
#[derive(Clone, Serialize, Deserialize)]
pub struct Attempt {
    pub key: String,
    pub connection_id: String,
    /// The account that started it.
    #[serde(default)]
    pub account_uuid: String,
    #[serde(default)]
    pub created_at: i64,
    pub verifier: String,
    client: Client,
    pub token_url: String,
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub require_iss: bool,
    pub resource: String,
    pub authorization_url: String,
    pub expires_at: i64,
    pub cookie: String,
    pub account_epoch: i64,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
/// The replacement counter of `account`'s provider account on `c`.
pub fn epoch(app: &App, c: &ConnectionRecord, account: &str) -> Result<i64> {
    Ok(app
        .store
        .get::<i64>(
            "account_epoch",
            &connections::credential_key(&c.id, account),
        )?
        .unwrap_or(0))
}
pub fn bump_epoch(app: &App, c: &ConnectionRecord, account: &str) -> Result<()> {
    app.store.put(
        "account_epoch",
        &connections::credential_key(&c.id, account),
        ENV,
        &c.owner_uuid,
        account,
        None,
        &(epoch(app, c, account)? + 1),
        None,
    )
}
fn failure(code: &str, message: &str) -> Error {
    Error::new(
        400,
        code,
        message,
        "Inspect the provider's OAuth configuration or connect a protected bearer credential instead.",
    )
}
async fn client(app: &App, url: &str) -> Result<reqwest::Client> {
    let policy = crate::execution::network_policy(app, url).await?;
    Ok(silicon_connect_mcp::validated_http_client(
        url,
        policy,
        Duration::from_secs(10),
        Duration::from_secs(25),
    )
    .await?)
}
async fn body(response: reqwest::Response) -> Result<Value> {
    if !response.status().is_success() {
        return Err(failure(
            "provider_oauth_rejected",
            "The provider rejected this OAuth operation.",
        ));
    }
    if response.content_length().is_some_and(|s| s > 1024 * 1024) {
        return Err(failure(
            "provider_oauth_invalid",
            "OAuth metadata was too large.",
        ));
    }
    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| {
        failure(
            "provider_oauth_unavailable",
            "The OAuth response was interrupted.",
        )
    })? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err(failure(
                "provider_oauth_invalid",
                "OAuth response was too large.",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        failure(
            "provider_oauth_invalid",
            "The OAuth response was not valid JSON.",
        )
    })
}
async fn fetch(app: &App, url: &str) -> Result<Value> {
    body(client(app, url).await?.get(url).send().await.map_err(|_| {
        failure(
            "provider_oauth_unavailable",
            "The OAuth provider could not be reached.",
        )
    })?)
    .await
}
async fn discover(app: &App, urls: &[String]) -> Result<Value> {
    for url in urls {
        let response = client(app, url).await?.get(url).send().await.map_err(|_| {
            failure(
                "provider_oauth_unavailable",
                "The OAuth discovery endpoint could not be reached.",
            )
        })?;
        // Only an absent endpoint permits fallback. Do not hide an invalid
        // document, issuer mismatch, redirect or authorization failure.
        if matches!(response.status().as_u16(), 404 | 410) {
            continue;
        }
        return body(response).await;
    }
    Err(failure(
        "oauth_metadata_not_found",
        "The provider did not publish OAuth metadata at its supported discovery endpoints.",
    ))
}
fn required(v: &Value, key: &str) -> Result<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            failure(
                "provider_oauth_invalid",
                "The provider omitted required OAuth metadata.",
            )
        })
}
fn metadata_url(issuer: &url::Url, name: &str) -> String {
    let path = issuer.path().trim_end_matches('/');
    format!(
        "{}/.well-known/{name}{path}",
        issuer.origin().ascii_serialization()
    )
}
fn authorization_metadata_urls(issuer: &url::Url) -> Vec<String> {
    let mut urls = vec![
        metadata_url(issuer, "oauth-authorization-server"),
        metadata_url(issuer, "openid-configuration"),
    ];
    if !issuer.path().trim_matches('/').is_empty() {
        urls.push(format!(
            "{}/.well-known/openid-configuration",
            issuer.as_str().trim_end_matches('/')
        ));
    }
    urls
}
/// Microsoft names the issuer for every company as a template, and does not say that it supports
/// PKCE: https://learn.microsoft.com/entra/identity-platform/v2-oauth2-auth-code-flow
fn complete_microsoft(issuer: &str, metadata: &mut Value) {
    if issuer.starts_with("https://login.microsoftonline.com/")
        && metadata["issuer"] == "https://login.microsoftonline.com/{tenantid}/v2.0"
    {
        metadata["issuer"] = json!(issuer);
        metadata["code_challenge_methods_supported"] = json!(["S256"]);
    }
}
async fn authorization_metadata(app: &App, issuer: &str) -> Result<Value> {
    let mut metadata = discover(app, &authorization_metadata_urls(&issuer_url(issuer)?)).await?;
    complete_microsoft(issuer, &mut metadata);
    // Google and others name themselves with a closing slash in one document only.
    if required(&metadata, "issuer")?.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(failure(
            "issuer_mismatch",
            "The OAuth metadata issuer does not match its discovery source.",
        ));
    }
    Ok(metadata)
}

#[derive(Default, Debug, PartialEq, Eq)]
struct BearerChallenge {
    resource_metadata: Option<String>,
    scope: Option<String>,
}
fn challenge_error() -> Error {
    failure(
        "provider_oauth_invalid",
        "The provider returned an invalid or ambiguous Bearer challenge.",
    )
}
fn token_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}
fn auth_value(value: &str) -> Result<String> {
    if let Some(quoted) = value.strip_prefix('"') {
        let mut escaped = false;
        let mut result = String::new();
        for (index, ch) in quoted.char_indices() {
            if escaped {
                if ch.is_control() {
                    return Err(challenge_error());
                }
                result.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return if quoted[index + 1..].trim().is_empty() {
                    Ok(result)
                } else {
                    Err(challenge_error())
                };
            } else if ch.is_control() {
                return Err(challenge_error());
            } else {
                result.push(ch);
            }
        }
        Err(challenge_error())
    } else if !value.is_empty() && value.bytes().all(token_char) {
        Ok(value.into())
    } else {
        Err(challenge_error())
    }
}
fn bearer_challenge(headers: &HeaderMap) -> Result<BearerChallenge> {
    let mut bearer: Option<BTreeMap<String, String>> = None;
    let mut challenges = Vec::new();
    let mut bytes = 0;
    for header in headers.get_all(header::WWW_AUTHENTICATE) {
        let text = header.to_str().map_err(|_| challenge_error())?;
        bytes += text.len();
        if bytes > 16384 {
            return Err(challenge_error());
        }
        let mut quoted = false;
        let mut escaped = false;
        let mut start = 0;
        let mut parts = Vec::new();
        for (index, byte) in text.bytes().enumerate() {
            if escaped {
                escaped = false;
            } else if quoted && byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = !quoted;
            } else if !quoted && byte == b',' {
                parts.push(&text[start..index]);
                start = index + 1;
            }
        }
        if quoted || escaped {
            return Err(challenge_error());
        }
        parts.push(&text[start..]);
        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let token_end = part.bytes().take_while(|b| token_char(*b)).count();
            if token_end == 0 {
                return Err(challenge_error());
            }
            let mut name = &part[..token_end];
            let mut rest = part[token_end..].trim_start();
            if !rest.starts_with('=') {
                if let Some(previous) = bearer.take() {
                    challenges.push(previous);
                }
                if !name.eq_ignore_ascii_case("bearer") {
                    continue;
                }
                bearer = Some(BTreeMap::new());
                if rest.is_empty() {
                    continue;
                }
                let token_end = rest.bytes().take_while(|b| token_char(*b)).count();
                name = &rest[..token_end];
                rest = rest[token_end..].trim_start();
            }
            if let Some(params) = &mut bearer {
                let value = auth_value(rest.strip_prefix('=').ok_or_else(challenge_error)?.trim())?;
                if name.is_empty()
                    || params.len() >= 32
                    || params.insert(name.to_ascii_lowercase(), value).is_some()
                {
                    return Err(challenge_error());
                }
            }
        }
        if let Some(previous) = bearer.take() {
            challenges.push(previous);
        }
    }
    if challenges.len() > 1 {
        return Err(challenge_error());
    }
    let mut params = challenges.pop().unwrap_or_default();
    Ok(BearerChallenge {
        resource_metadata: params.remove("resource_metadata"),
        scope: params.remove("scope"),
    })
}
/// Also ask to stay signed in, where the provider has a scope for it.
fn stay_signed_in(scope: String, metadata: &Value) -> String {
    const OFFLINE: &str = "offline_access";
    let offered = metadata["scopes_supported"]
        .as_array()
        .is_some_and(|scopes| scopes.iter().any(|s| s == OFFLINE));
    if offered && !scope.split(' ').any(|s| s == OFFLINE) {
        format!("{scope} {OFFLINE}")
    } else {
        scope
    }
}
fn selected_scope(challenge: &BearerChallenge, resource: &Value) -> Result<Option<String>> {
    let scope = match &challenge.scope {
        Some(scope) => scope.clone(),
        None => match resource.get("scopes_supported") {
            None => return Ok(None),
            Some(Value::Array(scopes)) => scopes
                .iter()
                .map(|scope| scope.as_str().ok_or_else(challenge_error))
                .collect::<Result<Vec<_>>>()?
                .join(" "),
            _ => return Err(challenge_error()),
        },
    };
    if scope.is_empty() && challenge.scope.is_none() {
        return Ok(None);
    }
    if scope.is_empty()
        || scope.len() > 8192
        || !scope.bytes().all(|b| {
            b == b' ' || b == b'!' || (b'#'..=b'[').contains(&b) || (b']'..=b'~').contains(&b)
        })
    {
        return Err(challenge_error());
    }
    let scope = scope
        .split(' ')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if scope.is_empty() {
        return Err(challenge_error());
    }
    Ok(Some(scope))
}

fn public_endpoints(app: &App) -> Result<(url::Url, String, String)> {
    let base = app.config.public_url.trim_end_matches('/');
    let url = issuer_url(base)?;
    if base.len() > 2048
        || base.contains('\\')
        || base.split('/').any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "." | ".." | "%2e" | ".%2e" | "%2e." | "%2e%2e"
            )
        })
    {
        return Err(failure(
            "invalid_public_url",
            "Configure a public Silicon Connect URL without dot path segments or a query.",
        ));
    }
    Ok((
        url,
        format!("{base}/oauth/client-metadata.json"),
        format!("{base}/oauth/callback"),
    ))
}
fn registration_metadata(app: &App) -> Result<Value> {
    let (url, _, redirect) = public_endpoints(app)?;
    let local = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    Ok(
        json!({"client_name":"Silicon Connect","redirect_uris":[redirect],"grant_types":["authorization_code","refresh_token"],"response_types":["code"],"token_endpoint_auth_method":"none","application_type":if local {"native"} else {"web"}}),
    )
}
pub async fn client_metadata(State(app): State<App>) -> Result<impl IntoResponse> {
    let (url, client_id, _) = public_endpoints(&app)?;
    if url.scheme() != "https" {
        return Err(Error::missing());
    }
    let mut metadata = registration_metadata(&app)?;
    metadata["client_id"] = json!(client_id);
    // Consent pages show these. The website draws its icon at /icon (web/app/icon.tsx).
    let web = app.config.web_url.trim_end_matches('/');
    metadata["client_uri"] = json!(web);
    metadata["logo_uri"] = json!(format!("{web}/icon"));
    // Providers keep a copy of this document, and WorkOS verifies only one that may be kept.
    Ok((
        [(header::CACHE_CONTROL, "public, max-age=3600")],
        Json(metadata),
    ))
}
fn issuer_url(issuer: &str) -> Result<url::Url> {
    let url = url::Url::parse(issuer).map_err(|_| {
        failure(
            "provider_oauth_invalid",
            "The authorization server URL is invalid.",
        )
    })?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(failure(
            "provider_oauth_invalid",
            "The authorization server issuer must be an absolute URL without credentials, a query or a fragment.",
        ));
    }
    Ok(url)
}
fn validate_issuer(expected: &str, actual: Option<&str>, required: bool) -> Result<()> {
    // Issuer identity is an exact OAuth identifier, not a normalized URL. This
    // check also applies to authorization error responses before consuming code.
    if expected.is_empty()
        || actual.is_some_and(|issuer| issuer != expected)
        || required && actual.is_none()
    {
        return Err(failure(
            "issuer_mismatch",
            "The OAuth authorization response did not identify the expected issuer. Start a new authorization attempt.",
        ));
    }
    Ok(())
}
/// An OAuth client and, for confidential ones, how it proves itself to the token
/// endpoint. The secret is only ever stored in encrypted records.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Client {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
    /// Send the secret in the Authorization header instead of the form.
    #[serde(default)]
    basic: bool,
}
impl Client {
    fn public(client_id: String) -> Self {
        Self {
            client_id,
            ..Default::default()
        }
    }
    fn confidential(client_id: String, client_secret: Option<String>, metadata: &Value) -> Self {
        let methods = metadata
            .get("token_endpoint_auth_methods_supported")
            .and_then(Value::as_array);
        // The specification's default, when a provider lists nothing, is basic. In
        // practice every such provider also reads the form, so only a list decides.
        let basic = methods.is_some_and(|m| {
            m.iter().any(|x| x == "client_secret_basic")
                && !m.iter().any(|x| x == "client_secret_post")
        });
        Self {
            client_id,
            client_secret,
            basic,
        }
    }
    async fn token(
        &self,
        app: &App,
        url: &str,
        form: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let mut form = form.to_vec();
        form.push(("client_id", &self.client_id));
        // GitHub answers with a form unless JSON is asked for.
        let mut request = client(app, url)
            .await?
            .post(url)
            .header(header::ACCEPT, "application/json");
        if let Some(secret) = &self.client_secret {
            if self.basic {
                let encode = |v: &str| {
                    url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
                };
                request = request.basic_auth(encode(&self.client_id), Some(encode(secret)));
            } else {
                form.push(("client_secret", secret));
            }
        }
        request.form(&form).send().await.map_err(|_| {
            failure(
                "provider_exchange_failed",
                "The provider's sign-in service did not answer. Start authorization again.",
            )
        })
    }
}
async fn client_identifier(
    app: &App,
    configured: Option<Client>,
    metadata: &Value,
) -> Result<Client> {
    if let Some(client) = configured {
        let invalid = |v: &str| v.is_empty() || v.len() > 2048 || v.chars().any(char::is_control);
        if invalid(&client.client_id) || client.client_secret.as_deref().is_some_and(invalid) {
            return Err(Error::bad("Invalid provider client ID or secret."));
        }
        return Ok(client);
    }
    let (public_url, client_id, _) = public_endpoints(app)?;
    if metadata.get("client_id_metadata_document_supported") == Some(&Value::Bool(true))
        && public_url.scheme() == "https"
    {
        return Ok(Client::public(client_id));
    }
    if let Some(registration) = metadata
        .get("registration_endpoint")
        .and_then(Value::as_str)
    {
        let response = client(app, registration)
            .await?
            .post(registration)
            .json(&registration_metadata(app)?)
            .send()
            .await
            .map_err(|_| {
                failure(
                    "provider_registration_failed",
                    "OAuth client registration could not be completed.",
                )
            })?;
        if !response.status().is_success() {
            return Err(failure(
                "provider_registration_failed",
                "The provider refused to register Silicon Connect automatically. Create an OAuth app with the provider and enter its client ID and secret.",
            ));
        }
        let registration = body(response).await?;
        let client_id = required(&registration, "client_id")?;
        if client_id.len() > 2048 || client_id.chars().any(char::is_control) {
            return Err(failure(
                "provider_oauth_invalid",
                "The provider returned an invalid client identifier.",
            ));
        }
        let mut registered = Client::public(client_id);
        if let Some(method) = registration
            .get("token_endpoint_auth_method")
            .and_then(Value::as_str)
            .filter(|method| *method != "none")
        {
            registered.client_secret = Some(required(&registration, "client_secret")?);
            registered.basic = method == "client_secret_basic";
        }
        return Ok(registered);
    }
    Err(failure(
        "registration_required",
        "This provider needs an OAuth app of yours. Create one with the provider, add Silicon Connect's callback URL to it, then enter its client ID and secret.",
    ))
}
#[derive(Deserialize)]
pub struct AuthorizeInput {
    /// An OAuth app of the caller's own. It is kept for later sign-ins.
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// Forget the caller's own app and use Silicon Connect's again.
    #[serde(default)]
    pub default_app: bool,
}
/// The caller's own OAuth app for one provider account of a connection.
#[derive(Serialize, Deserialize)]
struct OwnApp {
    connection_id: String,
    client_id: String,
    client_secret: Option<String>,
}
/// Which OAuth app signs in: the one just given, the caller's saved one, ours for
/// this service, or `None` for automatic registration.
fn chosen_app(
    app: &App,
    c: &ConnectionRecord,
    account: &str,
    issuer: &str,
    input: AuthorizeInput,
) -> Result<Option<(String, Option<String>)>> {
    let key = connections::credential_key(&c.id, account);
    if let Some(id) = input.client_id.filter(|id| !id.trim().is_empty()) {
        let own = OwnApp {
            connection_id: c.id.clone(),
            client_id: id.trim().into(),
            client_secret: input.client_secret.filter(|s| !s.is_empty()),
        };
        app.store.put(
            "own_app",
            &key,
            ENV,
            &c.owner_uuid,
            account,
            None,
            &own,
            None,
        )?;
        return Ok(Some((own.client_id, own.client_secret)));
    }
    if input.default_app {
        app.store.delete("own_app", &key)?;
    } else if let Some(own) = app.store.get::<OwnApp>("own_app", &key)? {
        return Ok(Some((own.client_id, own.client_secret)));
    }
    crate::services::shared_app(app, c, issuer)
}
pub async fn authorize(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Json(input): Json<AuthorizeInput>,
) -> Result<Response> {
    let (c, access) = connections::resolve(&app, &a.account, &name, false).await?;
    let (authorization_url, state) = begin(&app, &a, c, access, input).await?;
    Ok(Json(json!({"data":{"authorization_url":authorization_url,"state":state}})).into_response())
}
/// Start signing a provider account in. Answers the page to open, and its state.
pub async fn begin(
    app: &App,
    a: &Auth,
    c: ConnectionRecord,
    access: connections::Access,
    input: AuthorizeInput,
) -> Result<(String, String)> {
    if c.host_id.is_some() {
        return Err(failure(
            "configure_on_host",
            "Authorize local MCP accounts on their registered host.",
        ));
    }
    if c.auth_mode == "none" || c.auth_mode == "shared" && !access.manages() {
        return Err(Error::denied());
    }
    let account = connections::execution_account(&c, a.uuid()).to_owned();
    let account_epoch = epoch(app, &c, &account)?;
    let endpoint = url::Url::parse(c.url.as_deref().ok_or_else(Error::internal)?)
        .map_err(|_| Error::bad("Invalid MCP URL."))?;
    // Only the initial unauthorized Bearer challenge chooses requested scopes.
    let probe = client(app, endpoint.as_str())
        .await?
        .get(endpoint.as_str())
        .send()
        .await
        .map_err(|_| {
            failure(
                "provider_oauth_unavailable",
                "The MCP provider could not be reached.",
            )
        })?;
    let challenge = if probe.status() == reqwest::StatusCode::UNAUTHORIZED {
        bearer_challenge(probe.headers())?
    } else {
        BearerChallenge::default()
    };
    drop(probe);
    let resource = if let Some(resource_url) = &challenge.resource_metadata {
        fetch(app, resource_url).await?
    } else {
        let path = metadata_url(&endpoint, "oauth-protected-resource");
        let root = format!(
            "{}/.well-known/oauth-protected-resource",
            endpoint.origin().ascii_serialization()
        );
        let urls = if path == root {
            vec![root]
        } else {
            vec![path, root]
        };
        match discover(app, &urls).await {
            // MCP before 2025-06-18: the server's own origin is its authorization server.
            Err(error) if error.1.code == "oauth_metadata_not_found" => json!({
                "resource": endpoint.as_str(),
                "authorization_servers": [endpoint.origin().ascii_serialization()],
            }),
            found => found?,
        }
    };
    let scope = match crate::services::scopes(app, &c)? {
        Some(scope) => Some(scope),
        None => selected_scope(&challenge, &resource)?,
    };
    let resource_id = required(&resource, "resource")?;
    let resource_parsed = url::Url::parse(&resource_id).map_err(|_| {
        failure(
            "provider_oauth_invalid",
            "The provider resource identifier is invalid.",
        )
    })?;
    if resource_parsed.origin() != endpoint.origin()
        || !(endpoint.path() == resource_parsed.path()
            || endpoint.path().starts_with(&format!(
                "{}/",
                resource_parsed.path().trim_end_matches('/')
            )))
        || resource_parsed.query().is_some()
        || resource_parsed.fragment().is_some()
        || !resource_parsed.username().is_empty()
        || resource_parsed.password().is_some()
    {
        return Err(failure(
            "resource_mismatch",
            "The provider's OAuth resource does not match this MCP connection.",
        ));
    }
    let issuer = resource
        .get("authorization_servers")
        .and_then(Value::as_array)
        .and_then(|v| v.first())
        .and_then(Value::as_str)
        .ok_or_else(|| {
            failure(
                "oauth_not_supported",
                "This MCP did not advertise an OAuth authorization server.",
            )
        })?;
    let metadata = authorization_metadata(app, issuer).await?;
    if !metadata
        .get("code_challenge_methods_supported")
        .and_then(Value::as_array)
        .is_some_and(|v| v.iter().any(|x| x == "S256"))
    {
        return Err(failure(
            "pkce_required",
            "This provider must support OAuth PKCE with S256.",
        ));
    }
    let authorize_url = required(&metadata, "authorization_endpoint")?;
    let token_url = required(&metadata, "token_endpoint")?;
    let _ = client(app, &authorize_url).await?;
    let _ = client(app, &token_url).await?;
    let (_, _, redirect) = public_endpoints(app)?;
    let configured = chosen_app(app, &c, &account, issuer, input)?
        .map(|(id, secret)| Client::confidential(id, secret, &metadata));
    let oauth_client = client_identifier(app, configured, &metadata).await?;
    let verifier = secret("");
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = secret("mpo_");
    let key = hash(&state);
    let nonce = secret("mpb_");
    let mut destination = url::Url::parse(&authorize_url)
        .map_err(|_| Error::bad("Invalid authorization endpoint."))?;
    destination
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &oauth_client.client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("resource", &resource_id);
    if let Some(scope) = scope {
        destination
            .query_pairs_mut()
            .append_pair("scope", &stay_signed_in(scope, &metadata));
    }
    // These return a refresh token only when asked in their own way; without one the
    // account would have to be reconnected every few hours.
    let offline: &[(&str, &str)] = match destination.host_str() {
        Some("accounts.google.com") => &[("access_type", "offline"), ("prompt", "consent")],
        Some("www.dropbox.com") => &[("token_access_type", "offline")],
        _ => &[],
    };
    destination.query_pairs_mut().extend_pairs(offline);
    let mut attempt = Attempt {
        key: key.clone(),
        connection_id: c.id.clone(),
        account_uuid: a.uuid().into(),
        created_at: now(),
        verifier,
        client: oauth_client,
        token_url,
        issuer: required(&metadata, "issuer")?,
        require_iss: metadata.get("authorization_response_iss_parameter_supported")
            == Some(&Value::Bool(true)),
        resource: resource_id,
        authorization_url: destination.to_string(),
        expires_at: now() + 600,
        cookie: nonce,
        account_epoch,
        other: Map::new(),
    };
    if crate::organizations::is_group(&c.owner_uuid) {
        attempt.other.insert(
            "work_session".into(),
            json!(crate::organizations::retain(app, a)?),
        );
    }
    let (current, _) = connections::resolve(app, &a.account, &attempt.connection_id, false).await?;
    if current.version != c.version || epoch(app, &current, &account)? != account_epoch {
        return Err(Error::denied());
    }
    app.store.put(
        "oauth_attempt",
        &key,
        ENV,
        &c.owner_uuid,
        a.uuid(),
        None,
        &attempt,
        Some(0),
    )?;
    Ok((
        format!(
            "{}/oauth/start?state={state}",
            app.config.public_url.trim_end_matches('/')
        ),
        state,
    ))
}
#[derive(Deserialize)]
pub struct OAuthQuery {
    pub state: String,
    pub code: Option<String>,
    pub error: Option<String>,
    pub iss: Option<String>,
}
type Asked = std::result::Result<Query<OAuthQuery>, QueryRejection>;
fn complete(asked: Asked) -> Result<OAuthQuery> {
    asked
        .map(|Query(q)| q)
        .map_err(|_| Error::bad("This sign-in address is not complete."))
}
fn escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn cookie_header(app: &App, name: &str, value: &str, age: i64) -> String {
    format!(
        "{name}={value}; Path=/oauth; HttpOnly; SameSite=Lax; Max-Age={age}{}",
        if app.config.public_url.starts_with("https://") {
            "; Secure"
        } else {
            ""
        }
    )
}
fn attempt_expired() -> Error {
    Error::new(
        401,
        "authorization_expired",
        "This provider authorization link expired or was already used.",
        "Start the provider account connection again from Silicon Connect.",
    )
}
const PAGE: &str = "font:18px system-ui;max-width:480px;margin:10vh auto;padding:24px";
pub async fn start(State(app): State<App>, asked: Asked) -> Result<Response> {
    let q = complete(asked)?;
    let attempt = app
        .store
        .get::<Attempt>("oauth_attempt", &hash(&q.state))?
        .filter(|attempt| !attempt.account_uuid.is_empty())
        .ok_or_else(attempt_expired)?;
    if attempt.expires_at <= now() {
        return Err(attempt_expired());
    }
    let mut a = auth::for_account(&app, &attempt.account_uuid, attempt.created_at)?;
    crate::organizations::restore(
        &app,
        &mut a.account,
        attempt.other.get("work_session").and_then(Value::as_str),
    )
    .await?;
    let (c, _) = connections::resolve(&app, &a.account, &attempt.connection_id, false).await?;
    let name = crate::services::of(&app, &c)?.map_or(c.name.clone(), |offer| offer.def.name);
    // Whoever opened this link sees whose account it connects before signing in anywhere.
    let mut response = Html(format!(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>Connect {name} · Silicon Connect</title><body style='{PAGE}'><h1 style='font-size:28px'>Connect {name}</h1>\
         <p>You sign in to {name}, and it is connected for <strong>{}</strong>.</p><p>{}</p>\
         <p><a href='{}' style='display:inline-block;padding:12px 24px;border-radius:999px;background:#111;color:#fff;text-decoration:none'>Continue</a></p>\
         <p>Not you? Close this window.</p></body></html>",
        escape(a.account.label()),
        if c.auth_mode == "shared" {
            "Only the Carbons and Silicons you allow can use it. They never see your password or key."
        } else {
            "Only you can use it."
        },
        escape(&attempt.authorization_url),
        name = escape(&name),
    ))
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        cookie_header(
            &app,
            &format!("connect_oauth_{}", &attempt.key[..16]),
            &attempt.cookie,
            600,
        )
        .parse()
        .map_err(|_| Error::internal())?,
    );
    Ok(response)
}
pub async fn callback(
    State(app): State<App>,
    headers: HeaderMap,
    asked: Asked,
) -> Result<Response> {
    let q = complete(asked)?;
    let key = hash(&q.state);
    let _guard = app.lock(&format!("oauth:{key}")).await?;
    let attempt = app
        .store
        .get::<Attempt>("oauth_attempt", &key)?
        .filter(|attempt| !attempt.account_uuid.is_empty())
        .ok_or_else(attempt_expired)?;
    if attempt.expires_at <= now()
        || auth::cookie(&headers, &format!("connect_oauth_{}", &key[..16])).as_deref()
            != Some(&attempt.cookie)
    {
        return Err(attempt_expired());
    }
    validate_issuer(&attempt.issuer, q.iss.as_deref(), attempt.require_iss)?;
    let mut a = auth::for_account(&app, &attempt.account_uuid, attempt.created_at)?;
    crate::organizations::restore(
        &app,
        &mut a.account,
        attempt.other.get("work_session").and_then(Value::as_str),
    )
    .await?;
    let (c, access) = connections::resolve(&app, &a.account, &attempt.connection_id, false).await?;
    if c.auth_mode == "shared" && !access.manages() {
        return Err(Error::denied());
    }
    let account = connections::execution_account(&c, a.uuid()).to_owned();
    let credential_key = connections::credential_key(&c.id, &account);
    let _account_guard = app.lock(&format!("credential:{credential_key}")).await?;
    if epoch(&app, &c, &account)? != attempt.account_epoch {
        return Err(Error::new(
            409,
            "account_changed",
            "This account changed after authorization started.",
            "Start a fresh provider authorization attempt.",
        ));
    }
    {
        let (current, _) = connections::resolve(&app, &a.account, &c.id, false).await?;
        if current.version != c.version {
            return Err(Error::denied());
        }
        app.store.delete("oauth_attempt", &key)?;
    }
    if q.error.is_some() {
        return Err(failure(
            "provider_consent_denied",
            "Provider authorization was declined. Your existing account was not changed.",
        ));
    }
    let code = q
        .code
        .filter(|s| !s.is_empty() && s.len() <= 16384)
        .ok_or_else(|| Error::bad("OAuth callback omitted its authorization code."))?;
    let redirect = format!(
        "{}/oauth/callback",
        app.config.public_url.trim_end_matches('/')
    );
    let response = attempt
        .client
        .token(
            &app,
            &attempt.token_url,
            &[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", &redirect),
                ("code_verifier", &attempt.verifier),
                ("resource", &attempt.resource),
            ],
        )
        .await?;
    let tokens = body(response).await?;
    validate_token(&tokens)?;
    let token = required(&tokens, "access_token")?;
    let mut a = auth::for_account(&app, &attempt.account_uuid, attempt.created_at)?;
    crate::organizations::restore(
        &app,
        &mut a.account,
        attempt.other.get("work_session").and_then(Value::as_str),
    )
    .await?;
    let (current, _) = connections::resolve(&app, &a.account, &c.id, false).await?;
    if current.version != c.version {
        return Err(Error::denied());
    }
    let g = ProviderGrant {
        connection_id: c.id.clone(),
        owner_uuid: account.clone(),
        connected_by: Some(a.uuid().into()),
        label: a.account.label().to_owned(),
        kind: "oauth".into(),
        secret: token,
        header_name: None,
        oauth: Some(
            json!({"issuer":attempt.issuer,"token_url":attempt.token_url,"client":attempt.client,"resource":attempt.resource,"refresh_token":tokens.get("refresh_token"),"expires_at":expiry(&tokens, tokens.get("refresh_token").is_some_and(Value::is_string))}),
        ),
        other: Map::new(),
    };
    // Every successful account replacement advances the epoch, including OAuth
    // callbacks. Older authorization windows cannot replace the new account.
    bump_epoch(&app, &c, &account)?;
    crate::execution::invalidate_connection(&app, &c.id)?;
    app.store.put(
        "credential",
        &credential_key,
        ENV,
        &c.owner_uuid,
        &account,
        None,
        &g,
        None,
    )?;
    Ok(Html(format!(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>Connected · Silicon Connect</title><body style='{PAGE}'><h1 style='font-size:28px'>Connected</h1>\
         <p>You can close this window.</p><script>window.close()</script></body></html>"
    ))
    .into_response())
}
/// Delete the sign-ins that nobody finished in time.
pub fn sweep(app: &App) -> Result<()> {
    for attempt in app.store.list::<Attempt>("oauth_attempt", None)? {
        if attempt.expires_at <= now() {
            app.store.delete("oauth_attempt", &attempt.key)?;
        }
    }
    Ok(())
}
/// When to refresh. A token without an expiry or a refresh token does not expire.
fn expiry(tokens: &Value, refreshable: bool) -> i64 {
    const YEAR: i64 = 31_536_000;
    match tokens.get("expires_in").and_then(Value::as_i64) {
        Some(seconds) => now() + seconds.clamp(1, YEAR),
        None if refreshable => now() + 3600,
        None => now() + 100 * YEAR,
    }
}
fn validate_token(tokens: &Value) -> Result<()> {
    let token = required(tokens, "access_token")?;
    if !tokens
        .get("token_type")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
        || token.len() > 16384
        || token.contains(['\r', '\n'])
    {
        return Err(failure(
            "provider_oauth_invalid",
            "The provider returned an unsupported token type or invalid credential.",
        ));
    }
    Ok(())
}
async fn replace_existing_grant(
    app: &App,
    c: &ConnectionRecord,
    a: &Auth,
    key: &str,
    expected: &ProviderGrant,
    replacement: &ProviderGrant,
) -> Result<()> {
    // The caller holds the credential lock. Connection deletion does not, so a
    // grant loaded before waiting is only ever replaced in place, never upserted.
    let (current, _) = connections::resolve(app, &a.account, &c.id, false).await?;
    if current.version != c.version {
        return Err(Error::denied());
    }
    let expected = serde_json::to_value(expected)?;
    let mut replaced = false;
    app.store
        .update::<ProviderGrant>("credential", key, |grant| {
            if serde_json::to_value(&*grant).is_ok_and(|value| value == expected) {
                *grant = replacement.clone();
                replaced = true;
                true
            } else {
                false
            }
        })?;
    if !replaced {
        return Err(Error::denied());
    }
    Ok(())
}
/// An access token that ends this soon, in seconds, is too old for another call.
const TOO_SOON: i64 = 30;
fn ends_within(oauth: &Value, seconds: i64) -> bool {
    oauth.get("expires_at").and_then(Value::as_i64).unwrap_or(0) <= now() + seconds
}
/// A renewal that began longer ago than this did not end properly. Every step of one has a
/// limit, and together they stay below it.
const RENEWAL_SECONDS: i64 = 90;
/// Whether a renewal runs, in any copy. A mark without a time comes from an earlier
/// version, which nobody waits for.
fn renewing(oauth: &Value) -> bool {
    oauth.get("refresh_uncertain") == Some(&Value::Bool(true))
        && oauth
            .get("refresh_started_at")
            .and_then(Value::as_i64)
            .is_some_and(|at| now() - at < RENEWAL_SECONDS)
}
/// Why a saved sign-in works no longer, so that somebody has to sign in again. `None` when
/// it works, can be renewed or is just being renewed.
pub fn stopped_working(grant: &ProviderGrant) -> Option<&'static str> {
    let oauth = grant.oauth.as_ref().filter(|_| grant.kind == "oauth")?;
    if oauth.get("refresh_uncertain") == Some(&Value::Bool(true)) {
        return (!renewing(oauth)).then_some(
            "A previous provider refresh had an uncertain outcome. Reconnect the account.",
        );
    }
    (ends_within(oauth, TOO_SOON) && required(oauth, "refresh_token").is_err())
        .then_some("The provider account expired and did not supply a refresh token.")
}
fn grant(app: &App, key: &str) -> Result<ProviderGrant> {
    app.store.get("credential", key)?.ok_or_else(|| {
        failure(
            "provider_authentication_required",
            "This provider account is not connected.",
        )
    })
}
/// Whether this sign-in can be used as it is, for the next `seconds`. An error when
/// somebody has to sign in again.
fn usable(grant: &ProviderGrant, seconds: i64) -> Result<bool> {
    if grant.kind != "oauth" {
        return Ok(true);
    }
    if let Some(reason) = stopped_working(grant) {
        return Err(failure("provider_reconnect_required", reason));
    }
    let oauth = grant.oauth.as_ref().ok_or_else(Error::internal)?;
    Ok(!ends_within(oauth, seconds) && !renewing(oauth))
}
/// The provider account a call of `a` runs with, renewed when its access token is too old.
pub async fn execution_grant(app: &App, c: &ConnectionRecord, a: &Auth) -> Result<ProviderGrant> {
    let key = connections::credential_key(&c.id, connections::execution_account(c, a.uuid()));
    let saved = grant(app, &key)?;
    if saved.maker_left(app)? {
        return Err(failure(
            "provider_reconnect_required",
            "Whoever signed this provider account in no longer uses Silicon Connect.",
        ));
    }
    if usable(&saved, TOO_SOON)? {
        return Ok(saved);
    }
    // On its own: a refresh token works once, so a renewal must not stop between asking the
    // provider and saving the answer because the call that needed it is over.
    let (app, c, a) = (app.clone(), c.clone(), a.clone());
    app.tasks
        .clone()
        .spawn(async move { renew(&app, &c, &a, &key, &saved.secret).await })
        .await
        .map_err(|_| Error::internal())?
}
/// Renew the sign-in whose access token is `old`, once in all copies together. Two things see to that: the lock, and the
/// mark on the record, which only one copy can set and which outlives the lock.
async fn renew(
    app: &App,
    c: &ConnectionRecord,
    a: &Auth,
    key: &str,
    old: &str,
) -> Result<ProviderGrant> {
    let _guard = app.lock(&format!("credential:{key}")).await?;
    let previous = loop {
        let saved = grant(app, key)?;
        // Somebody renewed it meanwhile. However short their token lives, take it: with
        // some providers another renewal would end it while they use it.
        let enough = if saved.secret == old { TOO_SOON } else { 0 };
        if usable(&saved, enough)? {
            return Ok(saved);
        }
        if !saved.oauth.as_ref().is_some_and(renewing) {
            break saved;
        }
        // The copy that renews lost the lock, or stopped. Wait for what it saves.
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let mut oauth = previous.oauth.clone().ok_or_else(Error::internal)?;
    let refresh = required(&oauth, "refresh_token")?;
    let token_url = required(&oauth, "token_url")?;
    let oauth_client: Client =
        serde_json::from_value(oauth["client"].clone()).map_err(|_| Error::internal())?;
    let resource = required(&oauth, "resource")?;
    let mut started = previous.clone();
    oauth["refresh_uncertain"] = json!(true);
    oauth["refresh_started_at"] = json!(now());
    started.oauth = Some(oauth.clone());
    replace_existing_grant(app, c, a, key, &previous, &started).await?;

    let lost = || {
        failure(
            "provider_refresh_uncertain",
            "The provider refresh response was lost. Reconnect this account before another call.",
        )
    };
    let answer = async {
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &*refresh),
            ("resource", &*resource),
        ];
        let response = oauth_client
            .token(app, &token_url, &form)
            .await
            .map_err(|_| lost())?;
        let tokens = body(response).await?;
        validate_token(&tokens)?;
        Ok(tokens)
    };
    let answer = tokio::time::timeout(Duration::from_secs(40), answer)
        .await
        .unwrap_or_else(|_| Err(lost()));
    let mut ended = started.clone();
    if let Some(oauth) = oauth.as_object_mut() {
        oauth.remove("refresh_started_at");
    }
    if let Ok(tokens) = &answer {
        ended.secret = required(tokens, "access_token")?;
        if let Some(token) = tokens.get("refresh_token") {
            oauth["refresh_token"] = token.clone();
        }
        oauth["expires_at"] = json!(expiry(tokens, true));
        oauth["refresh_uncertain"] = json!(false);
    }
    ended.oauth = Some(oauth);
    let saved = save_renewal(app, key, &started, &ended).await;
    answer?;
    if !saved? {
        return Err(Error::denied());
    }
    // The sign-in is safe. Whether this call may still use it is another question.
    let (current, _) = connections::resolve(app, &a.account, &c.id, false).await?;
    if current.version != c.version {
        return Err(Error::denied());
    }
    Ok(ended)
}
/// Save how a renewal ended, if the record is still the one it started with. The earlier
/// refresh token is used up, so a database that is away for a moment must not lose the new
/// one.
async fn save_renewal(
    app: &App,
    key: &str,
    started: &ProviderGrant,
    ended: &ProviderGrant,
) -> Result<bool> {
    let (before, after) = (serde_json::to_value(started)?, serde_json::to_value(ended)?);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let mut saved = false;
        let result = app
            .store
            .update::<ProviderGrant>("credential", key, |grant| {
                let current = serde_json::to_value(&*grant).unwrap_or_default();
                // An attempt whose answer got lost may have saved it already.
                saved = current == before || current == after;
                if current == before {
                    *grant = ended.clone();
                }
                current == before
            });
        match result {
            Ok(_) => return Ok(saved),
            Err(error) if tokio::time::Instant::now() >= deadline => {
                tracing::error!("A renewed sign-in could not be saved");
                return Err(error);
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution::{CallRecord, InvocationData},
        test_support::{Fixture, fixture_with},
    };
    use axum::{Router, http::Uri};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    #[derive(Default)]
    struct Provider {
        exchanges: AtomicUsize,
        /// A renewal arrived. It gets its answer when the test notifies `answer`.
        renewing: tokio::sync::Notify,
        answer: tokio::sync::Notify,
        refuses: AtomicBool,
    }
    async fn request(State(provider): State<Arc<Provider>>, uri: Uri, body: String) -> Response {
        match uri.path() {
            "/provider/token" => {
                provider.exchanges.fetch_add(1, Ordering::SeqCst);
                let form: std::collections::HashMap<_, _> =
                    url::form_urlencoded::parse(body.as_bytes())
                        .into_owned()
                        .collect();
                assert_eq!(form["resource"], "https://mcp.example/mcp");
                if form["grant_type"] == "refresh_token" {
                    provider.renewing.notify_one();
                    provider.answer.notified().await;
                    if provider.refuses.load(Ordering::SeqCst) {
                        let refusal = Json(json!({"error":"invalid_grant"}));
                        return (axum::http::StatusCode::BAD_REQUEST, refusal).into_response();
                    }
                    return Json(
                        json!({"access_token":format!("renewed-{}",provider.exchanges.load(Ordering::SeqCst)),"token_type":"Bearer","expires_in":20}),
                    )
                    .into_response();
                }
                assert_eq!(form["code_verifier"], "verifier");
                Json(json!({"access_token":form["code"],"token_type":"Bearer","expires_in":3600}))
                    .into_response()
            }
            _ => panic!("Unexpected fixture route {}", uri.path()),
        }
    }
    /// Accounts stub + a provider token endpoint at `provider` + Alice's
    /// per-user connection.
    async fn fixture() -> (
        Fixture,
        Auth,
        ConnectionRecord,
        Arc<Provider>,
        String,
        tokio::task::JoinHandle<()>,
    ) {
        fixture_where(|_| {}).await
    }
    async fn fixture_where(
        change: impl FnOnce(&mut crate::state::Config),
    ) -> (
        Fixture,
        Auth,
        ConnectionRecord,
        Arc<Provider>,
        String,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let provider = Arc::new(Provider::default());
        let router = Router::new().fallback(request).with_state(provider.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let allowed = origin.clone();
        let f = fixture_with(move |config| {
            config.upstream_origins.insert(allowed);
            change(config);
        })
        .await;
        f.carbon("Alice", "c:alice");
        let a = f.auth("Alice").await;
        let c = ConnectionRecord {
            id: "connection".into(),
            name: "fixture".into(),
            owner_uuid: "Alice".into(),
            transport: "http".into(),
            url: Some("https://mcp.example/mcp".into()),
            auth_mode: "per-user".into(),
            visibility: "invited".into(),
            created_at: now(),
            updated_at: now(),
            version: 1,
            ..Default::default()
        };
        f.app
            .store
            .put(
                "connection",
                &c.id,
                ENV,
                "Alice",
                "Alice",
                Some(&c.name),
                &c,
                None,
            )
            .unwrap();
        (f, a, c, provider, origin, task)
    }
    fn attempt(
        app: &App,
        a: &Auth,
        c: &ConnectionRecord,
        origin: &str,
        state: &str,
        require_iss: bool,
    ) -> (HeaderMap, OAuthQuery) {
        let key = hash(state);
        let attempt = Attempt {
            key: key.clone(),
            connection_id: c.id.clone(),
            account_uuid: a.uuid().into(),
            created_at: now(),
            verifier: "verifier".into(),
            client: Client::public("fixture".into()),
            token_url: format!("{origin}/provider/token"),
            issuer: "https://issuer.example".into(),
            require_iss,
            resource: "https://mcp.example/mcp".into(),
            authorization_url: "https://issuer.example/authorize".into(),
            expires_at: now() + 600,
            cookie: "nonce".into(),
            account_epoch: epoch(app, c, a.uuid()).unwrap(),
            other: Map::new(),
        };
        app.store
            .put(
                "oauth_attempt",
                &key,
                ENV,
                &c.owner_uuid,
                a.uuid(),
                None,
                &attempt,
                None,
            )
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("connect_oauth_{}=nonce", &key[..16])
                .parse()
                .unwrap(),
        );
        (
            headers,
            OAuthQuery {
                state: state.into(),
                code: Some(format!("account-{state}")),
                error: None,
                iss: Some(attempt.issuer),
            },
        )
    }
    #[tokio::test]
    async fn sign_ins_that_nobody_finished_are_swept_up() {
        let (f, a, c, _, origin, server) = fixture().await;
        for state in ["finished-late", "still-open"] {
            attempt(&f.app, &a, &c, &origin, state, false);
        }
        f.app
            .store
            .update::<Attempt>("oauth_attempt", &hash("finished-late"), |attempt| {
                attempt.expires_at = now();
                true
            })
            .unwrap();
        sweep(&f.app).unwrap();
        let left = f.app.store.list::<Attempt>("oauth_attempt", None).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].key, hash("still-open"));
        server.abort();
    }
    /// What Alice and her Silicon, which only uses the connection, see of its sign-in.
    async fn sees(f: &Fixture, again: bool) {
        let status = if again {
            "authentication_required"
        } else {
            "ready"
        };
        for (who, manages) in [("Alice", true), ("Scout", false)] {
            let (_, body) = f
                .as_(who, "GET", "/api/v1/connections/connection", None)
                .await;
            let data = &body["data"];
            assert_eq!(data["status"], status, "{who}: {body}");
            assert_eq!(data["account"]["sign_in_again"], again, "{who}: {body}");
            assert_eq!(data["account"]["connected"], true, "{who}: {body}");
            assert_eq!(data["account"]["account"]["id"], "c:alice", "{who}: {body}");
            assert_eq!(data["can_manage"], manages, "{who}: {body}");
        }
    }
    #[tokio::test]
    async fn a_sign_in_that_stopped_working_says_so_until_somebody_signs_in_again() {
        let (f, a, mut c, provider, origin, server) = fixture().await;
        f.silicon("Scout", "si:scout", "Alice");
        c.auth_mode = "shared".into();
        c.visibility = "circle".into();
        c.save(&f.app, None).unwrap();
        let key = connections::credential_key(&c.id, a.uuid());
        let saved = |expires_at: i64, refresh_token: Option<&str>| {
            let grant = ProviderGrant {
                connection_id: c.id.clone(),
                owner_uuid: a.uuid().into(),
                connected_by: None,
                label: "Alice".into(),
                kind: "oauth".into(),
                secret: "saved-token".into(),
                header_name: None,
                oauth: Some(
                    json!({"token_url":format!("{origin}/provider/token"),"client":{"client_id":"fixture"},
                    "resource":"https://mcp.example/mcp","refresh_token":refresh_token,"expires_at":expires_at}),
                ),
                other: Map::new(),
            };
            f.app
                .store
                .put(
                    "credential",
                    &key,
                    ENV,
                    "Alice",
                    "Alice",
                    None,
                    &grant,
                    None,
                )
                .unwrap();
        };
        let renewal = || {
            let (app, c, a) = (f.app.clone(), c.clone(), a.clone());
            tokio::spawn(async move { execution_grant(&app, &c, &a).await })
        };

        saved(now() + 3600, None);
        sees(&f, false).await;
        // Expired, and nothing to renew it with.
        saved(0, None);
        sees(&f, true).await;
        let refused = renewal().await.unwrap().err().unwrap();
        assert_eq!(refused.1.code, "provider_reconnect_required");

        // It can be renewed, and while that runs nobody is told to sign in again.
        for refuses in [false, true] {
            saved(0, Some("refresh"));
            sees(&f, false).await;
            provider.refuses.store(refuses, Ordering::SeqCst);
            let running = renewal();
            provider.renewing.notified().await;
            let grant = f.app.store.get::<ProviderGrant>("credential", &key);
            let oauth = grant.unwrap().unwrap().oauth.unwrap();
            assert_eq!(oauth["refresh_uncertain"], true);
            sees(&f, false).await;
            provider.answer.notify_one();
            assert_eq!(running.await.unwrap().is_err(), refuses);
            sees(&f, refuses).await;
        }
        let refused = renewal().await.unwrap().err().unwrap();
        assert_eq!(refused.1.code, "provider_reconnect_required");

        // The refused one stays that way until somebody signs in again.
        let (headers, query) = attempt(&f.app, &a, &c, &origin, "again", true);
        callback(State(f.app.clone()), headers, Ok(Query(query)))
            .await
            .unwrap();
        sees(&f, false).await;
        assert_eq!(renewal().await.unwrap().unwrap().secret, "account-again");
        server.abort();
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
    async fn postgres_copies_renew_a_sign_in_once() {
        use crate::copies_tests::soon;
        let _alone = crate::copies_tests::alone().await;
        let (f, a, c, provider, origin, server) =
            fixture_where(crate::copies_tests::on_postgres).await;
        let other = App::new((*f.app.config).clone()).unwrap();
        let key = connections::credential_key(&c.id, a.uuid());
        let expire = || {
            let grant = ProviderGrant {
                connection_id: c.id.clone(),
                owner_uuid: a.uuid().into(),
                connected_by: None,
                label: "Alice".into(),
                kind: "oauth".into(),
                secret: "expired-token".into(),
                header_name: None,
                oauth: Some(
                    json!({"token_url":format!("{origin}/provider/token"),"client":{"client_id":"fixture"},
                    "resource":"https://mcp.example/mcp","refresh_token":"works-once","expires_at":0}),
                ),
                other: Map::new(),
            };
            f.app
                .store
                .put(
                    "credential",
                    &key,
                    ENV,
                    "Alice",
                    "Alice",
                    None,
                    &grant,
                    None,
                )
                .unwrap();
        };
        let renewal = |app: &App| {
            let (app, c, a) = (app.clone(), c.clone(), a.clone());
            tokio::spawn(async move { execution_grant(&app, &c, &a).await })
        };
        let asked = || provider.exchanges.load(Ordering::SeqCst);

        // Both copies need it at the same moment.
        expire();
        let both = [renewal(&f.app), renewal(&other)];
        soon("the provider is asked", provider.renewing.notified()).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(asked(), 1);
        for app in [&f.app, &other] {
            let status = connections::account_status(app, &c, &a.account).unwrap();
            assert!(status.connected && !status.sign_in_again);
        }
        provider.answer.notify_one();
        for call in both {
            assert_eq!(
                soon("the call", call).await.unwrap().unwrap().secret,
                "renewed-1"
            );
        }
        assert_eq!(asked(), 1);

        // The call that needed it ends early. The renewal does not, and stopping waits for it.
        expire();
        let call = renewal(&f.app);
        soon("the provider is asked", provider.renewing.notified()).await;
        call.abort();
        f.app.tasks.close();
        assert!(
            tokio::time::timeout(Duration::from_millis(200), f.app.tasks.wait())
                .await
                .is_err()
        );
        provider.answer.notify_one();
        soon("the renewal ends", f.app.tasks.wait()).await;
        assert_eq!(grant(&other, &key).unwrap().secret, "renewed-2");
        assert_eq!(asked(), 2);

        // Its copy loses every database connection, and with them the lock, meanwhile.
        expire();
        let first = renewal(&f.app);
        soon("the provider is asked", provider.renewing.notified()).await;
        crate::copies_tests::cut_connections();
        let second = renewal(&other);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(asked(), 3);
        provider.answer.notify_one();
        for call in [first, second] {
            assert_eq!(
                soon("the call", call).await.unwrap().unwrap().secret,
                "renewed-3"
            );
        }
        assert_eq!(asked(), 3);
        server.abort();
    }
    #[test]
    fn a_renewal_that_never_ended_and_one_of_an_earlier_version_need_a_new_sign_in() {
        let with = |oauth: Value| ProviderGrant {
            kind: "oauth".into(),
            oauth: Some(oauth),
            ..serde_json::from_value(json!({"connection_id":"c","label":"","kind":"","secret":""}))
                .unwrap()
        };
        let mark = |at: Value| {
            with(
                json!({"expires_at":0,"refresh_token":"r","refresh_uncertain":true,"refresh_started_at":at}),
            )
        };
        assert!(stopped_working(&mark(json!(now()))).is_none());
        assert!(!usable(&mark(json!(now())), 0).unwrap());
        assert!(stopped_working(&mark(json!(now() - RENEWAL_SECONDS))).is_some());
        assert!(stopped_working(&mark(Value::Null)).is_some());
    }
    #[tokio::test]
    async fn a_confidential_client_proves_itself_the_way_the_provider_reads_it() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let router = Router::new().fallback(async |headers: HeaderMap, body: String| {
            assert_eq!(headers[header::ACCEPT], "application/json");
            let auth = headers
                .get(header::AUTHORIZATION)
                .map(|v| v.to_str().unwrap());
            Json(json!([auth, body]))
        });
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let origin = url.trim_end_matches("/token").to_owned();
        let f = fixture_with(move |c| {
            c.upstream_origins.insert(origin);
        })
        .await;
        let sent = async |methods: Value| {
            let metadata = json!({"token_endpoint_auth_methods_supported":methods});
            Client::confidential("id".into(), Some("s&cret".into()), &metadata)
                .token(&f.app, &url, &[("code", "c")])
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        };
        let form = json!([null, "code=c&client_id=id&client_secret=s%26cret"]);
        assert_eq!(sent(Value::Null).await, form);
        assert_eq!(
            sent(json!(["client_secret_basic", "client_secret_post"])).await,
            form
        );
        // base64("id:s%26cret")
        assert_eq!(
            sent(json!(["client_secret_basic"])).await,
            json!(["Basic aWQ6cyUyNmNyZXQ=", "code=c&client_id=id"])
        );
        // GitHub's tokens name no expiry and come without a refresh token.
        assert!(expiry(&json!({}), false) > now() + 50 * 31_536_000);
        assert!(expiry(&json!({}), true) <= now() + 3600);
        task.abort();
    }
    #[test]
    fn issuer_identity_uses_exact_string_and_rejects_ambiguous_urls() {
        assert!(
            validate_issuer(
                "https://issuer.example",
                Some("https://issuer.example"),
                true
            )
            .is_ok()
        );
        for other in [
            "https://ISSUER.example",
            "https://issuer.example/",
            "https://issuer.example:443",
            "https://other.example",
        ] {
            assert!(validate_issuer("https://issuer.example", Some(other), false).is_err());
        }
        assert!(validate_issuer("https://issuer.example", None, false).is_ok());
        assert!(validate_issuer("https://issuer.example", None, true).is_err());
        for invalid in [
            "https://user@issuer.example",
            "https://issuer.example?x=1",
            "https://issuer.example/#part",
            "data:text/plain,issuer",
        ] {
            assert!(issuer_url(invalid).is_err());
        }
    }
    #[tokio::test]
    async fn missing_or_wrong_issuer_never_sends_code_or_verifier_to_token_endpoint() {
        let (f, a, c, provider, origin, task) = fixture().await;
        let app = f.app.clone();
        for (state, iss, error) in [
            ("missing", None, None),
            ("wrong", Some("https://wrong.example"), None),
            (
                "error",
                Some("https://wrong.example"),
                Some("access_denied"),
            ),
        ] {
            let (headers, mut q) = attempt(&app, &a, &c, &origin, state, true);
            q.iss = iss.map(str::to_owned);
            q.error = error.map(str::to_owned);
            assert_eq!(
                callback(State(app.clone()), headers, Ok(Query(q)))
                    .await
                    .unwrap_err()
                    .1
                    .code,
                "issuer_mismatch"
            );
        }
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
        assert!(
            app.store
                .get::<ProviderGrant>("credential", &connections::credential_key(&c.id, a.uuid()))
                .unwrap()
                .is_none()
        );
        // Older issuers which do not advertise response-iss support remain usable.
        let (headers, mut q) = attempt(&app, &a, &c, &origin, "legacy", false);
        q.iss = None;
        callback(State(app.clone()), headers, Ok(Query(q)))
            .await
            .unwrap();
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 1);
        task.abort();
    }
    #[tokio::test]
    async fn new_oauth_account_invalidates_work_and_prevents_older_attempt_replacement() {
        let (f, a, c, provider, origin, task) = fixture().await;
        let app = f.app.clone();
        let (old_headers, old) = attempt(&app, &a, &c, &origin, "old", true);
        let (new_headers, new) = attempt(&app, &a, &c, &origin, "new", true);
        let call = CallRecord {
            invocation: InvocationData {
                id: "call".into(),
                connection_id: c.id.clone(),
                connection_name: c.name.clone(),
                method: "tools/call".into(),
                tool_name: Some("mutate".into()),
                status: "running".into(),
                created_at: now(),
                ..Default::default()
            },
            caller_uuid: a.uuid().into(),
            execution_account_uuid: Some(a.uuid().into()),
            params: json!({"name":"mutate","arguments":{}}),
            timeout_ms: 30000,
            expires_at: now() + 30,
            connection_version: 1,
            fingerprint: "call".into(),
            ..Default::default()
        };
        crate::calls::save(&app, &call).unwrap();
        callback(State(app.clone()), new_headers, Ok(Query(new)))
            .await
            .unwrap();
        assert_eq!(epoch(&app, &c, a.uuid()).unwrap(), 1);
        assert!(
            crate::calls::over(&app, "call", Duration::ZERO)
                .await
                .unwrap()
        );
        let cancelled = app
            .store
            .get::<CallRecord>("call", "call")
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.invocation.status, "cancelled");
        assert!(cancelled.invocation.error.unwrap().outcome_unknown);
        assert_eq!(
            callback(State(app.clone()), old_headers, Ok(Query(old)))
                .await
                .unwrap_err()
                .1
                .code,
            "account_changed"
        );
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 1);
        assert_eq!(
            app.store
                .get::<ProviderGrant>("credential", &connections::credential_key(&c.id, a.uuid()))
                .unwrap()
                .unwrap()
                .secret,
            "account-new"
        );
        let stored = app
            .store
            .get::<ProviderGrant>("credential", &connections::credential_key(&c.id, a.uuid()))
            .unwrap()
            .unwrap();
        assert_eq!(stored.owner_uuid, "Alice");
        assert_eq!(stored.label, "c:alice");
        task.abort();
    }

    #[tokio::test]
    async fn refresh_waiting_for_the_credential_cannot_recreate_a_deleted_connection_grant() {
        let (f, a, c, provider, origin, server) = fixture().await;
        let app = f.app.clone();
        let key = connections::credential_key(&c.id, a.uuid());
        let grant = ProviderGrant {
            connection_id: c.id.clone(),
            owner_uuid: a.uuid().into(),
            connected_by: None,
            label: "Alice".into(),
            kind: "oauth".into(),
            secret: "expired-token".into(),
            header_name: None,
            oauth: Some(
                json!({"token_url":format!("{origin}/provider/token"),"client":{"client_id":"fixture"},
                "resource":"https://mcp.example/mcp","refresh_token":"rotating-refresh","expires_at":0}),
            ),
            other: Map::new(),
        };
        app.store
            .put(
                "credential",
                &key,
                ENV,
                "Alice",
                "Alice",
                None,
                &grant,
                None,
            )
            .unwrap();
        let guard = app.lock(&format!("credential:{key}")).await.unwrap();
        let task_app = app.clone();
        let task_c = c.clone();
        let task_a = a.clone();
        let mut task =
            tokio::spawn(async move { execution_grant(&task_app, &task_c, &task_a).await });
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut task)
                .await
                .is_err()
        );
        app.store.delete_connection(&c.id).unwrap();
        drop(guard);
        assert!(task.await.unwrap().is_err());
        assert!(
            app.store
                .get::<ProviderGrant>("credential", &key)
                .unwrap()
                .is_none()
        );
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
        server.abort();
    }
    #[derive(Clone)]
    struct Reply {
        status: u16,
        headers: Vec<(String, String)>,
        json: Value,
    }
    #[derive(Default)]
    struct Discovery {
        replies: std::sync::Mutex<BTreeMap<String, Reply>>,
        requests: std::sync::Mutex<Vec<String>>,
        registrations: std::sync::Mutex<Vec<Value>>,
    }
    impl Discovery {
        fn reply(&self, path: &str, status: u16, json: Value) {
            self.replies.lock().unwrap().insert(
                path.into(),
                Reply {
                    status,
                    headers: vec![],
                    json,
                },
            );
        }
        fn challenge(&self, value: &str) {
            self.replies.lock().unwrap().insert(
                "/mcp".into(),
                Reply {
                    status: 401,
                    headers: vec![("www-authenticate".into(), value.into())],
                    json: json!({}),
                },
            );
        }
    }
    async fn discovery_request(
        State(state): State<Arc<Discovery>>,
        uri: Uri,
        body: String,
    ) -> Response {
        state.requests.lock().unwrap().push(uri.path().into());
        if uri.path() == "/register" {
            state
                .registrations
                .lock()
                .unwrap()
                .push(serde_json::from_str(&body).unwrap());
        }
        let reply = state
            .replies
            .lock()
            .unwrap()
            .get(uri.path())
            .cloned()
            .unwrap_or(Reply {
                status: 404,
                headers: vec![],
                json: json!({"error":"not_found"}),
            });
        let mut response = (
            axum::http::StatusCode::from_u16(reply.status).unwrap(),
            Json(reply.json),
        )
            .into_response();
        for (name, value) in reply.headers {
            response.headers_mut().append(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        response
    }
    async fn discovery_fixture(
        app: &App,
        c: &ConnectionRecord,
    ) -> (App, Arc<Discovery>, String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Discovery::default());
        let router = Router::new()
            .fallback(discovery_request)
            .with_state(state.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut app = app.clone();
        let mut config = (*app.config).clone();
        config.upstream_origins.insert(origin.clone());
        config.public_url = "https://configured.connect.example".into();
        app.config = Arc::new(config);
        let mut c = c.clone();
        c.url = Some(format!("{origin}/mcp"));
        app.store
            .put(
                "connection",
                &c.id,
                ENV,
                &c.owner_uuid,
                &c.owner_uuid,
                Some(&c.name),
                &c,
                None,
            )
            .unwrap();
        (app, state, origin, task)
    }
    async fn authorize_fixture(app: &App, a: &Auth, configured: Option<&str>) -> Result<Attempt> {
        let response = authorize(
            State(app.clone()),
            Live(a.clone()),
            Path("connection".into()),
            Json(AuthorizeInput {
                client_id: configured.map(str::to_owned),
                client_secret: None,
                default_app: configured == Some(""),
            }),
        )
        .await?;
        let body: Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), 65536)
                .await
                .unwrap(),
        )
        .unwrap();
        Ok(app
            .store
            .get(
                "oauth_attempt",
                &hash(body["data"]["state"].as_str().unwrap()),
            )?
            .unwrap())
    }
    fn metadata(origin: &str, issuer: &str) -> Value {
        json!({"issuer":issuer,"authorization_endpoint":format!("{origin}/authorize"),"token_endpoint":format!("{origin}/token"),
            "code_challenge_methods_supported":["S256"],"authorization_response_iss_parameter_supported":true,
            "client_id_metadata_document_supported":true,"registration_endpoint":format!("{origin}/register")})
    }
    #[test]
    fn microsoft_sign_in_is_completed_and_nobody_elses() {
        let template = json!({"issuer":"https://login.microsoftonline.com/{tenantid}/v2.0"});
        let ours = "https://login.microsoftonline.com/organizations/v2.0";
        let mut metadata = template.clone();
        complete_microsoft(ours, &mut metadata);
        assert_eq!(metadata["issuer"], ours);
        assert_eq!(metadata["code_challenge_methods_supported"][0], "S256");
        let mut metadata = template.clone();
        complete_microsoft("https://login.example/organizations/v2.0", &mut metadata);
        assert_eq!(metadata, template);
    }
    #[test]
    fn staying_signed_in_is_asked_for_once_and_only_where_it_exists() {
        let offered = json!({"scopes_supported":["read","offline_access"]});
        assert_eq!(
            stay_signed_in("read".into(), &offered),
            "read offline_access"
        );
        assert_eq!(
            stay_signed_in("offline_access read".into(), &offered),
            "offline_access read"
        );
        assert_eq!(stay_signed_in("read".into(), &json!({})), "read");
    }
    #[test]
    fn challenge_parser_handles_multiple_schemes_quoted_commas_and_rejects_ambiguity() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::WWW_AUTHENTICATE,
            r#"Basic realm="ignore, this""#.parse().unwrap(),
        );
        headers.append(header::WWW_AUTHENTICATE, r#"bEaReR realm="a\"b", Resource_Metadata = "https://provider.example/meta?x=1,2", scope = "read write""#.parse().unwrap());
        assert_eq!(
            bearer_challenge(&headers).unwrap(),
            BearerChallenge {
                resource_metadata: Some("https://provider.example/meta?x=1,2".into()),
                scope: Some("read write".into())
            }
        );
        for invalid in [
            r#"Bearer scope="read", scope="write""#,
            r#"Bearer scope="read", Bearer scope="write""#,
            r#"Bearer scope="unterminated"#,
            r#"Bearer scope="read"trailing"#,
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::WWW_AUTHENTICATE, invalid.parse().unwrap());
            assert!(bearer_challenge(&headers).is_err(), "{invalid}");
        }
        let challenge = BearerChallenge {
            scope: Some("read".into()),
            resource_metadata: None,
        };
        assert_eq!(
            selected_scope(&challenge, &json!({"scopes_supported":["admin"]})).unwrap(),
            Some("read".into())
        );
        assert_eq!(
            selected_scope(
                &BearerChallenge::default(),
                &json!({"scopes_supported":["read","write"]})
            )
            .unwrap(),
            Some("read write".into())
        );
        assert_eq!(
            selected_scope(&BearerChallenge::default(), &json!({})).unwrap(),
            None
        );
    }
    #[tokio::test]
    async fn oidc_appended_discovery_and_root_resource_fallback_use_challenge_scope_and_cimd() {
        let (f, a, c, _provider, _origin, provider_server) = fixture().await;
        let (app, discovery, origin, server) = discovery_fixture(&f.app, &c).await;
        let issuer = format!("{origin}/tenant");
        discovery.challenge(r#"Basic realm="ignore, this", Bearer scope="read:one read:two""#);
        discovery.reply("/.well-known/oauth-protected-resource",200,json!({"resource":format!("{origin}/mcp"),"authorization_servers":[issuer],"scopes_supported":["admin"]}));
        discovery.reply(
            "/tenant/.well-known/openid-configuration",
            200,
            metadata(&origin, &issuer),
        );
        let attempt = authorize_fixture(&app, &a, None).await.unwrap();
        assert_eq!(attempt.issuer, issuer);
        assert_eq!(
            attempt.client.client_id,
            "https://configured.connect.example/oauth/client-metadata.json"
        );
        let url = url::Url::parse(&attempt.authorization_url).unwrap();
        let pairs: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs["scope"], "read:one read:two");
        assert_eq!(pairs["resource"], format!("{origin}/mcp"));
        assert_eq!(
            pairs["redirect_uri"],
            "https://configured.connect.example/oauth/callback"
        );
        assert_eq!(pairs["code_challenge_method"], "S256");
        assert_eq!(
            pairs["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(attempt.verifier.as_bytes()))
        );
        assert_eq!(
            *discovery.requests.lock().unwrap(),
            vec![
                "/mcp",
                "/.well-known/oauth-protected-resource/mcp",
                "/.well-known/oauth-protected-resource",
                "/.well-known/oauth-authorization-server/tenant",
                "/.well-known/openid-configuration/tenant",
                "/tenant/.well-known/openid-configuration"
            ]
        );
        assert!(discovery.registrations.lock().unwrap().is_empty());
        server.abort();
        provider_server.abort();
    }
    #[tokio::test]
    async fn an_own_oauth_app_stays_until_its_owner_goes_back_to_ours() {
        let (f, a, c, _provider, _origin, provider_server) = fixture().await;
        let (app, discovery, origin, server) = discovery_fixture(&f.app, &c).await;
        discovery.challenge("Bearer");
        discovery.reply(
            "/.well-known/oauth-authorization-server",
            200,
            metadata(&origin, &origin),
        );
        let own = |app: &App| {
            let c = app.store.get("connection", &c.id).unwrap().unwrap();
            connections::account_status(app, &c, &a.account)
                .unwrap()
                .own_app
        };
        for (given, used, kept) in [
            (Some("mine"), "mine", true),
            (None, "mine", true),
            (
                Some(""),
                "https://configured.connect.example/oauth/client-metadata.json",
                false,
            ),
        ] {
            let attempt = authorize_fixture(&app, &a, given).await.unwrap();
            assert_eq!((attempt.client.client_id.as_str(), own(&app)), (used, kept));
        }
        server.abort();
        provider_server.abort();
    }
    #[tokio::test]
    async fn providers_without_resource_metadata_and_with_a_closing_slash_still_connect() {
        let (f, a, c, _provider, _origin, provider_server) = fixture().await;
        let (app, discovery, origin, server) = discovery_fixture(&f.app, &c).await;
        discovery.challenge("Bearer realm=\"OAuth\"");
        discovery.reply(
            "/.well-known/oauth-authorization-server",
            200,
            metadata(&origin, &format!("{origin}/")),
        );
        let attempt = authorize_fixture(&app, &a, None).await.unwrap();
        // The exact name the provider uses for itself is what its answer must carry.
        assert_eq!(attempt.issuer, format!("{origin}/"));
        assert_eq!(attempt.resource, format!("{origin}/mcp"));
        server.abort();
        provider_server.abort();
    }
    #[tokio::test]
    async fn discovery_does_not_fallback_after_issuer_mismatch_or_redirect() {
        let (f, _a, c, _provider, _origin, provider_server) = fixture().await;
        let (app, discovery, origin, server) = discovery_fixture(&f.app, &c).await;
        let issuer = format!("{origin}/tenant");
        discovery.reply(
            "/.well-known/oauth-authorization-server/tenant",
            200,
            metadata(&origin, "https://wrong.example"),
        );
        discovery.reply(
            "/.well-known/openid-configuration/tenant",
            200,
            metadata(&origin, &issuer),
        );
        assert_eq!(
            authorization_metadata(&app, &issuer)
                .await
                .unwrap_err()
                .1
                .code,
            "issuer_mismatch"
        );
        assert_eq!(discovery.requests.lock().unwrap().len(), 1);
        discovery.replies.lock().unwrap().insert(
            "/.well-known/oauth-authorization-server/tenant".into(),
            Reply {
                status: 302,
                headers: vec![(
                    "location".into(),
                    format!("{origin}/.well-known/openid-configuration/tenant"),
                )],
                json: json!({}),
            },
        );
        assert_eq!(
            authorization_metadata(&app, &issuer)
                .await
                .unwrap_err()
                .1
                .code,
            "provider_oauth_rejected"
        );
        assert_eq!(discovery.requests.lock().unwrap().len(), 2);
        server.abort();
        provider_server.abort();
    }
    #[tokio::test]
    async fn registration_order_and_application_type_respect_configured_public_url() {
        let (f, _a, c, _provider, _origin, provider_server) = fixture().await;
        let (mut app, discovery, origin, server) = discovery_fixture(&f.app, &c).await;
        let metadata = metadata(&origin, &origin);
        discovery.reply(
            "/register",
            201,
            json!({"client_id":"dynamic-id","token_endpoint_auth_method":"none"}),
        );
        assert_eq!(
            client_identifier(&app, Some(Client::public("explicit-id".into())), &metadata)
                .await
                .unwrap()
                .client_id,
            "explicit-id"
        );
        assert_eq!(
            client_identifier(&app, None, &metadata)
                .await
                .unwrap()
                .client_id,
            "https://configured.connect.example/oauth/client-metadata.json"
        );
        assert!(discovery.registrations.lock().unwrap().is_empty());
        let mut config = (*app.config).clone();
        config.public_url = "http://127.0.0.1:4380".into();
        app.config = Arc::new(config);
        assert_eq!(
            client_identifier(&app, None, &metadata)
                .await
                .unwrap()
                .client_id,
            "dynamic-id"
        );
        assert_eq!(
            discovery.registrations.lock().unwrap()[0]["application_type"],
            "native"
        );
        assert_eq!(
            discovery.registrations.lock().unwrap()[0]["redirect_uris"],
            json!(["http://127.0.0.1:4380/oauth/callback"])
        );
        assert!(client_metadata(State(app.clone())).await.is_err());
        let mut config = (*app.config).clone();
        config.public_url = "https://configured.connect.example".into();
        app.config = Arc::new(config);
        let mut legacy = metadata.clone();
        legacy["client_id_metadata_document_supported"] = json!(false);
        assert_eq!(
            client_identifier(&app, None, &legacy)
                .await
                .unwrap()
                .client_id,
            "dynamic-id"
        );
        assert_eq!(
            discovery.registrations.lock().unwrap()[1]["application_type"],
            "web"
        );
        server.abort();
        provider_server.abort();
    }
    #[tokio::test]
    async fn client_metadata_route_is_public_and_never_uses_request_host() {
        use tower::ServiceExt;
        let (f, _a, c, _provider, _origin, provider_server) = fixture().await;
        let (app, _discovery, _origin, server) = discovery_fixture(&f.app, &c).await;
        let response = crate::router(app)
            .oneshot(
                axum::http::Request::builder()
                    .uri("/oauth/client-metadata.json")
                    .header("host", "attacker.example")
                    .header("x-forwarded-host", "attacker.example")
                    .header("x-forwarded-proto", "http")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=3600"
        );
        let data = axum::body::to_bytes(response.into_body(), 5120)
            .await
            .unwrap();
        let json: Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(
            json["client_id"],
            "https://configured.connect.example/oauth/client-metadata.json"
        );
        assert_eq!(
            json["redirect_uris"],
            json!(["https://configured.connect.example/oauth/callback"])
        );
        assert_eq!(json["token_endpoint_auth_method"], "none");
        assert_eq!(json["client_uri"], "http://127.0.0.1:4240");
        assert_eq!(json["logo_uri"], "http://127.0.0.1:4240/icon");
        assert!(json.get("client_secret").is_none());
        server.abort();
        provider_server.abort();
    }
}
