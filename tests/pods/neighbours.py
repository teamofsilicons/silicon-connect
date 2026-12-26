#!/usr/bin/env python3
"""Everything Connect's server calls, as stand-ins in one process: Accounts, the services people connect
(both from tests/e2e/), and here Organizations, Contacts and Ting.

    python3 tests/pods/neighbours.py [--listen 0.0.0.0] [--base 4253]

Ports: base Accounts, base+1 services, base+2 Organizations, Contacts and Ting. They call each other and are called
as 127.0.0.1, because the server accepts plain HTTP only there: containers share one network namespace.
Every account, token and secret here is made up and works only inside this process.

Under /fixture/ on base+2 a test reads and changes what the stand-ins know:
  GET  /fixture/state                    the addresses, the first admin's uuid and the webhook secret
  GET  /fixture/tings                    every Ting that arrived
  PUT  /fixture/role                     {uuid, role}: a member of the organization `studio`; an empty role leaves it
  PUT  /fixture/contact                  {owner, uuid, ...}: fields of a saved contact, such as photo_id or blocked
  PUT  /fixture/down                     {name, down}: organizations, contacts or ting answers 503
"""
import argparse
import json
from pathlib import Path
import secrets
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "e2e"))
import accounts_fake  # noqa: E402
import assets_mcp  # noqa: E402
import fixtures  # noqa: E402

APP_ID = accounts_fake.APP_ID
ADMIN_UUID = "Adm1n"
WEBHOOK_SECRET = "whsec_made_up_for_the_api_test_only"
STATE = "provider_state_fixture_"  # begins what a provider wants back with an answer; nobody else may see it
ApiError = accounts_fake.ApiError


def asking_result(message, state, ask=fixtures.asking_result):
    """The provider that asks for a confirmation, with a state that is easy to find when it leaks."""
    params = message.get("params", {})
    if "requestState" in params:
        ours = params["requestState"].startswith(STATE)
        params["requestState"] = params["requestState"].removeprefix(STATE) if ours else None
    result = ask(message, state)
    if "requestState" in result:
        result["requestState"] = STATE + result["requestState"]
    return result


fixtures.asking_result = asking_result


class Services(fixtures.Fixtures):
    def oauth_pair(self, grant, grant_type):
        """A sign-in can start with one that ends soon. A renewed one lasts, but not that of oauth-silicon: it ends as
        soon, and renewing it takes two seconds, so that calls at the same moment have to wait for it."""
        if grant_type == "refresh_token" and grant["account"] == "oauth-silicon":
            time.sleep(2)
        elif grant_type == "refresh_token":
            grant = dict(grant, lifetime=3600)
        return super().oauth_pair(grant, grant_type)


class AccountsHandler(accounts_fake.Handler):
    """The Accounts stand-in, plus the proofs that Contacts and Ting accept, and tokens with odd claims."""

    def route(self, method, path, parts, body):
        fake = self.fake
        if method == "POST" and path in ("/v1/proofs/user-verification", "/v1/proofs/app-verification"):
            self.require_app()
            uuid = None
            if path.endswith("user-verification"):
                claims = fake.introspect({"token": body["subject_token"]})
                if not claims["active"]:
                    raise ApiError(401, "invalid_subject_token", "This sign-in is not active.")
                uuid = claims["sub"]
            token = "sap_" + secrets.token_urlsafe(24)
            with fake.lock:
                fake.proofs[token] = {"app": body["receiving_app"], "uuid": uuid, "scopes": set(body.get("scopes", [])),
                                      "expires": time.time() + body.get("access_ttl_seconds", 1800)}
            return 200, {"proof_id": secrets.token_hex(8), "proof_token": token, "receiving_app": body["receiving_app"]}
        if method == "POST" and path == "/fixture/token" and "seconds" in body:
            with fake.lock:
                usual, fake.token_ttl = fake.token_ttl, body["seconds"]
                try:
                    return 200, fake.issue(fake.account(body["uuid"]), method="fixture")
                finally:
                    fake.token_ttl = usual
        if method == "POST" and path == "/fixture/odd-token":
            now = int(time.time())
            account = fake.account(body["uuid"])
            claims = {"iss": fake.origin, "sub": account["uuid"], "aud": APP_ID, "exp": now + 600, "iat": now, "nbf": now,
                      "jti": secrets.token_hex(8), "kind": account["kind"], "id": account["id"], "scope": "profile"}
            return 200, {"access_token": fake.sign({**claims, **body.get("claims", {})})}
        return super().route(method, path, parts, body)


