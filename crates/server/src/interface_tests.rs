//! Exercise the standalone bearer entry point with separate Accounts, Contacts,
//! Organizations and Ting HTTP boundaries. Every mutation uses disposable accounts.
use crate::test_support::{Fixture, Stub, fixture, fixture_with};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::sync::Arc;

fn subject(token: &str) -> String {
    let claims: Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(token.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap();
    claims["sub"].as_str().unwrap().into()
}
async fn issue(Json(v): Json<Value>) -> Json<Value> {
    let owner = v["subject_token"].as_str().map(subject).unwrap_or_default();
    Json(
        json!({"proof_token":format!("{}:{}:{}",v["receiving_app"].as_str().unwrap(),owner,v["scopes"].as_array().unwrap().iter().map(|s|s.as_str().unwrap()).collect::<Vec<_>>().join(","))}),
    )
}
fn grant(h: &HeaderMap, scope: &str) -> String {
    let pieces: Vec<_> = h["authorization"]
        .to_str()
        .unwrap()
        .strip_prefix("Proof silicon-contacts:")
        .unwrap()
        .split(':')
        .collect();
    assert!(pieces[1].split(',').any(|s| s == scope));
    pieces[0].to_owned()
}
async fn org(State(s): State<Arc<Stub>>, h: HeaderMap) -> Json<Value> {
    let uuid = subject(h["authorization"].to_str().unwrap());
    let role = s
        .roles
        .lock()
        .unwrap()
        .get(&uuid)
        .cloned()
        .unwrap_or_default();
    if role.is_empty() {
        return Json(
            json!({"account_uuid":uuid, "organizations":[], "groups":[], "share_targets":[]}),
        );
    }
    let mut groups = vec!["organization:studio"];
    let mut targets =
        vec![json!({"org_id":"studio","type":"organization","id":"studio","name":"Studio"})];
    if matches!(role.as_str(), "member" | "admin" | "team_admin") {
        groups.push("team:studio/design");
        targets.push(json!({"org_id":"studio","type":"team","id":"studio/design","name":"Design"}));
    }
    let managed: Vec<_> = if role == "team_admin" {
        vec!["design"]
    } else {
        vec![]
    };
    Json(
        json!({"account_uuid":uuid,"organizations":[{"org_id":"studio","name":"Studio","capabilities":{"admin":role=="admin","team_admins":managed}}],"groups":groups,"share_targets":targets}),
    )
}
async fn one(State(s): State<Arc<Stub>>, h: HeaderMap, Path(id): Path<String>) -> Response {
    match s
        .contacts
        .lock()
        .unwrap()
        .get(&(grant(&h, "contacts.read"), id))
    {
        Some(v) => Json(v.clone()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn save_contact(
    State(s): State<Arc<Stub>>,
    h: HeaderMap,
    Json(mut v): Json<Value>,
) -> Json<Value> {
    let owner = grant(&h, "contacts.write");
    let uuid = v["id"].as_str().unwrap().to_owned();
    v["account"] = s.accounts.lock().unwrap()[&uuid].clone();
    v["uuid"] = json!(uuid);
    s.contacts.lock().unwrap().insert((owner, uuid), v.clone());
    Json(v)
}
pub(crate) fn routes() -> Router<Arc<Stub>> {
    Router::new()
        .route("/team-tools", post(async |Json(v): Json<Value>| {
            let result = match v["method"].as_str() {
                Some("initialize") => json!({"protocolVersion":v["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"team-tools","version":"1"}}),
                Some("tools/list") => { let tools = ["schedule","read_mail","send_mail","delete_mail"].map(|name|json!({"name":name,"description":format!("Do {name}"),"inputSchema":{"type":"object"},"annotations":{"readOnlyHint":name=="read_mail"}})); json!({"tools":tools}) },
                Some("tools/call") => json!({"content":[{"type":"text","text":format!("team {}",v["params"]["name"].as_str().unwrap())}]}),
                Some("notifications/initialized") => return StatusCode::ACCEPTED.into_response(),
                _ => return StatusCode::BAD_REQUEST.into_response(),
            };
            Json(json!({"jsonrpc":"2.0","id":v["id"],"result":result})).into_response()
        }))
        .route("/v1/apps/silicon-connect/types", post(async |State(s): State<Arc<Stub>>, Json(v): Json<Value>| {
            // Like Ting: a kind that it knows keeps its definition.
            let new = (v["description"].clone(), v["schema"].clone());
            let mut types = s.ting_types.lock().unwrap();
            let known = types.entry(v["type"].as_str().unwrap().into()).or_insert_with(|| new.clone());
            if *known == new { Json(v).into_response() }
            else { (StatusCode::CONFLICT, Json(json!({"error":{"code":"type_exists","message":"This type already has a different definition."}}))).into_response() }
        }))
        .route("/v1/integrations/silicon-connect/me", get(org))
        .route("/v1/integrations/silicon-connect/orgs/studio", get(async |State(s): State<Arc<Stub>>| {
            let accounts = s.accounts.lock().unwrap();
            let members: Vec<_> = s.roles.lock().unwrap().iter().filter(|(_, role)| !role.is_empty()).map(|(uuid, role)| {
                let mut member = accounts[uuid].clone();
                member["effective_admin"] = json!(role == "admin");
                member
            }).collect();
            Json(json!({"org":{"org_id":"studio"},"members":members,"teams":[{"id":"design","name":"Design","members":[],"admins":[]}],"capabilities":{}}))
        }))
        .route("/v1/proofs/user-verification", post(issue))
        .route("/v1/proofs/app-verification", post(issue))
        .route(
            "/v1/me",
            get(async |h: HeaderMap| Json(json!({"account":{"uuid":grant(&h,"contacts.read")}}))),
        )
        .route("/v1/contacts/{id}", get(one))
        .route(
            "/v1/contacts",
            get(async |State(s): State<Arc<Stub>>, h: HeaderMap| {
                let owner = grant(&h, "contacts.read");
                let items: Vec<_> = s
                    .contacts
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|((o, _), _)| o == &owner)
                    .map(|(_, v)| v.clone())
                    .collect();
                Json(json!({"total":items.len(),"items":items}))
            })
            .post(save_contact),
        )
        .route(
            "/v1/subscriptions",
            post(async |State(s): State<Arc<Stub>>, h: HeaderMap, Json(v): Json<Value>| {
                assert_eq!(
                    h["authorization"],
                    format!(
                        "Bearer ting:{}:subscriptions.register",
                        v["for"].as_str().unwrap()
                    )
                );
                let recipient = v["for"].as_str().unwrap();
                s.ting_subscribers.lock().unwrap().insert(recipient.to_string());
                Json(json!({"subscription":{"id":format!("sub-{recipient}")}}))
            }),
        )
        .route("/v1/subscriptions/query", post(async |State(s): State<Arc<Stub>>, h: HeaderMap, Json(v): Json<Value>| {
            assert_eq!(h["authorization"], "Bearer ting::subscriptions.read");
            let who = v["for"].as_str().unwrap();
            Json(json!({"items":[{"id":format!("sub-{who}"),"for":who,"app_id":"silicon-connect","active":s.ting_subscribers.lock().unwrap().contains(who)}]}))
        }))
        .route("/v1/subscriptions/revoke", post(async |State(s): State<Arc<Stub>>, h: HeaderMap, Json(v): Json<Value>| {
            assert_eq!(h["authorization"], "Bearer ting::subscriptions.revoke");
            s.ting_subscribers.lock().unwrap().remove(v["id"].as_str().unwrap().strip_prefix("sub-").unwrap());
            Json(json!({"active":false}))
        }))
        .route(
            "/v1/tings",
            post(
                async |State(s): State<Arc<Stub>>, h: HeaderMap, Json(v): Json<Value>| {
                    assert_eq!(h["authorization"], "Bearer ting::tings.send");
                    s.tings.lock().unwrap().push(v);
                    Json(json!({"status":"sent"}))
                },
            ),
        )
}
async fn ok(f: &Fixture, who: &str, method: &str, path: &str, body: Option<Value>) -> Value {
    let (status, body) = f.as_(who, method, path, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {path} {body}");
    body["data"].clone()
}
#[tokio::test]
async fn standalone_contacts_ting_and_share_replay() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    f.carbon("Bob", "c:bob");
    f.silicon("Scout", "si:scout", "Ada");
    for (uuid, id) in [("Ada", "c:ada"), ("Bob", "c:bob"), ("Scout", "si:scout")] {
        f.member(
            uuid,
            id,
            "Public name",
            Some("https://accounts.example/photo"),
        );
    }
    ok(
        &f,
        "Ada",
        "PUT",
        "/api/v1/contacts/connection",
        Some(json!({"enabled":true})),
    )
    .await;
    for (id, name, trust) in [
        ("si:scout", "Science partner", 172),
        ("c:bob", "Science reader", 2),
    ] {
        ok(
            &f,
            "Ada",
            "POST",
            "/api/v1/contacts",
            Some(json!({"id":id,"name":name,"trust":trust})),
        )
        .await;
    }
    let people = ok(&f, "Ada", "GET", "/api/v1/people?q=scn", None).await;
    assert_eq!(people["items"][0]["trust"], 172);
    assert_eq!(people["items"][1]["trust"], 2);
    let p = ok(&f, "Ada", "GET", "/api/v1/people/resolve?q=si:scout", None).await;
    assert_eq!(p["display_name"], "Science partner");
    assert_ne!(
        ok(&f, "Bob", "GET", "/api/v1/people/resolve?q=si:scout", None).await["display_name"],
        "Science partner"
    );
    ok(
        &f,
        "Scout",
        "POST",
        "/api/v1/notifications/subscription",
        None,
    )
    .await;
    let entry = ok(
        &f,
        "Ada",
        "POST",
        "/api/v1/directory",
        Some(json!({"name":"Library"})),
    )
    .await;
    let access = format!("/api/v1/directory/{}/access", entry["id"].as_str().unwrap());
    for _ in 0..2 {
        ok(
            &f,
            "Ada",
            "POST",
            &access,
            Some(json!({"account":"si:scout"})),
        )
        .await;
    }
    crate::ting::deliver_due(&f.app).await.unwrap();
    crate::ting::deliver_due(&f.app).await.unwrap();
    let events = f.stub.tings.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["for"], "Scout");
    assert_eq!(events[0]["from"], "Ada");
    assert_eq!(events[0]["type"], "silicon-connect.directoryEntryShared");
    ok(
        &f,
        "Ada",
        "PUT",
        "/api/v1/contacts/connection",
        Some(json!({"enabled":false})),
    )
    .await;
    assert_eq!(
        f.as_(
            "Ada",
            "POST",
            "/api/v1/contacts",
            Some(json!({"id":"c:bob","name":"B","trust":1}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}
#[tokio::test]
async fn ting_enrollment_tracks_recipient_revocation() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    let path = "/api/v1/notifications/subscription";
    assert_eq!(ok(&f, "Ada", "GET", path, None).await["subscribed"], false);
    ok(&f, "Ada", "POST", path, None).await;
    assert_eq!(ok(&f, "Ada", "GET", path, None).await["subscribed"], true);
    f.stub.ting_subscribers.lock().unwrap().remove("Ada");
    assert_eq!(ok(&f, "Ada", "GET", path, None).await["subscribed"], false);
    ok(&f, "Ada", "POST", path, None).await;
    for _ in 0..2 {
        assert_eq!(
            ok(&f, "Ada", "DELETE", path, None).await["subscribed"],
            false
        );
    }
    assert!(!f.stub.ting_subscribers.lock().unwrap().contains("Ada"));
}
#[tokio::test]
async fn live_work_membership_owns_the_connection_and_revokes_team_access() {
    let f = fixture_with(|c| {
        c.upstream_origins.insert(c.accounts_backend_url.clone());
    })
    .await;
    for (uuid, id, role) in [
        ("Alice", "c:alice.studio", "admin"),
        ("Bob", "c:bob.studio", "member"),
        ("TeamAdmin", "c:lead.studio", "team_admin"),
        ("OtherTeam", "c:outside.studio", "other_team"),
        ("Personal", "c:alice", ""),
    ] {
        f.carbon(uuid, id);
        f.stub
            .roles
            .lock()
            .unwrap()
            .insert(uuid.into(), role.into());
    }
    let input = json!({"name":"design","visibility":"team:studio/design","transport":"http","url":format!("{}/team-tools", f.url),"auth_mode":"none"});
    let mut org_input = input.clone();
    org_input["visibility"] = json!("organization:studio");
    org_input["name"] = json!("company");
    assert_eq!(
        f.as_(
            "TeamAdmin",
            "POST",
            "/api/v1/connections",
            Some(org_input.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let company = ok(&f, "Alice", "POST", "/api/v1/connections", Some(org_input)).await;
    let company_path = format!("/api/v1/connections/{}", company["id"].as_str().unwrap());
    assert_eq!(
        ok(&f, "OtherTeam", "GET", &company_path, None).await["access"],
        "group_member"
    );
    let c = ok(
        &f,
        "TeamAdmin",
        "POST",
        "/api/v1/connections",
        Some(input.clone()),
    )
    .await;
    let path = format!("/api/v1/connections/{}", c["id"].as_str().unwrap());
    assert_eq!(c["owner"]["uuid"], "team:studio/design");
    assert_eq!(ok(&f, "Bob", "GET", &path, None).await["can_manage"], false);
    assert_eq!(
        f.as_("Bob", "DELETE", &path, None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.as_("Personal", "POST", "/api/v1/connections", Some(input))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.as_("Personal", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ok(&f, "Personal", "GET", "/api/v1/organizations", None).await["groups"],
        json!([])
    );
    assert_eq!(
        f.as_("OtherTeam", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    f.stub.roles.lock().unwrap().remove("TeamAdmin");
    assert_eq!(
        ok(&f, "Alice", "GET", &path, None).await["can_manage"],
        true
    );
    let result = ok(
        &f,
        "Bob",
        "POST",
        &format!("{path}/mcp"),
        Some(json!({"method":"tools/call","params":{"name":"schedule","arguments":{}}})),
    )
    .await;
    assert_eq!(result["result"]["content"][0]["text"], "team schedule");
    f.stub.roles.lock().unwrap().remove("Bob");
    assert_eq!(
        f.as_("Bob", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    for (field, value) in [
        ("test_token_type", "refresh_token"),
        ("test_client_id", "another-app"),
    ] {
        let token = f.token_with("Personal", |c| c[field] = json!(value));
        assert_eq!(
            f.call("GET", "/api/v1/me", Some(&token), None).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
}

/// A provider sign-in belongs to the person who made it, also on a team's connection.
#[tokio::test]
async fn a_teams_sign_in_belongs_to_whoever_made_it() {
    use crate::connections::{ConnectionRecord, ProviderGrant, credential_key};
    let f = fixture_with(|c| {
        c.upstream_origins.insert(c.accounts_backend_url.clone());
    })
    .await;
    let role = |uuid: &str, role: &str| {
        f.stub
            .roles
            .lock()
            .unwrap()
            .insert(uuid.into(), role.into())
    };
    for (uuid, id) in [("Alice", "c:alice.studio"), ("Lead", "c:lead.studio")] {
        f.carbon(uuid, id);
        role(uuid, "admin");
    }
    let team = "team:studio/design";
    let input = json!({"name":"design","visibility":team,"transport":"http","url":format!("{}/team-tools", f.url),"auth_mode":"shared"});
    let c = ok(&f, "Alice", "POST", "/api/v1/connections", Some(input)).await;
    let id = c["id"].as_str().unwrap().to_owned();
    let path = format!("/api/v1/connections/{id}/account");
    let key = credential_key(&id, team);
    let saved = || {
        f.app
            .store
            .get::<ProviderGrant>("credential", &key)
            .unwrap()
    };
    let token = || Some(json!({"kind":"bearer","secret":"team-token"}));

    // Whoever made it can take it back, also when they manage nothing any more.
    let account = ok(&f, "Lead", "POST", &path, token()).await;
    assert_eq!(account["connected_by"]["uuid"], "Lead");
    role("Lead", "other_team");
    f.carbon("Bob", "c:bob.studio");
    role("Bob", "member");
    let refused = f.as_("Bob", "DELETE", &path, None).await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN, "{}", refused.1);
    assert!(saved().is_some());
    ok(&f, "Lead", "DELETE", &path, None).await;
    assert!(saved().is_none());
    let refused = f.as_("Lead", "DELETE", &path, None).await;
    assert_eq!(refused.0, StatusCode::NOT_FOUND, "{}", refused.1);

    // While its maker uses Silicon Connect no longer, nobody works with it.
    role("Lead", "admin");
    ok(&f, "Lead", "POST", &path, token()).await;
    let call = || Some(json!({"method":"tools/call","params":{"name":"schedule","arguments":{}}}));
    let run = format!("/api/v1/connections/{id}/mcp");
    ok(&f, "Bob", "POST", &run, call()).await;
    let left = |kind| {
        crate::accounts_webhook::revoke(&f.app, "Lead", (crate::state::now() + 1) * 1000, kind)
    };
    left(Some("access_removed")).unwrap();
    let refused = f.as_("Bob", "POST", &run, call()).await.1;
    assert_eq!(refused["error"]["code"], "provider_reconnect_required");
    let account = ok(&f, "Bob", "GET", &path, None).await;
    assert_eq!(account["sign_in_again"], true, "{account}");

    // It is deleted together with their account. The connection and its other sign-ins stay.
    left(Some("deleted")).unwrap();
    crate::accounts_webhook::delete_account_data(&f.app, "Lead").unwrap();
    assert!(saved().is_none());
    ok(&f, "Alice", "POST", &path, token()).await;
    crate::accounts_webhook::delete_account_data(&f.app, "Lead").unwrap();
    assert_eq!(saved().unwrap().connected_by.as_deref(), Some("Alice"));
    crate::connections::drop_unowned(&f.app).unwrap();
    assert!(saved().is_some());

    // One of which nobody knows the maker is made again.
    f.app
        .store
        .update::<ProviderGrant>("credential", &key, |g| {
            g.connected_by = None;
            true
        })
        .unwrap();
    crate::connections::drop_unowned(&f.app).unwrap();
    assert!(saved().is_none());
    let connection = f.app.store.get::<ConnectionRecord>("connection", &id);
    assert!(connection.unwrap().is_some());
}

/// A connection to the fixture's mail MCP, for `who`.
async fn mail(f: &Fixture, who: &str, extra: Value) -> String {
    let mut input = json!({"name":"mail","description":"Work mail","transport":"http","url":format!("{}/team-tools", f.url),"auth_mode":"none"});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    let c = ok(f, who, "POST", "/api/v1/connections", Some(input)).await;
    let id = c["id"].as_str().unwrap().to_owned();
    // Listing the tools as a manager is what makes them known to requesters.
    ok(
        f,
        who,
        "POST",
        &format!("/api/v1/connections/{id}/mcp"),
        Some(json!({"method":"tools/list"})),
    )
    .await;
    id
}
async fn tool(f: &Fixture, who: &str, connection: &str, name: &str) -> (StatusCode, Value) {
    let (status, body) = f
        .as_(
            who,
            "POST",
            &format!("/api/v1/connections/{connection}/mcp"),
            Some(json!({"method":"tools/call","params":{"name":name,"arguments":{}}})),
        )
        .await;
    (status, body["error"]["code"].clone())
}
async fn delivered(f: &Fixture) -> Vec<Value> {
    crate::ting::deliver_due(&f.app).await.unwrap();
    std::mem::take(&mut *f.stub.tings.lock().unwrap())
}
#[tokio::test]
async fn a_silicon_asks_for_named_tools_and_gets_only_what_its_custodian_approves() {
    let f = fixture_with(|c| {
        c.upstream_origins.insert(c.accounts_backend_url.clone());
    })
    .await;
    f.carbon("Ada", "c:ada");
    f.carbon("Bob", "c:bob");
    f.silicon("Scout", "si:scout", "Ada");
    f.silicon("Rover", "si:rover", "Bob");
    let id = mail(&f, "Ada", json!({})).await;
    // It can be found by the owner's Silicon, not by strangers, and not used yet.
    let found = ok(&f, "Scout", "GET", "/api/v1/requestable", None).await;
    assert_eq!(found[0]["name"], "mail");
    assert_eq!(found[0]["tools"].as_array().unwrap().len(), 4);
    assert_eq!(found[0]["tools"][1]["read_only"], true);
    for stranger in ["Bob", "Rover"] {
        assert_eq!(
            ok(&f, stranger, "GET", "/api/v1/requestable", None).await,
            json!([])
        );
        let ask = json!({"connection":id,"tools":["read_mail"],"reason":"Please"});
        assert_eq!(
            f.as_(stranger, "POST", "/api/v1/requests", Some(ask))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        tool(&f, "Scout", &id, "read_mail").await.0,
        StatusCode::NOT_FOUND
    );
    let ask = |tools: Value, reason: &str| {
        Some(json!({"connection":"mail","tools":tools,"reason":reason}))
    };
    for bad in [
        ask(json!([]), "x"),
        ask(json!(["read_mail"]), " "),
        ask(json!(["nope"]), "x"),
    ] {
        assert_eq!(
            f.as_("Scout", "POST", "/api/v1/requests", bad).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let wanted = json!(["read_mail", "send_mail", "delete_mail"]);
    let r = ok(
        &f,
        "Scout",
        "POST",
        "/api/v1/requests",
        ask(wanted.clone(), "Triage the inbox"),
    )
    .await;
    assert_eq!(r["status"], "pending");
    assert_eq!(r["can_decide"], false);
    let path = format!("/api/v1/requests/{}", r["id"].as_str().unwrap());
    assert_eq!(
        f.as_("Scout", "POST", "/api/v1/requests", ask(wanted, "Again"))
            .await
            .1["error"]["code"],
        "request_pending"
    );
    let tings = delivered(&f).await;
    assert_eq!(tings.len(), 1);
    assert_eq!(tings[0]["for"], "Ada");
    assert_eq!(tings[0]["type"], "silicon-connect.permissionRequested");
    assert_eq!(tings[0]["data"]["message"], "Triage the inbox");
    // Asking gives nothing, and only somebody who manages the connection can answer.
    let decide = |v: Value| Some(json!({"decisions":v,"note":"Ask me before you send"}));
    let approve = decide(json!({"read_mail":true,"send_mail":true,"delete_mail":false}));
    assert_eq!(
        f.as_(
            "Scout",
            "POST",
            &format!("{path}/decision"),
            approve.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.as_("Bob", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.as_(
            "Ada",
            "POST",
            &format!("{path}/decision"),
            decide(json!({"schedule":true}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        tool(&f, "Scout", &id, "read_mail").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ok(&f, "Ada", "GET", "/api/v1/requests", None).await[0]["can_decide"],
        true
    );
    let r = ok(
        &f,
        "Ada",
        "POST",
        &format!("{path}/decision"),
        approve.clone(),
    )
    .await;
    assert_eq!(r["status"], "partly_approved");
    assert_eq!(
        f.as_("Ada", "POST", &format!("{path}/decision"), approve)
            .await
            .1["error"]["code"],
        "request_closed"
    );
    let tings = delivered(&f).await;
    assert_eq!(tings.len(), 1, "one answer, and no separate share notice");
    assert_eq!(tings[0]["for"], "Scout");
    assert_eq!(tings[0]["type"], "silicon-connect.permissionDecided");
    assert_eq!(tings[0]["data"]["status"], "partly_approved");
    // Exactly the approved tools work; resources and prompts were never approved.
    assert_eq!(tool(&f, "Scout", &id, "read_mail").await.0, StatusCode::OK);
    assert_eq!(tool(&f, "Scout", &id, "send_mail").await.0, StatusCode::OK);
    for name in ["delete_mail", "schedule"] {
        assert_eq!(
            tool(&f, "Scout", &id, name).await,
            (StatusCode::FORBIDDEN, json!("permission_required"))
        );
    }
    let mcp = format!("/api/v1/connections/{id}/mcp");
    assert_eq!(
        f.as_(
            "Scout",
            "POST",
            &mcp,
            Some(json!({"method":"resources/list"}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let listed = ok(
        &f,
        "Scout",
        "POST",
        &mcp,
        Some(json!({"method":"tools/list"})),
    )
    .await;
    let enabled: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["enabled"] == true)
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(enabled, ["read_mail", "send_mail"]);
    // A second approval adds to the first; the owner's switch still wins over it.
    let r = ok(
        &f,
        "Scout",
        "POST",
        "/api/v1/requests",
        ask(json!(["schedule"]), "Book rooms"),
    )
    .await;
    ok(
        &f,
        "Ada",
        "POST",
        &format!("/api/v1/requests/{}/decision", r["id"].as_str().unwrap()),
        decide(json!({"schedule":true})),
    )
    .await;
    let grants = ok(&f, "Ada", "GET", "/api/v1/access", None).await;
    assert_eq!(
        grants[0]["grants"][0]["tools"],
        json!(["read_mail", "schedule", "send_mail"])
    );
    ok(
        &f,
        "Ada",
        "PUT",
        &format!("/api/v1/connections/{id}/policies"),
        Some(json!({"tool":"send_mail","enabled":false})),
    )
    .await;
    assert_eq!(tool(&f, "Scout", &id, "send_mail").await.1, "tool_disabled");
    // Asking for everything lifts the limit; taking the permission away ends it all.
    let r = ok(
        &f,
        "Scout",
        "POST",
        "/api/v1/requests",
        ask(json!(["*"]), "Full access"),
    )
    .await;
    ok(
        &f,
        "Ada",
        "POST",
        &format!("/api/v1/requests/{}/decision", r["id"].as_str().unwrap()),
        decide(json!({"*":true})),
    )
    .await;
    assert_eq!(
        tool(&f, "Scout", &id, "delete_mail").await.0,
        StatusCode::OK
    );
    assert_eq!(
        f.as_(
            "Scout",
            "POST",
            "/api/v1/requests",
            ask(json!(["*"]), "More")
        )
        .await
        .1["error"]["code"],
        "already_allowed"
    );
    ok(
        &f,
        "Ada",
        "DELETE",
        &format!("/api/v1/connections/{id}/access/Scout"),
        None,
    )
    .await;
    assert_eq!(
        tool(&f, "Scout", &id, "read_mail").await.0,
        StatusCode::NOT_FOUND
    );
    // A cancelled request is never delivered and cannot be approved later.
    delivered(&f).await;
    let r = ok(
        &f,
        "Scout",
        "POST",
        "/api/v1/requests",
        ask(json!(["read_mail"]), "Again"),
    )
    .await;
    let path = format!("/api/v1/requests/{}", r["id"].as_str().unwrap());
    assert_eq!(
        ok(&f, "Scout", "DELETE", &path, None).await["status"],
        "cancelled"
    );
    assert!(delivered(&f).await.is_empty());
    assert_eq!(
        f.as_(
            "Ada",
            "POST",
            &format!("{path}/decision"),
            decide(json!({"read_mail":true}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    // Deleting the connection takes its requests with it.
    ok(
        &f,
        "Ada",
        "DELETE",
        &format!("/api/v1/connections/{id}"),
        None,
    )
    .await;
    assert_eq!(
        ok(&f, "Scout", "GET", "/api/v1/requests", None).await,
        json!([])
    );
}
#[tokio::test]
async fn a_silicon_owners_custodian_hears_about_requests() {
    let f = fixture_with(|c| {
        c.upstream_origins.insert(c.accounts_backend_url.clone());
    })
    .await;
    f.carbon("Ada", "c:ada");
    f.silicon("Scout", "si:scout", "Ada");
    f.silicon("Rover", "si:rover", "Ada");
    mail(&f, "Rover", json!({})).await;
    let ask = json!({"connection":"mail","tools":["read_mail"],"reason":"Triage"});
    ok(&f, "Scout", "POST", "/api/v1/requests", Some(ask)).await;
    let mut told: Vec<_> = delivered(&f)
        .await
        .iter()
        .map(|t| t["for"].as_str().unwrap().to_owned())
        .collect();
    told.sort();
    assert_eq!(told, ["Ada", "Rover"]);
}
#[tokio::test]
async fn an_organization_gives_teams_members_and_managers_exactly_their_rights() {
    let f = fixture_with(|c| {
        c.upstream_origins.insert(c.accounts_backend_url.clone());
    })
    .await;
    for (uuid, id, role) in [
        ("Alice", "c:alice.studio", "admin"),
        ("Bob", "c:bob.studio", "member"),
        ("Cleo", "c:cleo.studio", "other_team"),
        ("Dan", "c:dan.studio", "other_team"),
        ("Eve", "c:eve", ""),
    ] {
        f.carbon(uuid, id);
        f.stub
            .roles
            .lock()
            .unwrap()
            .insert(uuid.into(), role.into());
    }
    let owner = json!({"owner":"organization:studio"});
    let refused = json!({"name":"x","transport":"http","url":f.url,"auth_mode":"none","owner":"organization:studio"});
    assert_eq!(
        f.as_("Bob", "POST", "/api/v1/connections", Some(refused))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let id = mail(&f, "Alice", owner).await;
    let path = format!("/api/v1/connections/{id}");
    let access = format!("{path}/access");
    // Members can find it and ask, but not use it, until an admin says so.
    assert_eq!(
        f.as_("Bob", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ok(&f, "Bob", "GET", "/api/v1/requestable", None).await[0]["owner"]["display_name"],
        "Studio"
    );
    assert_eq!(
        ok(&f, "Eve", "GET", "/api/v1/requestable", None).await,
        json!([])
    );
    // A team gets two tools: its members have them, other members do not.
    let team = json!({"account":"team:studio/design","tools":["read_mail","schedule"]});
    let grant = ok(&f, "Alice", "POST", &access, Some(team)).await;
    assert_eq!(grant["account"]["display_name"], "Design");
    assert_eq!(tool(&f, "Bob", &id, "read_mail").await.0, StatusCode::OK);
    assert_eq!(
        tool(&f, "Bob", &id, "send_mail").await.1,
        "permission_required"
    );
    assert_eq!(
        tool(&f, "Cleo", &id, "read_mail").await.0,
        StatusCode::NOT_FOUND
    );
    // Only members of the organization can be added, and only its own teams.
    for outsider in ["c:eve", "team:other/design"] {
        assert_eq!(
            f.as_("Alice", "POST", &access, Some(json!({"account":outsider})))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    // A manager answers requests and shares, but cannot appoint managers or delete.
    ok(
        &f,
        "Alice",
        "POST",
        &access,
        Some(json!({"account":"c:cleo.studio","role":"manage"})),
    )
    .await;
    assert_eq!(
        ok(&f, "Cleo", "GET", &path, None).await["access"],
        "manager"
    );
    for (method, path, body) in [
        ("DELETE", path.as_str(), None),
        (
            "POST",
            &access,
            Some(json!({"account":"c:dan.studio","role":"manage"})),
        ),
    ] {
        let (status, body) = f.as_("Cleo", method, path, body).await;
        assert_eq!(
            (status, &body["error"]["code"]),
            (StatusCode::FORBIDDEN, &json!("owner_only"))
        );
    }
    delivered(&f).await;
    let r = ok(
        &f,
        "Dan",
        "POST",
        "/api/v1/requests",
        Some(json!({"connection":id,"tools":["send_mail"],"reason":"Newsletters"})),
    )
    .await;
    let mut told: Vec<_> = delivered(&f)
        .await
        .iter()
        .map(|t| t["for"].as_str().unwrap().to_owned())
        .collect();
    told.sort();
    assert_eq!(told, ["Alice", "Cleo"]);
    let decision = format!("/api/v1/requests/{}/decision", r["id"].as_str().unwrap());
    ok(
        &f,
        "Cleo",
        "POST",
        &decision,
        Some(json!({"decisions":{"send_mail":true}})),
    )
    .await;
    assert_eq!(tool(&f, "Dan", &id, "send_mail").await.0, StatusCode::OK);
    // Leaving the organization ends personal grants and the manager role alike.
    for who in ["Dan", "Cleo"] {
        f.stub
            .roles
            .lock()
            .unwrap()
            .insert(who.into(), String::new());
        assert_eq!(
            f.as_(who, "GET", &path, None).await.0,
            StatusCode::NOT_FOUND
        );
    }
    // Opening it to everybody in the organization replaces the need for grants.
    ok(
        &f,
        "Alice",
        "PATCH",
        &path,
        Some(json!({"visibility":"organization:studio"})),
    )
    .await;
    assert_eq!(tool(&f, "Bob", &id, "delete_mail").await.0, StatusCode::OK);
    assert_eq!(
        f.as_("Eve", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn a_public_release_shows_exactly_what_was_reviewed() {
    let f = fixture_with(|c| {
        c.upstream_origins.insert(c.accounts_backend_url.clone());
        c.admins.insert("Rae".into());
    })
    .await;
    for (uuid, id) in [("Ada", "c:ada"), ("Bob", "c:bob"), ("Rae", "c:rae")] {
        f.carbon(uuid, id);
    }
    let input = |description: &str| json!({"name":"Tide tables","description":description,"category":"Data","source_url":"https://tides.example/docs","template":{"transport":"http","url":format!("{}/team-tools", f.url),"args":[],"auth_mode":"none"}});
    let e = ok(
        &f,
        "Ada",
        "POST",
        "/api/v1/directory",
        Some(json!({"name":"Tide tables"})),
    )
    .await;
    let path = format!("/api/v1/directory/{}", e["id"].as_str().unwrap());
    let release = format!("{path}/release");
    let review = format!("{path}/review");
    let public = async || {
        let (status, body) = f.call("GET", "/api/v1/catalog", None, None).await;
        assert_eq!(status, StatusCode::OK);
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "Tide tables")
            .cloned()
    };
    assert_eq!(
        f.as_("Ada", "POST", &release, Some(json!({}))).await.0,
        StatusCode::BAD_REQUEST,
        "incomplete"
    );
    let first = "High and low tides for every harbour.";
    ok(
        &f,
        "Ada",
        "PUT",
        &path,
        Some(json!({"input":input(first),"version":1})),
    )
    .await;
    assert_eq!(
        f.as_("Bob", "POST", &release, Some(json!({}))).await.0,
        StatusCode::NOT_FOUND
    );
    ok(
        &f,
        "Ada",
        "POST",
        &release,
        Some(json!({"message":"Used by our crew"})),
    )
    .await;
    assert_eq!(
        f.as_("Ada", "POST", &release, Some(json!({}))).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(delivered(&f).await[0]["for"], "Rae");
    assert!(public().await.is_none());
    // Reviewers judge the submitted version, whatever the creator edits meanwhile.
    ok(
        &f,
        "Ada",
        "PUT",
        &path,
        Some(json!({"input":input("Something else entirely, not reviewed."),"version":2})),
    )
    .await;
    for who in ["Ada", "Bob"] {
        assert_eq!(
            f.as_(who, "GET", "/api/v1/reviews", None).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            f.as_(
                who,
                "POST",
                &review,
                Some(json!({"approve":true,"version":2}))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let queue = ok(&f, "Rae", "GET", "/api/v1/reviews", None).await;
    assert_eq!(
        (&queue[0]["description"], &queue[0]["version"]),
        (&json!(first), &json!(2))
    );
    assert_eq!(
        f.as_(
            "Rae",
            "POST",
            &review,
            Some(json!({"approve":true,"version":3}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    ok(
        &f,
        "Rae",
        "POST",
        &review,
        Some(json!({"approve":true,"version":2})),
    )
    .await;
    assert_eq!(delivered(&f).await[0]["data"]["status"], "approved");
    let shown = public().await.unwrap();
    assert_eq!(shown["description"], first);
    assert_eq!(shown["owner"]["id"], "c:ada");
    assert_eq!(shown["owner"]["uuid"], "");
    assert_eq!(ok(&f, "Bob", "GET", &path, None).await["source"], "public");
    // A rejected update leaves the public version alone; a reviewer can take it down.
    ok(&f, "Ada", "POST", &release, Some(json!({}))).await;
    assert_eq!(
        f.as_(
            "Rae",
            "POST",
            &review,
            Some(json!({"approve":false,"version":3}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "needs a reason"
    );
    let r = ok(
        &f,
        "Rae",
        "POST",
        &review,
        Some(json!({"approve":false,"version":3,"note":"Describe it"})),
    )
    .await;
    assert_eq!(
        (&r["status"], &r["live"]),
        (&json!("rejected"), &json!(true))
    );
    assert_eq!(public().await.unwrap()["description"], first);
    ok(&f, "Ada", "DELETE", &release, None).await;
    assert!(public().await.is_none());
    assert_eq!(
        f.as_("Bob", "GET", &path, None).await.0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn a_zero_byte_is_refused_in_ids_and_names() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    for (method, path, body) in [
        ("GET", "/api/v1/connections/a%00b", None),
        ("DELETE", "/api/v1/hosts/a%00b", None),
        ("POST", "/api/v1/hosts", Some(json!({"name":"desk\u{0}"}))),
    ] {
        let (status, body) = f.as_("Ada", method, path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path} {body}");
    }
}
#[tokio::test]
async fn an_address_that_is_not_allowed_is_the_callers_mistake() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    for url in [
        "https://10.0.0.8/mcp",
        "https://127.0.0.1/mcp",
        "http://mcp.example/mcp",
    ] {
        let mut body = crate::test_support::connection("private", "none", "circle");
        body["url"] = json!(url);
        let (status, body) = f
            .as_("Ada", "POST", "/api/v1/connections", Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{url} {body}");
        assert_eq!(body["error"]["code"], "unsafe_endpoint");
    }
    for path in ["/oauth/start", "/oauth/callback?code=a"] {
        let (status, body) = f.as_("Ada", "GET", path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["error"]["code"], "invalid_input");
    }
}

/// Ting keeps the words it knows for a kind of message. Connect changed one description on
/// 25 December 2026 and sent no Ting from then on.
#[tokio::test]
async fn tings_arrive_although_ting_keeps_an_older_description() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    f.carbon("Bob", "c:bob");
    let kind = "silicon-connect.permissionRequested";
    let old = (json!("Older words."), json!({"type":"object"}));
    let types = &f.stub.ting_types;
    types.lock().unwrap().insert(kind.into(), old.clone());
    let body = crate::test_support::connection("notes", "none", "");
    let made = ok(&f, "Ada", "POST", "/api/v1/connections", Some(body)).await;
    let access = format!(
        "/api/v1/connections/{}/access",
        made["id"].as_str().unwrap()
    );
    ok(&f, "Ada", "POST", &access, Some(json!({"account":"c:bob"}))).await;
    let worker = tokio::spawn(crate::ting::worker(f.app.clone()));
    let arrived = async {
        while f.stub.tings.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let arrived = tokio::time::timeout(std::time::Duration::from_secs(10), arrived).await;
    f.app.stopping.cancel();
    worker.await.unwrap();
    assert!(arrived.is_ok(), "no Ting arrived");
    assert_eq!(f.stub.tings.lock().unwrap()[0]["for"], "Bob");
    let types = types.lock().unwrap();
    assert_eq!((types.len(), &types[kind]), (10, &old));
}

#[tokio::test]
async fn both_addresses_answer_and_errors_say_what_to_do() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    for path in ["/v1/me", "/api/v1/me"] {
        let (status, body) = f.as_("Ada", "GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["id"], "c:ada");
    }
    for (path, name, other) in [
        ("/v1/connections/none?a=b", "hint", "recovery"),
        ("/api/v1/connections/none", "recovery", "hint"),
        ("/v1/no-such-route", "hint", "recovery"),
    ] {
        let (status, body) = f.as_("Ada", "GET", path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "not_found");
        assert!(body["error"][name].is_string(), "{body}");
        assert!(body["error"].get(other).is_none(), "{body}");
        // The program reads both.
        let read: silicon_connect_core::ErrorEnvelope = serde_json::from_value(body).unwrap();
        assert!(read.error.recovery.is_some());
    }
    let (_, body) = f.call("GET", "/health", None, None).await;
    assert_eq!(body, json!({"status":"ok"}));
}

#[tokio::test]
async fn connections_come_in_pages() {
    let f = fixture().await;
    f.carbon("Ada", "c:ada");
    for n in 0..5 {
        let input = crate::test_support::connection(&format!("c{n}"), "none", "circle");
        ok(&f, "Ada", "POST", "/v1/connections", Some(input)).await;
    }
    let (mut names, mut cursor, mut pages) = (Vec::new(), String::new(), 0);
    loop {
        let path = format!("/v1/connections?limit=2{cursor}");
        let (status, body) = f.as_("Ada", "GET", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let data = body["data"].as_array().unwrap();
        assert!(data.len() <= 2);
        names.extend(data.iter().map(|c| c["name"].as_str().unwrap().to_owned()));
        pages += 1;
        match body["next_cursor"].as_str() {
            Some(next) => cursor = format!("&cursor={next}"),
            None => break,
        }
    }
    names.sort();
    assert_eq!(
        (pages, names),
        (3, ["c0", "c1", "c2", "c3", "c4"].map(String::from).to_vec())
    );
    let (_, body) = f.as_("Ada", "GET", "/v1/connections", None).await;
    assert_eq!(body["data"].as_array().unwrap().len(), 5);
    let (status, _) = f
        .as_("Ada", "GET", "/v1/connections?limit=2&cursor=x", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// `docs/openapi.yaml` has every route with its methods, and no others.
#[test]
fn the_api_description_has_every_route() {
    const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];
    let code = include_str!("main.rs");
    let mut routes = std::collections::BTreeSet::new();
    for route in code.split(".route(").skip(1) {
        let route = route.split(".fallback(").next().unwrap();
        let path = route.split('"').nth(1).unwrap();
        let Some(path) = path.strip_prefix("/api/v1/") else {
            continue;
        };
        for method in METHODS {
            let used = route
                .match_indices(&format!("{method}("))
                .any(|(at, _)| !route[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
            if used {
                routes.insert(format!("{method} /v1/{path}"));
            }
        }
    }
    let (mut path, mut described) = ("", std::collections::BTreeSet::new());
    let yaml = include_str!("../../../docs/openapi.yaml");
    for line in yaml.split("\npaths:").nth(1).unwrap().lines() {
        let name = line.trim().trim_end_matches(':');
        match line.len() - line.trim_start().len() {
            2 => path = name,
            4 if METHODS.contains(&name) && path.starts_with("/v1/") => {
                described.insert(format!("{name} {path}"));
            }
            _ => {}
        }
    }
    assert!(routes.len() > 60, "{}", routes.len());
    let missing: Vec<_> = routes.symmetric_difference(&described).collect();
    assert!(missing.is_empty(), "{missing:#?}");
}
