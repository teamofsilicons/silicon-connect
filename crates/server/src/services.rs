//! The services people connect by name: what may be done with them in plain words,
//! the OAuth apps that make them work for everybody, and who waits for one.
//!
//! `catalog/services.json` holds the services we ship. What an admin changes or adds
//! is a `service` record on top of it. An OAuth app (`oauth_app`) belongs to a
//! provider's issuer, so one Google app covers every Google service. It is only ever
//! used for a connection to the exact address of a service that names that issuer:
//! otherwise any MCP that claims to sign in with Google would receive its tokens.
use crate::{
    accounts::{self, AccountRow},
    auth::{self, Auth, Live},
    connections::{self as con, ConnectionRecord},
    directory,
    error::{Error, Result},
    state::{App, hash, id, now},
    store::ENV,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use silicon_connect_core::{
    ConnectionInput, Permission, Service, ServiceConnectInput, ServiceConnected,
    ServiceRequestInput, ServiceStatus,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// A permission in a list of tool names: `group:read`.
pub const GROUP: &str = "group:";
/// The permission for tools that no other permission of the service covers.
const OTHER: &str = "other";
const MAX_WAITING: usize = 20;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    /// Where an admin creates the OAuth app.
    pub url: String,
    #[serde(default)]
    pub steps: Vec<String>,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub source_url: Option<String>,
    /// Its official MCP server. `None`: there is none that we can use yet. A `*` is the
    /// customer's part: each of them has their own server and registers their own OAuth app.
    #[serde(default)]
    pub url: Option<String>,
    /// `oauth` or `none`.
    pub auth: String,
    /// The provider takes only OAuth apps that were registered by hand.
    #[serde(default)]
    pub needs_app: bool,
    #[serde(default)]
    pub issuer: Option<String>,
    #[serde(default)]
    pub setup: Option<Setup>,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Known tools that fit no permission.
    #[serde(default)]
    pub ungrouped: Vec<String>,
    /// Always asked for, next to what the permissions need (`offline_access`).
    #[serde(default)]
    pub scopes: Vec<String>,
    /// For admins only.
    #[serde(default)]
    pub note: String,
}
impl Definition {
    pub fn own_server(&self) -> bool {
        self.url.as_deref().is_some_and(|url| url.contains('*'))
    }
    /// Whether `address` is a server of this service.
    fn at(&self, address: Option<&str>) -> bool {
        let (Some(url), Some(address)) = (self.url.as_deref(), address) else {
            return false;
        };
        let Some((start, end)) = url.split_once('*') else {
            return url == address;
        };
        // Only plain path segments, so it cannot lead to another place on that host.
        let plain = |part: &str| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        address
            .strip_prefix(start)
            .and_then(|rest| rest.strip_suffix(end))
            .is_some_and(|own| own.split('/').all(plain))
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct ServiceRecord {
    slug: String,
    /// Replaces what we ship. `None`: only `live` was decided.
    definition: Option<Definition>,
    live: Option<bool>,
    /// Somebody asked for it by name and no admin has looked at it yet.
    #[serde(default)]
    suggested: bool,
    updated_at: i64,
    updated_by: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct OAuthApp {
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    updated_at: i64,
    updated_by: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Wanted {
    service: String,
    account_uuid: String,
    note: String,
    /// `waiting`, `added` or `declined`.
    status: String,
    created_at: i64,
    #[serde(default)]
    notification_id: String,
}
/// A service as it is offered now.
pub struct Offer {
    pub def: Definition,
    live: bool,
    suggested: bool,
    builtin: bool,
    updated: Option<(i64, String)>,
}

pub static BUILTIN: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../catalog/services.json")).expect("services.json is valid")
});

fn offer(shipped: Option<&Definition>, record: Option<ServiceRecord>) -> Option<Offer> {
    let record = record.unwrap_or_default();
    let def = record.definition.or_else(|| shipped.cloned())?;
    Some(Offer {
        live: record
            .live
            .unwrap_or(def.url.is_some() && !def.needs_app && shipped.is_some()),
        suggested: record.suggested,
        builtin: shipped.is_some(),
        updated: (record.updated_at > 0).then_some((record.updated_at, record.updated_by)),
        def,
    })
}
fn all(app: &App) -> Result<Vec<Offer>> {
    let mut records: BTreeMap<String, ServiceRecord> = app
        .store
        .list::<ServiceRecord>("service", Some(ENV))?
        .into_iter()
        .map(|r| (r.slug.clone(), r))
        .collect();
    let mut out: Vec<Offer> = BUILTIN
        .iter()
        .filter_map(|def| offer(Some(def), records.remove(&def.slug)))
        .collect();
    out.extend(records.into_values().filter_map(|r| offer(None, Some(r))));
    Ok(out)
}
pub fn find(app: &App, slug: &str) -> Result<Option<Offer>> {
    Ok(offer(
        BUILTIN.iter().find(|def| def.slug == slug),
        app.store.get::<ServiceRecord>("service", slug)?,
    ))
}
/// The service `c` connects: the one it was made for, or the one at its address.
pub fn of(app: &App, c: &ConnectionRecord) -> Result<Option<Offer>> {
    if c.host_id.is_some() || c.url.is_none() {
        return Ok(None);
    }
    if let Some(slug) = &c.service
        && let Some(offer) = find(app, slug)?
        && offer.def.at(c.url.as_deref())
    {
        return Ok(Some(offer));
    }
    Ok(all(app)?
        .into_iter()
        .find(|offer| offer.def.at(c.url.as_deref())))
}
fn issuer_key(issuer: &str) -> &str {
    issuer.trim_end_matches('/')
}
/// Our OAuth app at `issuer`, for a connection to a service that signs in there.
pub fn shared_app(
    app: &App,
    c: &ConnectionRecord,
    issuer: &str,
) -> Result<Option<(String, Option<String>)>> {
    let issuer = issuer_key(issuer);
    if !of(app, c)?.is_some_and(|offer| offer.def.issuer.as_deref().map(issuer_key) == Some(issuer))
    {
        return Ok(None);
    }
    Ok(app
        .store
        .get::<OAuthApp>("oauth_app", issuer)?
        .map(|a| (a.client_id, a.client_secret)))
}
/// The access to ask the provider for, when the service says what its permissions need.
pub fn scopes(app: &App, c: &ConnectionRecord) -> Result<Option<String>> {
    let Some(offer) = of(app, c)? else {
        return Ok(None);
    };
    if offer.def.permissions.iter().all(|p| p.scopes.is_empty()) {
        return Ok(None);
    }
    let all: BTreeSet<&str> = offer
        .def
        .permissions
        .iter()
        .flat_map(|p| &p.scopes)
        .chain(&offer.def.scopes)
        .map(String::as_str)
        .collect();
    Ok(Some(all.into_iter().collect::<Vec<_>>().join(" ")))
}
fn has_app(app: &App, def: &Definition) -> Result<bool> {
    Ok(match def.issuer.as_deref() {
        _ if !def.needs_app => true,
        Some(issuer) => app
            .store
            .get::<OAuthApp>("oauth_app", issuer_key(issuer))?
            .is_some(),
        None => false,
    })
}
fn ready(app: &App, offer: &Offer) -> Result<bool> {
    Ok(offer.live
        && offer.def.url.is_some()
        && !offer.def.own_server()
        && has_app(app, &offer.def)?)
}

/// The permissions of `c`, with "Everything else" when some of its tools fit none.
pub fn permissions(app: &App, c: &ConnectionRecord, offer: &Offer) -> Result<Vec<Permission>> {
    let mut out = offer.def.permissions.clone();
    if out.is_empty() {
        return Ok(out);
    }
    let grouped: BTreeSet<&String> = out.iter().flat_map(|p| &p.tools).collect();
    let known = con::known_tools(app, &c.id)?;
    let rest: BTreeSet<String> = known
        .iter()
        .map(|t| &t.name)
        .chain(&offer.def.ungrouped)
        .filter(|name| !grouped.contains(name))
        .cloned()
        .collect();
    if !rest.is_empty() {
        out.push(other(rest.into_iter().collect()));
    }
    Ok(out)
}
pub fn other(tools: Vec<String>) -> Permission {
    Permission {
        id: OTHER.into(),
        name: "Everything else".into(),
        description: "Tools that fit none of the others".into(),
        tools,
        scopes: vec![],
    }
}
/// The tools `names` stand for: `group:{id}` is every tool its permission covers now.
pub fn expand(app: &App, c: &ConnectionRecord, names: Vec<String>) -> Result<BTreeSet<String>> {
    let (groups, mut tools): (Vec<String>, BTreeSet<String>) = {
        let (groups, tools): (Vec<_>, Vec<_>) =
            names.into_iter().partition(|name| name.starts_with(GROUP));
        (groups, tools.into_iter().collect())
    };
    if !groups.is_empty()
        && let Some(offer) = of(app, c)?
    {
        for permission in permissions(app, c, &offer)? {
            if groups.iter().any(|g| g[GROUP.len()..] == permission.id) {
                tools.extend(permission.tools);
            }
        }
    }
    Ok(tools)
}
/// Refuse a permission that the connection's service does not have.
pub fn check_names(app: &App, c: &ConnectionRecord, names: &[String]) -> Result<()> {
    if !names.iter().any(|name| name.starts_with(GROUP)) {
        return Ok(());
    }
    let known = match of(app, c)? {
        Some(offer) => permissions(app, c, &offer)?,
        None => vec![],
    };
    match names
        .iter()
        .filter_map(|name| name.strip_prefix(GROUP))
        .find(|id| !known.iter().any(|p| p.id == *id))
    {
        None => Ok(()),
        Some(id) => Err(unknown_permission(&c.name, id, &known)),
    }
}
pub fn unknown_permission(name: &str, id: &str, known: &[Permission]) -> Error {
    let ids: Vec<_> = known.iter().map(|p| p.id.as_str()).collect();
    Error::bad(format!(
        "{name} has no permission named {id}. It has: {}.",
        if ids.is_empty() {
            "none, only single tools".into()
        } else {
            ids.join(", ")
        }
    ))
}

fn view(app: &App, offer: Offer, waits: &BTreeSet<String>) -> Result<Service> {
    let ready = ready(app, &offer)?;
    let (address, steps) = if offer.def.own_server() {
        let steps = offer.def.setup.map(|s| s.steps).unwrap_or_default();
        (offer.def.url.clone(), steps)
    } else {
        (None, vec![])
    };
    Ok(Service {
        ready,
        address,
        steps,
        own_app: offer.def.url.is_some() && offer.def.auth == "oauth",
        requested: waits.contains(&offer.def.slug),
        slug: offer.def.slug,
        name: offer.def.name,
        description: offer.def.description,
        category: offer.def.category,
        source_url: offer.def.source_url,
        permissions: offer.def.permissions,
    })
}
async fn caller(app: &App, headers: &HeaderMap) -> Result<Option<Auth>> {
    match auth::bearer(headers) {
        Some(_) => auth::authenticate(app, headers, false).await.map(Some),
        None => Ok(None),
    }
}
fn waits_for(app: &App, who: Option<&Auth>) -> Result<BTreeSet<String>> {
    let Some(a) = who else {
        return Ok(BTreeSet::new());
    };
    Ok(app
        .store
        .list::<Wanted>("service_want", Some(ENV))?
        .into_iter()
        .filter(|w| w.account_uuid == a.uuid() && w.status == "waiting")
        .map(|w| w.service)
        .collect())
}
/// Every service. A name that somebody only asked for shows to whoever asked.
pub async fn list(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let who = caller(&app, &headers).await?;
    let waits = waits_for(&app, who.as_ref())?;
    let mut out = Vec::new();
    for offer in all(&app)? {
        if !offer.suggested || waits.contains(&offer.def.slug) {
            out.push(view(&app, offer, &waits)?);
        }
    }
    Ok(Json(json!({"data": out})))
}
pub async fn get(
    State(app): State<App>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<Value>> {
    let who = caller(&app, &headers).await?;
    let waits = waits_for(&app, who.as_ref())?;
    let offer = visible(&app, &slug, &waits)?;
    Ok(Json(json!({"data": view(&app, offer, &waits)?})))
}
fn visible(app: &App, slug: &str, waits: &BTreeSet<String>) -> Result<Offer> {
    find(app, slug)?
        .filter(|offer| !offer.suggested || waits.contains(slug))
        .ok_or_else(|| unknown(slug))
}
pub fn unknown(slug: &str) -> Error {
    Error::new(
        404,
        "unknown_service",
        format!("Silicon Connect has no service named {slug}."),
        "List them with silicon-connect service ls, or ask for a new one: silicon-connect service request.",
    )
}
/// `owner`'s own connections of a service, oldest first.
pub fn connections_of(app: &App, owner: &str, slug: &str) -> Result<Vec<ConnectionRecord>> {
    let mut out = Vec::new();
    for c in app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?
        .into_iter()
        .rev()
    {
        if c.owner_uuid == owner && of(app, &c)?.is_some_and(|offer| offer.def.slug == slug) {
            out.push(c);
        }
    }
    Ok(out)
}
/// Connect a service in one step: make the connection, or take the one that is
/// there, and start its sign-in.
pub async fn connect(
    State(app): State<App>,
    Live(a): Live,
    Path(slug): Path<String>,
    Json(input): Json<ServiceConnectInput>,
) -> Result<Json<Value>> {
    let offer = visible(&app, &slug, &waits_for(&app, Some(&a))?)?;
    let own = input
        .client_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());
    let own_server = offer.def.own_server();
    if own_server && !(own && offer.def.at(input.url.as_deref())) {
        return Err(Error::new(
            400,
            "own_server_needed",
            format!(
                "Every {} customer has their own server. Send its address and your own OAuth app there.",
                offer.def.name
            ),
            &format!(
                "The address looks like {}. See where to find both with silicon-connect service show {slug}, then: silicon-connect service connect {slug} --client-id CLIENT_ID --address ADDRESS.",
                offer.def.url.as_deref().unwrap_or_default()
            ),
        ));
    }
    if !own_server && input.url.is_some() {
        return Err(Error::bad(format!(
            "{} has one address for everybody. Leave url out.",
            offer.def.name
        )));
    }
    // An admin tries a service before everybody gets it.
    let tries = app.config.admins.contains(a.uuid()) && has_app(&app, &offer.def)?;
    let url = match input.url.or_else(|| offer.def.url.clone()) {
        Some(url) if own || tries || ready(&app, &offer)? => url,
        _ => {
            return Err(Error::new(
                409,
                "service_not_ready",
                format!("{} cannot be connected yet.", offer.def.name),
                &format!(
                    "Ask for it and get a Ting when it is ready: silicon-connect service request {slug}."
                ),
            ));
        }
    };
    let owner = input.owner.clone().unwrap_or_else(|| a.uuid().into());
    let _guard = app.lock(&format!("service:{owner}")).await?;
    let mine = connections_of(&app, &owner, &slug)?;
    let chosen = mine
        .into_iter()
        .find(|c| !input.another && (!own_server || c.url.as_ref() == Some(&url)));
    let (c, access, fresh) = match chosen {
        Some(c) => {
            let (c, access) = con::resolve(&app, &a.account, &c.id, true).await?;
            (c, access, false)
        }
        None => {
            let taken: BTreeSet<String> = app
                .store
                .list::<ConnectionRecord>("connection", Some(ENV))?
                .into_iter()
                .filter(|c| c.owner_uuid == owner)
                .map(|c| c.name)
                .collect();
            let name = std::iter::once(slug.clone())
                .chain((2..).map(|n| format!("{slug}-{n}")))
                .find(|name| !taken.contains(name))
                .ok_or_else(Error::internal)?;
            let (c, access) = con::make(
                &app,
                &a,
                ConnectionInput {
                    name,
                    description: offer.def.description.clone(),
                    transport: "http".into(),
                    url: Some(url),
                    auth_mode: if offer.def.auth == "none" {
                        "none"
                    } else {
                        "shared"
                    }
                    .into(),
                    owner: input.owner,
                    ..Default::default()
                },
                Some(slug),
            )
            .await?;
            (c, access, true)
        }
    };
    // A sign-in that stopped working is like a missing one: the same connection signs in again.
    let account = con::account_status(&app, &c, &a.account)?;
    let authorization_url = if account.connected && !account.sign_in_again && !own {
        None
    } else {
        let input = crate::oauth::AuthorizeInput {
            client_id: input.client_id,
            client_secret: input.client_secret,
            default_app: false,
        };
        match crate::oauth::begin(&app, &a, c.clone(), access, input).await {
            Ok((url, _)) => Some(url),
            Err(error) => {
                // Nothing was signed in: leave no empty connection behind.
                if fresh {
                    app.store.delete_connection(&c.id)?;
                }
                return Err(error);
            }
        }
    };
    let data = ServiceConnected {
        connection: con::view(&app, c, access, &a.account)?,
        authorization_url,
    };
    crate::ting::ensure(&app, a);
    Ok(Json(json!({"data": data})))
}

#[derive(Deserialize, Default)]
pub struct From {
    pub from: Option<String>,
}
/// Whose service a request is about. Every Silicon can ask everybody; a Carbon asks
/// its own Silicons.
pub async fn asked(app: &App, a: &Auth, from: Option<&str>) -> Result<AccountRow> {
    let owner = match from.map(str::trim).filter(|s| !s.is_empty()) {
        Some(input) => accounts::resolve(app, a.uuid(), input).await?,
        None => match &a.account.custodian_uuid {
            Some(custodian) => accounts::resolve(app, a.uuid(), custodian).await?,
            None => {
                return Err(Error::bad(
                    "Say whose service it is: from is a c: or si: id, such as c:ada.",
                ));
            }
        },
    };
    if owner.uuid == a.uuid() {
        return Err(Error::bad(
            "This is your own account. Connect the service and use it.",
        ));
    }
    if !a.account.is_silicon() && !accounts::same_circle(app, &a.account, &owner).await {
        return Err(Error::new(
            403,
            "silicons_only",
            "Only Silicons can ask somebody else for their services.",
            "Ask them to give you access to their connection instead.",
        ));
    }
    if owner.status == "deleted" {
        return Err(accounts::unknown_account(from.unwrap_or_default()));
    }
    Ok(owner)
}
pub async fn status(
    State(app): State<App>,
    a: Auth,
    Path(slug): Path<String>,
    Query(query): Query<From>,
) -> Result<Json<Value>> {
    let offer = visible(&app, &slug, &waits_for(&app, Some(&a))?)?;
    let owner = asked(&app, &a, query.from.as_deref()).await?;
    let mut out = ServiceStatus {
        service: offer.def.slug,
        from: owner.reference(),
        request_id: crate::requests::waiting(&app, a.uuid(), &owner.uuid, &slug)?.map(|r| r.id),
        ..Default::default()
    };
    for c in connections_of(&app, &owner.uuid, &slug)? {
        if c.auth_mode == "per-user" {
            continue;
        }
        out.connected |= con::account_status(&app, &c, &owner)?.connected;
        if out.connection_id.is_none()
            && let Some(access) = con::access(&app, &c, &a.account).await?
        {
            out.allowed_tools =
                con::scope(&app, &c, &a.account, access)?.map(|tools| tools.into_iter().collect());
            out.connection_id = Some(c.id);
        }
    }
    Ok(Json(json!({"data": out})))
}

fn wanted_key(slug: &str, account: &str) -> String {
    hash(&json!([slug, account]).to_string())
}
fn slug_of(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(40);
    slug.trim_end_matches('-').into()
}
fn save(app: &App, record: &ServiceRecord) -> Result<()> {
    app.store
        .put("service", &record.slug, ENV, "", "", None, record, None)
}
/// Ask for a service that cannot be connected yet.
pub async fn want(
    State(app): State<App>,
    Live(a): Live,
    Json(input): Json<ServiceRequestInput>,
) -> Result<Json<Value>> {
    let _guard = app.lock("services").await?;
    let mut waits = waits_for(&app, Some(&a))?;
    let name = input.name.as_deref().unwrap_or_default().trim().to_owned();
    let note = directory::message(&input.note)?;
    let slug = match input.service {
        Some(slug) => visible(&app, &slug, &waits)?.def.slug,
        None => {
            let slug = slug_of(&name);
            if slug.is_empty() || name.len() > 60 || name.chars().any(char::is_control) {
                return Err(Error::bad("Name the service in 1–60 characters."));
            }
            all(&app)?
                .into_iter()
                .find(|o| o.def.slug == slug || o.def.name.eq_ignore_ascii_case(&name))
                .map_or(slug, |o| o.def.slug)
        }
    };
    let existing = find(&app, &slug)?;
    if let Some(offer) = &existing
        && (offer.def.own_server() || ready(&app, offer)?)
    {
        return Err(Error::new(
            409,
            "service_ready",
            format!("{} is ready. You can connect it now.", offer.def.name),
            &format!("Connect it: silicon-connect service connect {slug}."),
        ));
    }
    if !waits.contains(&slug) && waits.len() >= MAX_WAITING {
        return Err(Error::bad(format!(
            "You already wait for {MAX_WAITING} services. Withdraw one first."
        )));
    }
    if existing.is_none() {
        save(
            &app,
            &ServiceRecord {
                slug: slug.clone(),
                definition: Some(Definition {
                    slug: slug.clone(),
                    name,
                    category: "Other".into(),
                    auth: "oauth".into(),
                    ..Default::default()
                }),
                live: Some(false),
                suggested: true,
                updated_at: now(),
                updated_by: a.uuid().into(),
            },
        )?;
    }
    let wanted = Wanted {
        service: slug.clone(),
        account_uuid: a.uuid().into(),
        note,
        status: "waiting".into(),
        created_at: now(),
        notification_id: String::new(),
    };
    app.store.put(
        "service_want",
        &wanted_key(&slug, a.uuid()),
        ENV,
        a.uuid(),
        a.uuid(),
        None,
        &wanted,
        None,
    )?;
    waits.insert(slug.clone());
    let data = view(&app, visible(&app, &slug, &waits)?, &waits)?;
    crate::ting::ensure(&app, a);
    Ok(Json(json!({"data": data})))
}
pub async fn unwant(
    State(app): State<App>,
    Live(a): Live,
    Path(slug): Path<String>,
) -> Result<Json<Value>> {
    app.store
        .delete("service_want", &wanted_key(&slug, a.uuid()))?;
    Ok(Json(json!({"data": {"deleted": true}})))
}

// ---- Admins -----------------------------------------------------------------

pub fn admin(app: &App, a: &Auth) -> Result<()> {
    if app.config.admins.contains(a.uuid()) {
        return Ok(());
    }
    Err(Error::new(
        403,
        "admins_only",
        "Only the people who run Silicon Connect can do this.",
        "Sign in with an account that runs Silicon Connect.",
    ))
}
fn admin_view(
    app: &App,
    a: &Auth,
    offer: Offer,
    wanted: &[Wanted],
    connections: &[ConnectionRecord],
) -> Result<Value> {
    let mut waiting: Vec<_> = wanted
        .iter()
        .filter(|w| w.service == offer.def.slug && w.status == "waiting")
        .collect();
    waiting.sort_by_key(|w| w.created_at);
    let mut count = 0;
    let mut seen = BTreeSet::new();
    for c in connections {
        if offer.def.at(c.url.as_deref()) {
            count += 1;
            // Only what this admin connected: other people's tool names are theirs.
            if c.owner_uuid == a.uuid() {
                seen.extend(con::known_tools(app, &c.id)?.into_iter().map(|t| t.name));
            }
        }
    }
    let mut value = serde_json::to_value(&offer.def)?;
    value["ready"] = json!(ready(app, &offer)?);
    value["live"] = json!(offer.live);
    value["has_app"] = json!(has_app(app, &offer.def)?);
    value["builtin"] = json!(offer.builtin);
    value["suggested"] = json!(offer.suggested);
    value["connections"] = json!(count);
    value["seen_tools"] = json!(seen);
    value["waiting"] = json!(waiting.len());
    value["waiting_for"] = json!(waiting.iter().take(100).map(|w| json!({"account": accounts::reference(app, &w.account_uuid), "note": w.note, "created_at": w.created_at})).collect::<Vec<_>>());
    if let Some((at, by)) = offer.updated {
        value["updated_at"] = json!(at);
        value["updated_by"] = json!(accounts::reference(app, &by));
    }
    Ok(value)
}
fn one(app: &App, a: &Auth, slug: &str) -> Result<Value> {
    admin_view(
        app,
        a,
        find(app, slug)?.ok_or_else(|| unknown(slug))?,
        &app.store.list("service_want", Some(ENV))?,
        &app.store.list("connection", Some(ENV))?,
    )
}
/// Everything the admin panel shows. Secrets never leave the service.
pub async fn overview(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    admin(&app, &a)?;
    let wanted = app.store.list::<Wanted>("service_want", Some(ENV))?;
    let connections = app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?;
    let mut apps: BTreeMap<String, Value> = BTreeMap::new();
    let mut services = Vec::new();
    for offer in all(&app)? {
        if offer.def.needs_app
            && let Some(issuer) = &offer.def.issuer
        {
            let entry = apps.entry(issuer_key(issuer).into()).or_insert_with(
                || json!({"issuer": issuer_key(issuer), "services": [], "setup": offer.def.setup}),
            );
            if let Some(names) = entry["services"].as_array_mut() {
                names.push(json!(offer.def.name));
            }
        }
        services.push(admin_view(&app, &a, offer, &wanted, &connections)?);
    }
    for saved in app.store.list::<OAuthApp>("oauth_app", Some(ENV))? {
        let entry = apps
            .entry(saved.issuer.clone())
            .or_insert_with(|| json!({"issuer": saved.issuer, "services": []}));
        entry["client_id"] = json!(saved.client_id);
        entry["has_secret"] = json!(saved.client_secret.is_some());
        entry["updated_at"] = json!(saved.updated_at);
        entry["updated_by"] = json!(accounts::reference(&app, &saved.updated_by));
    }
    let people: BTreeSet<_> = connections.iter().map(|c| &c.owner_uuid).collect();
    Ok(Json(json!({"data": {
        "callback_url": format!("{}/oauth/callback", app.config.public_url.trim_end_matches('/')),
        "people": people.len(),
        "connections": connections.len(),
        "waiting": wanted.iter().filter(|w| w.status == "waiting").count(),
        "apps": apps.into_values().collect::<Vec<_>>(),
        "services": services,
    }})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppInput {
    issuer: String,
    client_id: String,
    /// Left out: keep the saved one.
    #[serde(default)]
    client_secret: Option<String>,
}
fn checked_issuer(value: &str) -> Result<String> {
    crate::state::checked_url("issuer", value, "the provider's OAuth issuer").map_err(Error::bad)
}
pub async fn save_app(
    State(app): State<App>,
    Live(a): Live,
    Json(input): Json<AppInput>,
) -> Result<Json<Value>> {
    admin(&app, &a)?;
    let issuer = checked_issuer(&input.issuer)?;
    let clean = |v: &str| v.len() <= 2048 && !v.is_empty() && !v.chars().any(char::is_control);
    let client_id = input.client_id.trim().to_owned();
    let secret = input
        .client_secret
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if !clean(&client_id) || secret.as_deref().is_some_and(|s| !clean(s)) {
        return Err(Error::bad(
            "Enter the client ID and secret as the provider shows them.",
        ));
    }
    let _guard = app.lock("services").await?;
    let previous = app.store.get::<OAuthApp>("oauth_app", &issuer)?;
    let record = OAuthApp {
        client_secret: secret.or(previous
            .filter(|p| p.client_id == client_id)
            .and_then(|p| p.client_secret)),
        issuer,
        client_id,
        updated_at: now(),
        updated_by: a.uuid().into(),
    };
    app.store.put(
        "oauth_app",
        &record.issuer,
        ENV,
        "",
        "",
        None,
        &record,
        None,
    )?;
    tracing::info!(issuer = %record.issuer, by = %record.updated_by, "An admin saved a provider's OAuth app");
    Ok(Json(json!({"data": {"saved": true}})))
}
#[derive(Deserialize)]
pub struct AppQuery {
    issuer: String,
}
pub async fn delete_app(
    State(app): State<App>,
    Live(a): Live,
    Query(query): Query<AppQuery>,
) -> Result<Json<Value>> {
    admin(&app, &a)?;
    app.store.delete("oauth_app", issuer_key(&query.issuer))?;
    Ok(Json(json!({"data": {"deleted": true}})))
}
fn slug_ok(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 40
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
pub fn without_options(url: &str) -> &str {
    url.split_once('?').map_or(url, |(address, _)| address)
}
pub fn validate(def: &Definition) -> Result<()> {
    let text = |v: &str, max: usize| v.len() <= max && !v.chars().any(char::is_control);
    if !slug_ok(&def.slug)
        || def.name.trim().is_empty()
        || !text(&def.name, 60)
        || !text(&def.description, 300)
        || def.category.trim().is_empty()
        || !text(&def.category, 40)
        || def.note.len() > 2000
    {
        return Err(Error::bad(
            "A service needs a short name (lowercase letters, digits, -), a name, a category and a description of up to 300 characters.",
        ));
    }
    // An official address may carry an option (`?tools=all`); it is no secret of anybody.
    if let Some(url) = def.url.as_deref() {
        directory::url(&without_options(url).replace('*', "customer"))?;
    }
    for address in def
        .source_url
        .as_deref()
        .into_iter()
        .chain(def.setup.iter().map(|s| s.url.as_str()))
    {
        directory::url(address)?;
    }
    if !matches!(def.auth.as_str(), "oauth" | "none") {
        return Err(Error::bad("Choose oauth or none."));
    }
    if let Some((start, end)) = def.url.as_deref().and_then(|url| url.split_once('*'))
        && (start.split('/').count() < 4
            || !start.ends_with('/')
            || !end.starts_with('/')
            || end.contains('*')
            || def.auth != "oauth"
            || def.needs_app)
    {
        return Err(Error::bad(
            "Use one * for whole parts of the path, only where people sign in with an OAuth app of their own.",
        ));
    }
    if let Some(issuer) = &def.issuer {
        checked_issuer(issuer)?;
    }
    if def.needs_app && def.url.is_some() && def.issuer.is_none() {
        return Err(Error::bad("Name the issuer whose OAuth app it needs."));
    }
    if def.permissions.len() > 12 {
        return Err(Error::bad("Keep it to 12 permissions."));
    }
    let mut ids = BTreeSet::new();
    for p in &def.permissions {
        if !slug_ok(&p.id) || p.id == OTHER || !ids.insert(&p.id) {
            return Err(Error::bad(format!(
                "Each permission needs its own id in lowercase letters, digits and hyphens, and not `{OTHER}`."
            )));
        }
        if p.name.trim().is_empty() || !text(&p.name, 40) || !text(&p.description, 200) {
            return Err(Error::bad(
                "Give each permission a name of up to 40 characters.",
            ));
        }
        if p.tools.len() > 500 || p.tools.iter().any(|t| t.is_empty() || !text(t, 256)) {
            return Err(Error::bad("A tool name must contain 1–256 characters."));
        }
    }
    if def
        .permissions
        .iter()
        .flat_map(|p| &p.scopes)
        .chain(&def.scopes)
        .any(|s| {
            s.is_empty()
                || s.len() > 300
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
        })
    {
        return Err(Error::bad("Write each provider scope without spaces."));
    }
    Ok(())
}
/// Add a service, or change one: also the permissions, for everybody who has them.
pub async fn save_service(
    State(app): State<App>,
    Live(a): Live,
    Path(slug): Path<String>,
    Json(mut def): Json<Definition>,
) -> Result<Json<Value>> {
    admin(&app, &a)?;
    def.slug.clone_from(&slug);
    validate(&def)?;
    let _guard = app.lock("services").await?;
    let previous = app.store.get::<ServiceRecord>("service", &slug)?;
    let live = match (&previous, find(&app, &slug)?) {
        (Some(record), _) if record.live.is_some() => record.live,
        (_, Some(offer)) => Some(offer.live),
        (_, None) => Some(false),
    };
    save(
        &app,
        &ServiceRecord {
            slug: slug.clone(),
            definition: Some(def),
            live,
            suggested: previous.is_some_and(|r| r.suggested),
            updated_at: now(),
            updated_by: a.uuid().into(),
        },
    )?;
    // Calls that wait were allowed by the old permissions.
    for c in app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?
    {
        if of(&app, &c)?.is_some_and(|offer| offer.def.slug == slug) {
            crate::execution::invalidate_connection(&app, &c.id)?;
        }
    }
    Ok(Json(json!({"data": one(&app, &a, &slug)?})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerInput {
    /// Offer it to everybody, or decline it (which also takes it offline).
    add: bool,
    #[serde(default)]
    note: String,
}
/// Answer everybody who waits for a service.
pub async fn answer(
    State(app): State<App>,
    Live(a): Live,
    Path(slug): Path<String>,
    Json(input): Json<AnswerInput>,
) -> Result<Json<Value>> {
    admin(&app, &a)?;
    let note = directory::message(&input.note)?;
    let _guard = app.lock("services").await?;
    let offer = find(&app, &slug)?.ok_or_else(|| unknown(&slug))?;
    if input.add && offer.def.url.is_none() {
        return Err(Error::new(
            409,
            "address_missing",
            "This service has no server address yet.",
            "Enter the address of its official MCP server first.",
        ));
    }
    if input.add && !has_app(&app, &offer.def)? {
        return Err(Error::new(
            409,
            "keys_missing",
            format!("{} needs an OAuth app first.", offer.def.name),
            "Save its client ID and secret under Keys, then add it.",
        ));
    }
    let mut record = app
        .store
        .get::<ServiceRecord>("service", &slug)?
        .unwrap_or_default();
    record.slug.clone_from(&slug);
    record.live = Some(input.add);
    record.suggested = record.suggested && !input.add;
    record.updated_at = now();
    record.updated_by = a.uuid().into();
    save(&app, &record)?;
    let waiting: Vec<_> = app
        .store
        .list::<Wanted>("service_want", Some(ENV))?
        .into_iter()
        .filter(|w| w.service == slug && w.status == "waiting")
        .collect();
    app.store.transaction(|tx| {
        for mut wanted in waiting {
            let key = wanted_key(&slug, &wanted.account_uuid);
            wanted.status = if input.add { "added" } else { "declined" }.into();
            wanted.notification_id = id();
            tx.replace("service_want", &key, &wanted.account_uuid, &wanted)?;
            crate::ting::Notice {
                event: "serviceAnswered",
                sender: a.uuid(),
                data: json!({
                    "resource_id": slug,
                    "name": offer.def.name,
                    "url": format!("{}/services/{slug}", app.config.web_url),
                    "status": wanted.status,
                    "message": note,
                }),
            }
            .queue(
                &app,
                tx,
                "service_want",
                &key,
                &wanted.notification_id,
                std::slice::from_ref(&wanted.account_uuid),
            )?;
        }
        Ok(())
    })?;
    Ok(Json(json!({"data": one(&app, &a, &slug)?})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Fixture, fixture, fixture_with};
    use axum::http::StatusCode;

    async fn ok(f: &Fixture, who: &str, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, body) = f.as_(who, method, path, body).await;
        assert!(status.is_success(), "{method} {path}: {status} {body}");
        body["data"].clone()
    }
    async fn code(f: &Fixture, who: &str, method: &str, path: &str, body: Value) -> Value {
        let (status, body) = f.as_(who, method, path, Some(body)).await;
        assert!(!status.is_success(), "{method} {path} succeeded: {body}");
        body["error"]["code"].clone()
    }
    async fn call(f: &Fixture, who: &str, connection: &str, tool: &str) -> StatusCode {
        f.as_(
            who,
            "POST",
            &format!("/api/v1/connections/{connection}/mcp"),
            Some(json!({"method":"tools/call","params":{"name":tool,"arguments":{}}})),
        )
        .await
        .0
    }
    /// Ada, her Silicon Scout, Bo, Bo's Silicon Rex, and Root who runs the service.
    async fn people() -> Fixture {
        let f = fixture_with(|config| {
            config.admins.insert("Root".into());
            config
                .upstream_origins
                .insert(config.accounts_backend_url.clone());
        })
        .await;
        f.carbon("Ada", "c:ada");
        f.carbon("Bo", "c:bo");
        f.carbon("Root", "c:root");
        f.silicon("Scout", "si:scout", "Ada");
        f.silicon("Rex", "si:rex", "Bo");
        f
    }
    /// The fixture's mail MCP as a service that needs no sign-in.
    fn mail(f: &Fixture) -> Value {
        json!({"slug":"mail","name":"Mail","category":"Communication","auth":"none","url":format!("{}/team-tools", f.url),
            "permissions":[
                {"id":"read","name":"Read","tools":["read_mail"]},
                {"id":"send","name":"Send","tools":["send_mail","read_mail"]},
            ],"ungrouped":["schedule"]})
    }

    #[test]
    fn every_shipped_service_is_complete() {
        let mut slugs = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        for def in BUILTIN.iter() {
            validate(def).unwrap_or_else(|e| panic!("{}: {}", def.slug, e.1.message));
            assert!(slugs.insert(&def.slug), "{} twice", def.slug);
            assert!(
                def.url.is_none() || addresses.insert(&def.url),
                "{:?}",
                def.url
            );
            assert!(!def.needs_app || def.setup.is_some(), "{}", def.slug);
            for p in &def.permissions {
                assert!(!p.tools.is_empty(), "{} {}", def.slug, p.id);
            }
        }
    }

    #[tokio::test]
    async fn any_silicon_asks_a_person_who_connects_and_allows_only_some_of_it() {
        let f = people().await;
        ok(
            &f,
            "Root",
            "PUT",
            "/api/v1/admin/services/mail",
            Some(mail(&f)),
        )
        .await;
        ok(
            &f,
            "Root",
            "POST",
            "/api/v1/admin/services/mail/answer",
            Some(json!({"add":true})),
        )
        .await;

        // Rex belongs to Bo, and Ada has connected nothing.
        let status = "/api/v1/services/mail/status?from=c:ada";
        assert_eq!(ok(&f, "Rex", "GET", status, None).await["connected"], false);
        let ask = json!({"service":"mail","from":"c:ada","reason":"Sort the inbox"});
        let r = ok(&f, "Rex", "POST", "/api/v1/requests", Some(ask.clone())).await;
        let id = r["id"].as_str().unwrap().to_owned();
        assert!(
            r["url"]
                .as_str()
                .unwrap()
                .ends_with(&format!("/requests/{id}"))
        );
        let names: Vec<_> = r["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Read", "Send", "Everything else"]);
        assert_eq!(
            code(&f, "Rex", "POST", "/api/v1/requests", ask.clone()).await,
            "request_pending"
        );
        assert_eq!(ok(&f, "Rex", "GET", status, None).await["request_id"], id);
        // Only Silicons may ask strangers, and strangers cannot read the request.
        assert_eq!(
            code(&f, "Bo", "POST", "/api/v1/requests", ask.clone()).await,
            "silicons_only"
        );
        let path = format!("/api/v1/requests/{id}");
        assert_eq!(
            f.as_("Bo", "GET", &path, None).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(ok(&f, "Ada", "GET", &path, None).await["can_decide"], true);

        // Ada has to connect it before she can allow it. Refusing needs nothing.
        let decide = format!("{path}/decision");
        let some = json!({"decisions":{"group:read":true,"group:send":false,"group:other":false}});
        assert_eq!(
            code(&f, "Rex", "POST", &decide, some.clone()).await,
            "access_denied"
        );
        assert_eq!(
            code(&f, "Ada", "POST", &decide, some.clone()).await,
            "service_not_connected"
        );
        let c = ok(
            &f,
            "Ada",
            "POST",
            "/api/v1/services/mail/connect",
            Some(json!({})),
        )
        .await;
        assert_eq!(c["authorization_url"], Value::Null);
        let connection = c["connection"]["id"].as_str().unwrap().to_owned();
        assert_eq!(c["connection"]["service"], "mail");
        let again = ok(
            &f,
            "Ada",
            "POST",
            "/api/v1/services/mail/connect",
            Some(json!({})),
        )
        .await;
        assert_eq!(again["connection"]["id"], connection.as_str());
        assert_eq!(
            call(&f, "Rex", &connection, "read_mail").await,
            StatusCode::NOT_FOUND
        );
        let done = ok(&f, "Ada", "POST", &decide, Some(some)).await;
        assert_eq!(
            (done["status"].as_str(), done["connection_id"].as_str()),
            (Some("partly_approved"), Some(connection.as_str()))
        );

        assert_eq!(
            call(&f, "Rex", &connection, "read_mail").await,
            StatusCode::OK
        );
        assert_eq!(
            call(&f, "Rex", &connection, "send_mail").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&f, "Rex", &connection, "schedule").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&f, "Scout", &connection, "read_mail").await,
            StatusCode::NOT_FOUND
        );
        let now = ok(&f, "Rex", "GET", status, None).await;
        assert_eq!(
            (&now["connected"], &now["allowed_tools"]),
            (&json!(true), &json!(["read_mail"]))
        );

        // What a permission covers follows the service, for people who already have it.
        let mut changed = mail(&f);
        changed["permissions"][0]["tools"] = json!(["schedule"]);
        ok(
            &f,
            "Root",
            "PUT",
            "/api/v1/admin/services/mail",
            Some(changed),
        )
        .await;
        assert_eq!(
            call(&f, "Rex", &connection, "read_mail").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&f, "Rex", &connection, "schedule").await,
            StatusCode::OK
        );

        // Asking again leaves out what it has; "don't ask again" holds until Ada shares.
        let r = ok(&f, "Rex", "POST", "/api/v1/requests", Some(ask.clone())).await;
        assert_eq!(r["tools"].as_array().unwrap().len(), 1, "{r}");
        let decide = format!("/api/v1/requests/{}/decision", r["id"].as_str().unwrap());
        ok(
            &f,
            "Ada",
            "POST",
            &decide,
            Some(json!({"decisions":{"group:send":false},"block":true})),
        )
        .await;
        assert_eq!(
            code(&f, "Rex", "POST", "/api/v1/requests", ask.clone()).await,
            "requests_refused"
        );
        f.app.store.allow("Rex", "Ada", "Rex").unwrap();
        ok(
            &f,
            "Ada",
            "POST",
            &format!("/api/v1/connections/{connection}/access"),
            Some(json!({"account":"si:rex","tools":["group:read"]})),
        )
        .await;
        ok(&f, "Rex", "POST", "/api/v1/requests", Some(ask)).await;
        assert_eq!(
            code(
                &f,
                "Ada",
                "POST",
                &format!("/api/v1/connections/{connection}/access"),
                json!({"account":"si:scout","tools":["group:nope"]})
            )
            .await,
            "invalid_input"
        );

        // Now the service needs a sign-in. Bo gets a page for it while his is missing and
        // when it stopped working, always for the one connection he has.
        *f.stub.issuer.lock().unwrap() = Some(f.url.clone());
        let mut signs_in = mail(&f);
        signs_in["auth"] = json!("oauth");
        ok(
            &f,
            "Root",
            "PUT",
            "/api/v1/admin/services/mail",
            Some(signs_in),
        )
        .await;
        let path = "/api/v1/services/mail/connect";
        let own = json!({"client_id":"bos-app"});
        let c = ok(&f, "Bo", "POST", path, Some(own)).await;
        assert!(c["authorization_url"].is_string(), "{c}");
        let id = c["connection"]["id"].as_str().unwrap().to_owned();
        let key = con::credential_key(&id, "Bo");
        for again in [false, true] {
            let grant = con::ProviderGrant {
                connection_id: id.clone(),
                owner_uuid: "Bo".into(),
                connected_by: None,
                label: "Bo".into(),
                kind: "oauth".into(),
                secret: "saved-token".into(),
                header_name: None,
                oauth: Some(
                    json!({"expires_at":crate::state::now() + 3600,"refresh_uncertain":again}),
                ),
                other: Default::default(),
            };
            f.app
                .store
                .put("credential", &key, ENV, "Bo", "Bo", None, &grant, None)
                .unwrap();
            let c = ok(&f, "Bo", "POST", path, Some(json!({}))).await;
            assert_eq!(c["authorization_url"].is_string(), again, "{c}");
            assert_eq!(c["connection"]["id"], id.as_str());
            assert_eq!(c["connection"]["account"]["connected"], true);
            assert_eq!(c["connection"]["account"]["sign_in_again"], again);
        }
        assert_eq!(connections_of(&f.app, "Bo", "mail").unwrap().len(), 1);
    }

    #[tokio::test]
    async fn people_wait_for_a_service_until_an_admin_adds_it() {
        let f = people().await;
        let r = ok(
            &f,
            "Ada",
            "POST",
            "/api/v1/service-requests",
            Some(json!({"name":"Acme Mail","note":"For work"})),
        )
        .await;
        assert_eq!(
            (r["slug"].as_str(), &r["requested"], &r["ready"]),
            (Some("acme-mail"), &json!(true), &json!(false))
        );
        ok(
            &f,
            "Bo",
            "POST",
            "/api/v1/service-requests",
            Some(json!({"name":"acme mail"})),
        )
        .await;
        // Bo changes his mind twice: still one of two. The name stays private meanwhile.
        ok(
            &f,
            "Bo",
            "DELETE",
            "/api/v1/service-requests/acme-mail",
            None,
        )
        .await;
        ok(
            &f,
            "Bo",
            "POST",
            "/api/v1/service-requests",
            Some(json!({"name":"Acme Mail"})),
        )
        .await
        .as_object()
        .unwrap();
        let listed = |v: &Value| {
            v.as_array()
                .unwrap()
                .iter()
                .any(|s| s["slug"] == "acme-mail")
        };
        assert!(listed(
            &ok(&f, "Ada", "GET", "/api/v1/services", None).await
        ));
        assert!(!listed(
            &ok(&f, "Rex", "GET", "/api/v1/services", None).await
        ));

        // Nobody else sees or changes anything here.
        for who in ["Ada", "Rex"] {
            assert_eq!(
                f.as_(who, "GET", "/api/v1/admin", None).await.0,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                code(&f, who, "PUT", "/api/v1/admin/services/mail", mail(&f)).await,
                "admins_only"
            );
            assert_eq!(
                code(
                    &f,
                    who,
                    "PUT",
                    "/api/v1/admin/apps",
                    json!({"issuer":"https://login.example","client_id":"x"})
                )
                .await,
                "admins_only"
            );
            assert_eq!(
                code(
                    &f,
                    who,
                    "POST",
                    "/api/v1/admin/services/acme-mail/answer",
                    json!({"add":true})
                )
                .await,
                "admins_only"
            );
        }
        let find = |v: Value| {
            v["services"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["slug"] == "acme-mail")
                .unwrap()
                .clone()
        };
        let seen = find(ok(&f, "Root", "GET", "/api/v1/admin", None).await);
        assert_eq!(
            (&seen["waiting"], &seen["suggested"]),
            (&json!(2), &json!(true))
        );

        // It needs an address and then keys before it can be added.
        let answer = "/api/v1/admin/services/acme-mail/answer";
        assert_eq!(
            code(&f, "Root", "POST", answer, json!({"add":true})).await,
            "address_missing"
        );
        let mut def = mail(&f);
        def["auth"] = json!("oauth");
        def["needs_app"] = json!(true);
        def["issuer"] = json!("https://login.example/");
        ok(
            &f,
            "Root",
            "PUT",
            "/api/v1/admin/services/acme-mail",
            Some(def),
        )
        .await;
        assert_eq!(
            code(&f, "Root", "POST", answer, json!({"add":true})).await,
            "keys_missing"
        );
        ok(&f, "Root", "PUT", "/api/v1/admin/apps", Some(json!({"issuer":"https://login.example","client_id":"id-1","client_secret":"s3cret"}))).await;
        // Changing nothing but the id's neighbours keeps the secret; it is never shown.
        ok(
            &f,
            "Root",
            "PUT",
            "/api/v1/admin/apps",
            Some(json!({"issuer":"https://login.example","client_id":"id-1"})),
        )
        .await;
        let all = ok(&f, "Root", "GET", "/api/v1/admin", None).await;
        assert!(!all.to_string().contains("s3cret"));
        let app = all["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["issuer"] == "https://login.example")
            .unwrap()
            .clone();
        assert_eq!(
            (&app["client_id"], &app["has_secret"]),
            (&json!("id-1"), &json!(true))
        );

        let notices = |f: &Fixture| {
            f.app
                .store
                .list::<Value>("ting_event", None)
                .unwrap()
                .into_iter()
                .filter(|v| v.to_string().contains("serviceAnswered"))
                .count()
        };
        assert_eq!(notices(&f), 0);
        ok(
            &f,
            "Root",
            "POST",
            answer,
            Some(json!({"add":true,"note":"Enjoy"})),
        )
        .await;
        assert!(notices(&f) > 0);
        let services = ok(&f, "Rex", "GET", "/api/v1/services", None).await;
        let s = services
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["slug"] == "acme-mail")
            .unwrap();
        assert_eq!(
            (&s["ready"], &s["requested"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(
            find(ok(&f, "Root", "GET", "/api/v1/admin", None).await)["waiting"],
            0
        );
        assert_eq!(
            code(
                &f,
                "Ada",
                "POST",
                "/api/v1/service-requests",
                json!({"service":"acme-mail"})
            )
            .await,
            "service_ready"
        );
        // Without its keys it is not ready any more.
        ok(
            &f,
            "Root",
            "DELETE",
            "/api/v1/admin/apps?issuer=https://login.example",
            None,
        )
        .await;
        assert_eq!(
            code(
                &f,
                "Ada",
                "POST",
                "/api/v1/services/acme-mail/connect",
                json!({})
            )
            .await,
            "service_not_ready"
        );
    }

    #[tokio::test]
    async fn every_customer_connects_their_own_server() {
        let f = people().await;
        let service = ok(&f, "Ada", "GET", "/api/v1/services/salesforce", None).await;
        assert_eq!(service["ready"], false);
        assert!(service["address"].as_str().unwrap().contains('*'));
        assert!(!service["steps"].as_array().unwrap().is_empty());
        // Nobody waits for it: whoever has the keys can connect it now.
        assert_eq!(
            code(
                &f,
                "Ada",
                "POST",
                "/api/v1/service-requests",
                json!({"service":"salesforce"})
            )
            .await,
            "service_ready"
        );
        let base = "https://api.salesforce.com/platform/mcp/v1";
        let own = format!("{base}/d/acme/platform/sobject-all");
        for input in [
            json!({}),
            json!({"client_id":"id"}),
            json!({"url":own}),
            json!({"client_id":"id","url":"https://evil.example/mcp"}),
        ] {
            assert_eq!(
                code(
                    &f,
                    "Ada",
                    "POST",
                    "/api/v1/services/salesforce/connect",
                    input
                )
                .await,
                "own_server_needed"
            );
        }
        // Everybody else's address stays ours to choose.
        assert_eq!(
            f.as_(
                "Ada",
                "POST",
                "/api/v1/services/notion/connect",
                Some(json!({"client_id":"id","url":own}))
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );

        let at = |url: String| {
            let c = ConnectionRecord {
                url: Some(url),
                service: Some("salesforce".into()),
                ..Default::default()
            };
            of(&f.app, &c).unwrap().map(|offer| offer.def.slug)
        };
        for part in ["acme", "acme/develop", "acme--uat/sandbox"] {
            let url = format!("{base}/d/{part}/platform/sobject-all");
            assert_eq!(at(url).as_deref(), Some("salesforce"), "{part}");
        }
        for part in [
            "",
            "/",
            "acme/",
            "..",
            "acme/../x",
            "a%2fb",
            "a?b",
            "a#b",
            "a b",
        ] {
            let url = format!("{base}/d/{part}/platform/sobject-all");
            assert_eq!(at(url), None, "{part}");
        }
        assert_eq!(at(format!("{base}/platform/sobject-all")), None);

        let mut def = find(&f.app, "salesforce").unwrap().unwrap().def;
        validate(&def).unwrap();
        for url in [
            "https://*/mcp",
            "https://a.example*/mcp",
            "https://a.example/x*/mcp",
            "https://a.example/*/b/*/mcp",
        ] {
            def.url = Some(url.into());
            assert!(validate(&def).is_err(), "{url}");
        }
    }

    /// An MCP that says it signs in with Google must not get to use our Google app.
    #[tokio::test]
    async fn our_oauth_app_serves_only_the_address_of_its_service() {
        let f = fixture().await;
        let def: Definition = serde_json::from_value(json!({"slug":"mail","name":"Mail","category":"Mail","auth":"oauth","needs_app":true,
            "issuer":"https://login.example/","url":"https://mail.example/mcp","scopes":["offline"],
            "permissions":[{"id":"read","name":"Read","tools":["a"],"scopes":["mail.read"]},{"id":"send","name":"Send","tools":["b"],"scopes":["mail.send","mail.read"]}]})).unwrap();
        save(
            &f.app,
            &ServiceRecord {
                slug: "mail".into(),
                definition: Some(def),
                live: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let saved = OAuthApp {
            issuer: "https://login.example".into(),
            client_id: "ours".into(),
            client_secret: None,
            updated_at: 0,
            updated_by: String::new(),
        };
        f.app
            .store
            .put("oauth_app", &saved.issuer, ENV, "", "", None, &saved, None)
            .unwrap();
        let c = |url: &str, service: Option<&str>| ConnectionRecord {
            url: Some(url.into()),
            service: service.map(Into::into),
            ..Default::default()
        };
        let real = c("https://mail.example/mcp", None);
        for issuer in ["https://login.example", "https://login.example/"] {
            assert!(shared_app(&f.app, &real, issuer).unwrap().is_some());
        }
        assert_eq!(
            scopes(&f.app, &real).unwrap().as_deref(),
            Some("mail.read mail.send offline")
        );
        assert!(
            shared_app(&f.app, &real, "https://other.example")
                .unwrap()
                .is_none()
        );
        for fake in [
            c("https://evil.example/mcp", Some("mail")),
            c("https://mail.example/mcp/", Some("mail")),
            c("https://evil.example/mcp", None),
        ] {
            assert!(
                shared_app(&f.app, &fake, "https://login.example")
                    .unwrap()
                    .is_none()
            );
            assert_eq!(scopes(&f.app, &fake).unwrap(), None);
        }
    }
}