class Handler(accounts_fake.Handler):
    """Organizations, Contacts and Ting. Their paths do not overlap, so one address serves all three."""

    def proof(self, app, scope):
        """The account a proof stands for. It must be for this app and cover the scope."""
        token = self.headers.get("Authorization", "").partition(" ")[2]
        proof = self.fake.proofs.get(token)
        if not proof or proof["app"] != app or proof["expires"] < time.time():
            raise ApiError(401, "invalid_proof", "This proof is not valid here.")
        if scope not in proof["scopes"]:
            raise ApiError(403, "scope_missing", f"The proof does not cover {scope}.")
        return proof["uuid"]

    def member(self):
        claims = self.fake.introspect({"token": self.headers.get("Authorization", "").partition(" ")[2]})
        if not claims["active"]:
            raise ApiError(401, "invalid_token", "This sign-in is not active.")
        return claims["sub"]

    def available(self, name):
        if name in self.server.down:
            raise ApiError(503, "down", f"{name} is switched off for a test.")

    def route(self, method, path, parts, body):
        query = {key: values[0] for key, values in parse_qs(urlparse(self.path).query).items()}
        if parts[:1] == ["fixture"]:
            return self.fixture_route(method, parts[1:], body)
        if parts[:3] == ["v1", "integrations", APP_ID]:
            self.available("organizations")
            return 200, self.organization(self.member(), parts[3:])
        if parts[1:2] in (["me"], ["contacts"], ["photos"]):
            self.available("contacts")
            return self.contacts(method, parts[1:], query, body)
        self.available("ting")
        return 200, self.ting(method, path, body)

    # -- Organizations ---------------------------------------------------------------------------------------

    def organization(self, uuid, rest):
        server = self.server
        role = server.roles.get(uuid, "")
        if rest == ["me"]:
            if not role:
                return {"account_uuid": uuid, "organizations": [], "groups": [], "share_targets": []}
            groups = ["organization:studio"]
            targets = [{"org_id": "studio", "type": "organization", "id": "studio", "name": "Studio"}]
            if role in ("admin", "team_admin", "member"):
                groups.append("team:studio/design")
                targets.append({"org_id": "studio", "type": "team", "id": "studio/design", "name": "Design"})
            capabilities = {"admin": role == "admin", "team_admins": ["design"] if role == "team_admin" else []}
            return {"account_uuid": uuid, "organizations": [{"org_id": "studio", "name": "Studio", "capabilities": capabilities}],
                    "groups": groups, "share_targets": targets}
        if rest != ["orgs", "studio"] or not role:
            raise ApiError(404, "org_not_found", "No such organization for this account.")
        members = [{**self.fake.public_view(self.fake.accounts[u]), "effective_admin": r == "admin", "owner": r == "admin"}
                   for u, r in server.roles.items() if r]
        design = [u for u, r in server.roles.items() if r in ("admin", "team_admin", "member")]
        return {"org": {"org_id": "studio"}, "members": members,
                "teams": [{"id": "design", "name": "Design", "members": design, "admins": [u for u, r in server.roles.items() if r == "team_admin"]}]}

    # -- Contacts --------------------------------------------------------------------------------------------

    def contacts(self, method, rest, query, body):
        server = self.server
        owner = self.proof("silicon-contacts", "contacts.write" if method == "POST" else "contacts.read")
        with server.lock:
            mine = {uuid: row for (who, uuid), row in server.contacts.items() if who == owner}
            if rest == ["me"]:
                return 200, {"account": {"uuid": owner}}
            if rest == ["contacts"] and method == "GET":
                rows = list(mine.values())
                start, limit = int(query.get("offset", 0)), int(query.get("limit", 50))
                return 200, {"total": len(rows), "items": rows[start:start + limit]}
            if rest == ["contacts"] and method == "POST":
                account = self.fake.account(body["id"])
                row = {**{k: v for k, v in body.items() if k != "id"}, "uuid": account["uuid"], "account": self.fake.public_view(account), "blocked": False}
                server.contacts[owner, account["uuid"]] = row
                return 200, row
            if rest[:1] == ["contacts"] and len(rest) == 2 and rest[1] in mine:
                return 200, mine[rest[1]]
            if rest[:1] == ["photos"] and len(rest) == 2 and any(row.get("photo_id") == rest[1] for row in mine.values()):
                return 200, assets_mcp.PNG
        raise ApiError(404, "not_found", "Not in this address book.")

    # -- Ting ------------------------------------------------------------------------------------------------

    def ting(self, method, path, body):
        server = self.server
        with server.lock:
            if path == "/v1/subscriptions":
                if self.proof("ting", "subscriptions.register") != body["for"]:
                    raise ApiError(403, "other_account", "The proof is for another account.")
                server.subscribers.add(body["for"])
                return {"subscription": {"id": "sub-" + body["for"]}}
            if path == "/v1/subscriptions/query":
                self.proof("ting", "subscriptions.read")
                return {"items": [{"id": "sub-" + body["for"], "for": body["for"], "app_id": APP_ID, "active": body["for"] in server.subscribers}]}
            if path == "/v1/subscriptions/revoke":
                self.proof("ting", "subscriptions.revoke")
                server.subscribers.discard(body["id"].removeprefix("sub-"))
                return {"active": False}
            if path == f"/v1/apps/{APP_ID}/types":
                self.proof("ting", "types.manage")
                new = (body["description"], body["schema"])
                if server.types.setdefault(body["type"], new) != new:  # like Ting: a kind that it knows keeps its definition
                    raise ApiError(409, "type_exists", "This type already has a different definition. Use PATCH to update it.")
                return {"type": body["type"]}
            if path == "/v1/tings":
                self.proof("ting", "tings.send")
                server.tings.append(body)
                return {"status": "sent"}
        raise ApiError(404, "route_not_found", f"No {method} {path} here.")

    # -- What a test may look at and change --------------------------------------------------------------------

    def fixture_route(self, method, rest, body):
        server = self.server
        with server.lock:
            if (method, rest) == ("GET", ["state"]):
                return 200, server.state
            if (method, rest) == ("GET", ["tings"]):
                return 200, list(server.tings)
            if (method, rest) == ("PUT", ["role"]):
                server.roles[body["uuid"]] = body["role"]
            elif (method, rest) == ("PUT", ["contact"]):
                server.contacts[body.pop("owner"), body["uuid"]].update(body)
            elif (method, rest) == ("PUT", ["down"]):
                (server.down.add if body["down"] else server.down.discard)(body["name"])
            else:
                raise ApiError(404, "route_not_found", "No such fixture route.")
        return 200, {"done": True}

    def reply(self, status, value=None, content_type="application/json"):
        if not isinstance(value, bytes):
            return super().reply(status, value, content_type)
        self.send_response(status)
        self.send_header("Content-Type", "image/png")
        self.send_header("Content-Length", str(len(value)))
        self.end_headers()
        self.wfile.write(value)


def start(listen="127.0.0.1", base=4253):
    """Start all three and return their addresses."""
    accounts, services, neighbours = (f"http://127.0.0.1:{base + n}" for n in range(3))
    fake = accounts_fake.Fake(accounts, accounts_fake.DEFAULT_SECRET)
    fake.proofs = {}
    fake.webhook["secret"] = WEBHOOK_SECRET
    # The server reads its admins when it starts, so this account has a fixed uuid.
    fake.new_uuid = lambda: ADMIN_UUID
    fake.create("carbon", "admin")
    del fake.new_uuid
    state = {"accounts": accounts, "services": services, "neighbours": neighbours, "admin": ADMIN_UUID,
             "webhook_secret": WEBHOOK_SECRET, "app_secret": fake.app_secret}
    servers = [ThreadingHTTPServer((listen, base + n), handler)
               for n, handler in enumerate((AccountsHandler, fixtures.Handler, Handler))]
    servers[0].fake = servers[2].fake = fake
    servers[1].fixture = Services(services)
    last = servers[2]
    last.lock, last.state = threading.RLock(), state
    last.roles, last.contacts, last.subscribers, last.tings, last.down = {}, {}, set(), [], set()
    last.types = {f"{APP_ID}.permissionRequested": ("Words from an earlier version.", {"type": "object"})}
    for server in servers:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    return state


def settings(base):
    """What the server needs to know to use these stand-ins. Its public address is made up; it has to be loopback
    because the made-up provider only sends people back to loopback addresses."""
    accounts, services, neighbours = (f"http://127.0.0.1:{base + n}" for n in range(3))
    return {
        "SILICON_CONNECT_BACKEND_URL": "https://127.0.0.1:8443", "SILICON_CONNECT_URL": "https://connect.example",
        "SILICON_ACCOUNTS_BACKEND_URL": accounts, "SILICON_ORGANIZATIONS_BACKEND_URL": neighbours,
        "SILICON_CONTACTS_BACKEND_URL": neighbours, "SILICON_TING_BACKEND_URL": neighbours,
        "SILICON_TING_URL": "https://ting.example", "SILICON_APPS_URL": "https://apps.example",
        "CONNECT_ALLOWED_UPSTREAM_ORIGINS": services, "CONNECT_ADMINS": ADMIN_UUID,
        "CONNECT_APP_SECRET": accounts_fake.DEFAULT_SECRET, "CONNECT_ACCOUNTS_WEBHOOK_SECRET": WEBHOOK_SECRET,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--listen", default="127.0.0.1")
    parser.add_argument("--base", type=int, default=4253)
    parser.add_argument("--settings", action="store_true", help="only print the server's settings for these stand-ins")
    args = parser.parse_args()
    if args.settings:
        return print(*(f"{name}={value}" for name, value in settings(args.base).items()), sep="\n")
    state = start(args.listen, args.base)
    print(json.dumps({k: state[k] for k in ("accounts", "services", "neighbours")}), flush=True)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
